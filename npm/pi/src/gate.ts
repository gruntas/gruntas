// pi's gate (the Direction spec's D10): in a pi session gruntas started,
// every tool call is refused unless the daemon's permission check allows it.
// The handshake is gruntas-core's `direction::pi_gate`; this is its gate side.
//
// - **Only in a started session.** The engine that starts pi puts a socket's
//   path and a nonce in GRUNTAS_PI_GATE_SOCKET and GRUNTAS_PI_GATE_NONCE.
//   Without either, the gate does nothing and pi runs as `gruntas run pi`
//   runs it today. With one of them, the gate is on: one missing or empty,
//   or a socket it can't reach, refuses every call.
// - **Proof before the first prompt.** As the extension loads, before pi
//   runs anything, the gate takes both variables out of the environment (no
//   tool inherits them) and connects. Once its handler is registered, as
//   the extension's last act, it sends `loaded` with the nonce: a proof
//   sent means a handler in place. The engine runs no turn until it has the
//   proof, and keeps that one connection for pi's life (a tool that reads
//   the nonce from /proc/<pid>/environ later finds it taken).
// - **One gate for pi's life.** pi runs the extension again when it
//   replaces its runtime (a new session, a resume, a reload), with the
//   variables already gone: the gate is kept process-wide, so each runtime
//   is gated by the same connection, and each sends the proof again once
//   its handler is in place, on that connection. A runtime whose load
//   failed sends none, and the engine (U07) runs no turn of it.
// - **Each call is asked.** For each call the gate sends `ask` with an id of
//   its own and waits for the answer echoing it, for as long as the person
//   takes. It runs the call only on an `allow`. A denial, a verdict it does
//   not know, an answer it can't read, the connection lost, or the turn
//   aborted while it waits: refused. Once the connection is lost every call
//   after is refused.
// - **Last, and what was judged is what runs.** pi runs `tool_call` handlers
//   in extension load order, each seeing the input as the ones before left
//   it, so the gate's handler is registered last of this extension's and the
//   engine loads this extension after the others (U07). Whatever loads after
//   it, the input is frozen before it is judged: a later handler's change
//   throws, and pi refuses a call whose handler throws. An input that is not
//   plain data (a getter, a proxy, a class instance), which could read one
//   way when judged and another when run, is refused.

import { createConnection } from 'node:net'
import { types } from 'node:util'

/** The variables the engine starts pi with (`pi_gate::NONCE_ENV`, `SOCKET_ENV`). */
export const NONCE_ENV = 'GRUNTAS_PI_GATE_NONCE'
export const SOCKET_ENV = 'GRUNTAS_PI_GATE_SOCKET'

/** What the model reads when a call is refused for want of an answer. */
export const NO_ANSWER = 'gruntas could not judge this call, so it was not run. Say what you needed it for instead.'

/** What the model reads when a call's input could be read two ways. */
export const NOT_PLAIN = 'gruntas refused this call: its input is not plain data, so it could not be judged as it would run.'

/** What the gate was started with: the socket and the nonce, either possibly missing. */
export type Started = { socket?: string; nonce?: string }

/**
 * The gate's variables, taken out of `env` so no tool pi starts inherits
 * them. Undefined when neither is there.
 */
export function takeEnv(env: Record<string, string | undefined>): Started | undefined {
  const socket = env[SOCKET_ENV]
  const nonce = env[NONCE_ENV]
  delete env[SOCKET_ENV]
  delete env[NONCE_ENV]
  if (socket === undefined && nonce === undefined) return undefined
  return { socket, nonce }
}

/** The connection to the engine, as the gate uses it. */
export interface Line {
  write(line: string): void
  close(): void
  /** Whether the line keeps pi's process alive: while an ask waits, it must. */
  hold?(on: boolean): void
}

/** The engine's answer to one ask (`pi_gate::GateAnswer`). */
type Answer = { ask?: unknown; verdict?: { kind?: unknown; reason?: unknown } }

/**
 * The gate over one connection. `connect` opens it to the engine; a test
 * hands it its own line and feeds it the engine's bytes (`data`, `lost`).
 */
export class Gate {
  private line: Line | undefined
  private gone = false
  private proved = false
  private next = 0
  private buffered = ''
  private readonly waiting = new Map<string, (a: Answer | undefined) => void>()
  private readonly judged = new WeakMap<object, Map<string, Promise<string | undefined>>>()

  /** A gate on `line`, proving itself with `nonce`; no line or nonce is a gate that refuses every call. */
  private readonly nonce: string | undefined

  constructor(line: Line | undefined, nonce: string | undefined) {
    this.line = line
    this.nonce = nonce
    if (!line || !nonce) this.lost()
  }

  /**
   * Sends the proof: call it once the gate's handler is registered, in
   * every runtime pi loads (the engine holds a replaced runtime's turns
   * until it comes again).
   */
  prove(): void {
    if (this.gone || !this.line) return
    this.proved = true
    this.send(JSON.stringify({ type: 'loaded', nonce: this.nonce }) + '\n')
  }

  private send(line: string): void {
    try {
      this.line?.write(line)
    } catch {
      this.lost()
    }
  }

  /** Bytes from the engine: one JSON answer per line. A line it can't read, or an answer to an ask never made, loses the connection. */
  data(chunk: string): void {
    this.buffered += chunk
    let at: number
    while ((at = this.buffered.indexOf('\n')) >= 0) {
      const text = this.buffered.slice(0, at)
      this.buffered = this.buffered.slice(at + 1)
      if (!text.trim()) continue
      let a: Answer
      try {
        a = JSON.parse(text)
      } catch {
        return this.lost()
      }
      const id = typeof a?.ask === 'string' ? a.ask : ''
      const done = this.waiting.get(id)
      if (done) {
        this.waiting.delete(id)
        done(a)
        continue
      }
      // An answer to an ask given up on (its turn aborted) is late, not
      // wrong; one to an ask never made is.
      const n = /^a([1-9][0-9]*)$/.exec(id)
      if (!n || Number(n[1]) > this.next) return this.lost()
    }
  }

  /** The connection is gone: every waiting call, and every call after, is refused. */
  lost(): void {
    this.gone = true
    const line = this.line
    this.line = undefined
    try {
      line?.close()
    } catch {}
    for (const done of this.waiting.values()) done(undefined)
    this.waiting.clear()
  }

  /**
   * Whether the call runs: undefined when the daemon allowed it, else the
   * refusal the model reads. `input` is frozen first, so what runs is what
   * was judged.
   */
  judge(call: string, tool: string, input: unknown, signal?: AbortSignal): Promise<string | undefined> {
    if (!seal(input)) return Promise.resolve(NOT_PLAIN)
    let line: string
    try {
      line = JSON.stringify({ call, tool, input: input ?? {} })
    } catch {
      return Promise.resolve(NOT_PLAIN)
    }
    // Keyed by the input object itself, which both handlers of a twice
    // loaded extension see, and the tool's name: never a later call that
    // only looks the same, nor another tool handed the same input.
    const key = typeof input === 'object' && input !== null ? input : undefined
    const byTool = key && (this.judged.get(key) ?? new Map<string, Promise<string | undefined>>())
    const again = byTool && byTool.get(tool)
    if (again) return again
    const verdict = this.ask(line, signal)
    if (key && byTool) {
      byTool.set(tool, verdict)
      this.judged.set(key, byTool)
    }
    return verdict
  }

  private async ask(call: string, signal?: AbortSignal): Promise<string | undefined> {
    if (this.gone || !this.line || !this.proved || signal?.aborted) return NO_ANSWER
    const ask = `a${++this.next}`
    const answer = new Promise<Answer | undefined>(resolve => {
      this.waiting.set(ask, resolve)
      signal?.addEventListener('abort', () => void (this.waiting.delete(ask) && resolve(undefined)), { once: true })
    })
    this.line.hold?.(true)
    this.send(`{"type":"ask","ask":${JSON.stringify(ask)},${call.slice(1)}\n`)
    const a = await answer
    if (this.waiting.size === 0) this.line?.hold?.(false)
    if (a?.ask !== ask) return NO_ANSWER
    if (a.verdict?.kind === 'allow') return undefined
    if (a.verdict?.kind === 'deny' && typeof a.verdict.reason === 'string' && a.verdict.reason) return a.verdict.reason
    return NO_ANSWER
  }
}

/**
 * Freezes `v` all the way down when it is plain data: strings, numbers,
 * booleans, null, arrays and plain objects of them, with no getter, setter,
 * symbol key or proxy anywhere. False for anything else.
 */
export function seal(v: unknown, seen: Set<object> = new Set()): boolean {
  if (v === null || v === undefined) return true
  const t = typeof v
  if (t === 'string' || t === 'boolean' || t === 'number') return true
  if (t !== 'object') return false
  const o = v as object
  if (seen.has(o)) return false
  seen.add(o)
  if (types.isProxy(o)) return false
  const proto = Object.getPrototypeOf(o)
  if (proto !== Object.prototype && proto !== Array.prototype && proto !== null) return false
  for (const key of Reflect.ownKeys(o)) {
    if (typeof key === 'symbol') return false
    const d = Object.getOwnPropertyDescriptor(o, key)!
    if (!('value' in d) || !seal(d.value, seen)) return false
  }
  Object.freeze(o)
  return true
}

/** The engine's socket, as a gate's line: its bytes fed to the gate, its end losing it. */
export function connect(started: Started): Gate {
  if (!started.socket || !started.nonce) return new Gate(undefined, undefined)
  const socket = createConnection(started.socket)
  const hold = (on: boolean) => void (on ? socket.ref() : socket.unref())
  const gate = new Gate({ write: line => void socket.write(line), close: () => socket.destroy(), hold }, started.nonce)
  socket.setEncoding('utf8')
  socket.on('data', (d: string) => gate.data(d))
  socket.on('error', () => gate.lost())
  socket.on('close', () => gate.lost())
  // The connection lasts as long as pi, and keeps pi alive only while a
  // call waits on it.
  hold(false)
  return gate
}

/** Where the process keeps its one gate, across pi's runtimes. */
const HELD = Symbol.for('gruntas.pi.gate')

/**
 * This pi's gate: the one it already has (pi replaced its runtime), else
 * one connected from `env`'s variables, which it takes. Undefined when this
 * is no started session.
 */
export function gated(env: Record<string, string | undefined>, global: Record<symbol, unknown> = globalThis as any, open: (s: Started) => Gate = connect): Held | undefined {
  const started = takeEnv(env)
  // Held by an earlier runtime's copy of this module, whose class is not
  // this one's: known by its shape.
  const held = global[HELD] as Held | undefined
  if (held && typeof held.judge === 'function' && typeof held.prove === 'function') return held
  if (!started) return undefined
  const gate = open(started)
  global[HELD] = gate
  return gate
}

/** What the extension uses of a gate, whichever runtime's copy of this module made it. */
export type Held = Pick<Gate, 'judge' | 'prove'>

type On = (event: string, handler: (event: any, ctx: any) => unknown) => void

/** Registers the gate on every tool call, then proves it: call it after the extension's other handlers, so it runs last of them. */
export function installGate(on: On, gate: Held): void {
  on('tool_call', async (e, ctx) => {
    // pi runs the call it holds, by its own name and input: an event whose
    // name or input another extension turned into a getter can't be
    // judged as it will run.
    // Each is held to what is judged: a later handler that assigns the
    // event a new input throws, as one changing the input does.
    for (const k of ['toolName', 'input']) {
      const d = e && Object.getOwnPropertyDescriptor(e, k)
      if (!d || !('value' in d)) return { block: true, reason: NOT_PLAIN }
      if (d.writable || d.configurable) {
        try {
          Object.defineProperty(e, k, { value: d.value, writable: false, configurable: false })
        } catch {
          return { block: true, reason: NOT_PLAIN }
        }
      }
    }
    let signal: AbortSignal | undefined
    try {
      signal = ctx?.signal
    } catch {}
    const reason = await gate.judge(String(e?.toolCallId ?? ''), String(e?.toolName ?? ''), e?.input, signal)
    return reason === undefined ? undefined : { block: true, reason }
  })
  gate.prove()
}

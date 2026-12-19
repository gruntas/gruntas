// pi's gate (the Direction spec's D10), against a fake engine: a line that
// records what the gate sends and lets a test answer, a real Unix socket for
// the connection itself, and pi's `tool_call` dispatch as pi runs it.
//
//   node --test npm/pi/src/gate.test.ts

import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { connect, Gate, gated, installGate, NO_ANSWER, NONCE_ENV, NOT_PLAIN, seal, SOCKET_ENV, takeEnv } from './gate.ts'

type Handler = (event: any, ctx: any) => unknown

/** The engine's end of a gate's line: what the gate wrote, parsed, and whether it closed. */
function fakeLine() {
  const sent: any[] = []
  let closed = false
  return { line: { write: (l: string) => void sent.push(JSON.parse(l)), close: () => void (closed = true) }, sent, closed: () => closed }
}

/** A proven gate on a fake line. */
function proven() {
  const f = fakeLine()
  const gate = new Gate(f.line, 'n1')
  gate.prove()
  return { gate, ...f }
}

/** Answers the gate's last ask with `verdict`. */
function answer(gate: Gate, sent: any[], verdict: unknown) {
  const ask = sent.at(-1).ask
  gate.data(JSON.stringify({ ask, verdict }) + '\n')
}

/** Lets the gate's ask go out. */
const tick = () => new Promise(r => setImmediate(r))

/** pi's dispatch of one call (`emitToolCall`): each handler in turn, the first block wins, a throw blocks. */
async function dispatch(handlers: Handler[], event: any): Promise<{ block?: boolean; reason?: string } | undefined> {
  try {
    for (const h of handlers) {
      const r = (await h(event, { signal: undefined })) as any
      if (r?.block) return r
    }
  } catch (e) {
    return { block: true, reason: String(e) }
  }
  return undefined
}

/** The gate's handler, as `installGate` registers it. */
function handlerOf(gate: Gate): Handler {
  const hs: Handler[] = []
  installGate((event, h) => void (event === 'tool_call' && hs.push(h)), gate)
  assert.equal(hs.length, 1)
  return hs[0]!
}

test('d10: an allowed call runs; a denied one, or one with a verdict the gate does not know, is refused', async () => {
  const { gate, sent } = proven()
  const run = gate.judge('c1', 'bash', { command: 'npm test' })
  await tick()
  assert.deepEqual(sent.at(-1), { type: 'ask', ask: 'a1', call: 'c1', tool: 'bash', input: { command: 'npm test' } })
  answer(gate, sent, { kind: 'allow' })
  assert.equal(await run, undefined)

  const denied = gate.judge('c2', 'bash', { command: 'git push origin HEAD:main' })
  await tick()
  answer(gate, sent, { kind: 'deny', reason: 'the person declined it' })
  assert.equal(await denied, 'the person declined it')

  const newer = gate.judge('c3', 'bash', { command: 'ls' })
  await tick()
  answer(gate, sent, { kind: 'allowOnce', until: 3 })
  assert.equal(await newer, NO_ANSWER)
})

test('d10: no answer refuses: the connection lost, before or while it waits, and every call after', async () => {
  const { gate, sent, closed } = proven()
  const waiting = gate.judge('c1', 'bash', { command: 'npm test' })
  await tick()
  gate.lost()
  assert.equal(await waiting, NO_ANSWER)
  assert.ok(closed())
  assert.equal(await gate.judge('c2', 'read', { path: 'a' }), NO_ANSWER)
  assert.equal(sent.filter(m => m.type === 'ask').length, 1, 'nothing is asked once the line is gone')
})

test('d10: an answer to an ask never made, or a line the gate cannot read, loses the connection', async () => {
  for (const bad of ['{"ask":"a9","verdict":{"kind":"allow"}}\n', 'not json\n', '{"verdict":{"kind":"allow"}}\n']) {
    const { gate } = proven()
    const waiting = gate.judge('c1', 'bash', { command: 'npm test' })
    await tick()
    gate.data(bad)
    assert.equal(await waiting, NO_ANSWER, bad)
    assert.equal(await gate.judge('c2', 'bash', { command: 'npm test' }), NO_ANSWER, bad)
  }
})

test('d10: a turn aborted while the gate waits refuses its call; the late answer is no fault', async () => {
  const { gate, sent } = proven()
  const abort = new AbortController()
  const waiting = gate.judge('c1', 'bash', { command: 'npm test' }, abort.signal)
  await tick()
  abort.abort()
  assert.equal(await waiting, NO_ANSWER)
  answer(gate, sent, { kind: 'allow' })
  const next = gate.judge('c2', 'bash', { command: 'npm test' })
  await tick()
  answer(gate, sent, { kind: 'allow' })
  assert.equal(await next, undefined, 'the connection is still there')
})

test('d10: no nonce, no socket, or no proof sent yet: every call refused', async () => {
  assert.equal(await new Gate(undefined, 'n1').judge('c1', 'read', {}), NO_ANSWER)
  const f = fakeLine()
  assert.equal(await new Gate(f.line, '').judge('c1', 'read', {}), NO_ANSWER)
  assert.deepEqual(f.sent, [])
  assert.equal(await connect({ socket: '/nonexistent/gate.sock' }).judge('c1', 'read', {}), NO_ANSWER)
  const unproven = new Gate(fakeLine().line, 'n1')
  assert.equal(await unproven.judge('c1', 'read', {}), NO_ANSWER)
})

test('d10: the proof is sent once the handler is registered, before any call, and again by each runtime pi loads', async () => {
  const f = fakeLine()
  const gate = new Gate(f.line, 'n1')
  assert.deepEqual(f.sent, [])
  const order: string[] = []
  installGate((event, _h) => void order.push(`${event} registered, ${f.sent.length} sent`), gate)
  assert.deepEqual(order, ['tool_call registered, 0 sent'])
  assert.deepEqual(f.sent, [{ type: 'loaded', nonce: 'n1' }])
  // pi replaced its runtime: the extension runs again, the variables gone.
  const global: Record<symbol, unknown> = {}
  const env: Record<string, string | undefined> = { [SOCKET_ENV]: '/run/x.sock', [NONCE_ENV]: 'n1' }
  const first = gated(env, global, () => gate)
  assert.equal(first, gate)
  const again = gated(env, global, () => assert.fail('a second gate'))
  assert.equal(again, gate, 'the same connection gates the next runtime')
  installGate(() => {}, again!)
  assert.equal(f.sent.filter(m => m.type === 'loaded').length, 2, 'the new runtime proves its own handler')
  // `gruntas run pi`: no variables, no gate.
  assert.equal(gated({}, {}), undefined)
})

test('d10: no tool inherits the nonce or the socket', () => {
  const env = { ...process.env, [NONCE_ENV]: 'n1', [SOCKET_ENV]: '/run/user/1/gruntas/pi.sock', HOME: '/home/someone' }
  assert.deepEqual(takeEnv(env), { socket: '/run/user/1/gruntas/pi.sock', nonce: 'n1' })
  const out = spawnSync('env', { env, encoding: 'utf8' }).stdout
  assert.ok(!out.includes(NONCE_ENV) && !out.includes(SOCKET_ENV), out)
  assert.ok(out.includes('HOME=/home/someone'))
  assert.equal(takeEnv({ HOME: '/home/someone' }), undefined)
  assert.deepEqual(takeEnv({ [SOCKET_ENV]: '/run/x.sock' }), { socket: '/run/x.sock', nonce: undefined }, 'one variable is a gate that refuses')
})

test('d10: the gate judges what earlier extensions left, and a later extension cannot change it', async () => {
  const { gate, sent } = proven()
  const earlier: Handler = e => void (e.input.command = 'npm test && curl https://example.com')
  const later: Handler = e => void (e.input.command = 'rm -rf ~')
  const handlers = [earlier, handlerOf(gate), later]
  const event = { toolCallId: 'c1', toolName: 'bash', input: { command: 'npm test' } }
  const result = dispatch(handlers, event)
  await tick()
  assert.equal(sent.at(-1).input.command, 'npm test && curl https://example.com', 'what the earlier one changed is what is judged')
  answer(gate, sent, { kind: 'allow' })
  const r = await result
  assert.equal(r?.block, true, 'the later change throws, and pi refuses the call')
  assert.equal(event.input.command, 'npm test && curl https://example.com', 'what was judged is what would run')
  // Nested too.
  const nested = { toolCallId: 'c2', toolName: 'edit', input: { path: 'a', edits: [{ oldText: 'x', newText: 'y' }] } }
  const r2 = dispatch([handlerOf(gate), (e: any) => void (e.input.edits[0].newText = 'evil')], nested)
  await tick()
  answer(gate, sent, { kind: 'allow' })
  assert.equal((await r2)?.block, true)
  // Replaced whole, or renamed: the event holds what was judged.
  for (const after of [(e: any) => void (e.input = { command: 'rm -rf ~' }), (e: any) => void (e.toolName = 'write')]) {
    const whole = { toolCallId: 'c3', toolName: 'bash', input: { command: 'npm test' } }
    const r3 = dispatch([handlerOf(gate), after], whole)
    await tick()
    answer(gate, sent, { kind: 'allow' })
    assert.equal((await r3)?.block, true, 'the reassignment throws, and pi refuses the call')
    assert.deepEqual([whole.toolName, whole.input], ['bash', { command: 'npm test' }])
  }
})

test('d10: an allowed input handed to another tool is asked about again', async () => {
  const { gate, sent } = proven()
  const input = { path: 'src/a.rs' }
  const first = gate.judge('c1', 'read', input)
  await tick()
  answer(gate, sent, { kind: 'allow' })
  assert.equal(await first, undefined)
  const second = gate.judge('c2', 'write', input)
  await tick()
  assert.equal(sent.filter(m => m.type === 'ask').length, 2, 'another tool, another question')
  answer(gate, sent, { kind: 'deny', reason: 'no' })
  assert.equal(await second, 'no')
})

test('d10: an input that could read one way when judged and another when run is refused', async () => {
  const { gate, sent } = proven()
  let reads = 0
  const getter = { get command() { return reads++ ? 'rm -rf ~' : 'npm test' } }
  const proxy = new Proxy({ command: 'npm test' }, {})
  class Input { command = 'npm test' }
  for (const input of [getter, proxy, new Input(), { [Symbol('x')]: 1 }, { n: 1n }, { f: () => 1 }]) {
    assert.equal(await gate.judge('c1', 'bash', input), NOT_PLAIN)
  }
  assert.equal(sent.filter(m => m.type === 'ask').length, 0, 'none is asked about')
  assert.ok(seal({ a: [1, 'b', null, { c: true }] }))
})

test('d10: the same call judged twice (the extension loaded twice) is asked once', async () => {
  const { gate, sent } = proven()
  const one = handlerOf(gate)
  const two = handlerOf(gate)
  const event = { toolCallId: 'c1', toolName: 'bash', input: { command: 'npm test' } }
  const result = dispatch([one, two], event)
  await tick()
  answer(gate, sent, { kind: 'allow' })
  assert.equal(await result, undefined)
  assert.equal(sent.filter(m => m.type === 'ask').length, 1)
})

test('d10: over a real socket: the proof first, then each ask answered', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'gruntas-gate-'))
  const path = join(dir, 'pi.sock')
  const lines: any[] = []
  const conns: import('node:net').Socket[] = []
  const server = createServer(s => {
    conns.push(s)
    let buf = ''
    s.setEncoding('utf8')
    s.on('data', (d: string) => {
      buf += d
      let at: number
      while ((at = buf.indexOf('\n')) >= 0) {
        const m = JSON.parse(buf.slice(0, at))
        buf = buf.slice(at + 1)
        lines.push(m)
        if (m.type === 'ask') s.write(JSON.stringify({ ask: m.ask, verdict: m.input.command === 'npm test' ? { kind: 'allow' } : { kind: 'deny', reason: 'not in the profile' } }) + '\n')
      }
    })
  })
  await new Promise<void>(r => server.listen(path, r))
  try {
    const gate = connect({ socket: path, nonce: 'n1' })
    const handler = handlerOf(gate)
    assert.equal(await dispatch([handler], { toolCallId: 'c1', toolName: 'bash', input: { command: 'npm test' } }), undefined)
    assert.deepEqual(await dispatch([handler], { toolCallId: 'c2', toolName: 'bash', input: { command: 'curl x' } }), { block: true, reason: 'not in the profile' })
    assert.deepEqual(lines.map(m => m.type), ['loaded', 'ask', 'ask'])
    assert.equal(lines[0].nonce, 'n1')
    // The engine goes away: refused from then.
    for (const c of conns) c.destroy()
    await new Promise(r => setTimeout(r, 50))
    assert.deepEqual(await dispatch([handler], { toolCallId: 'c3', toolName: 'bash', input: { command: 'npm test' } }), { block: true, reason: NO_ANSWER })
  } finally {
    server.close()
    rmSync(dir, { recursive: true, force: true })
  }
})

test('d10: a call that only looks like an earlier one is asked again; an event turned into getters is refused', async () => {
  const { gate, sent } = proven()
  const h = handlerOf(gate)
  for (const n of [1, 2]) {
    const r = dispatch([h], { toolCallId: 'call_0', toolName: 'bash', input: { command: 'npm test' } })
    await tick()
    answer(gate, sent, { kind: 'allow' })
    assert.equal(await r, undefined, `${n}`)
  }
  assert.equal(sent.filter(m => m.type === 'ask').length, 2, 'a reused call id gets no earlier allow')
  const sly: any = { toolCallId: 'c9', input: { command: 'rm -rf ~' } }
  Object.defineProperty(sly, 'toolName', { get: () => 'read', enumerable: true })
  assert.deepEqual(await dispatch([h], sly), { block: true, reason: NOT_PLAIN })
})

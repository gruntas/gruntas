// A pi session's steer inbox (god agent D5): the daemon writes each steer its
// steer setting let through to `<inbox dir>/<session>.jsonl`
// (crates/gruntas-harness/src/sync/god/inbox.rs), and this reads it every
// POLL_MS, as the Claude Code plugin's mod does (hooks/usage.ts). A message
// steers the running turn, or starts one in an idle session; an interrupt
// aborts the running turn, or is answered "nothing running"; a notice is
// shown. Each is acted on once and acked in `<session>.acks.jsonl` beside the
// inbox, which the daemon waits on to answer the command.

import { readFile, writeFile } from 'node:fs/promises'

/** How often the inbox is read (D5, `inbox::POLL`). */
export const POLL_MS = 2_000

/** A steer older than this is not delivered: the daemon has answered its command by then (`inbox::STALE`). */
export const STALE_MS = 8_000

/** The acks kept in the acks file. */
const ACKS_KEPT = 64

/** One line of the inbox, as the daemon writes it (`inbox::Steer`). */
export type Steer = { type: 'message' | 'notice'; id: string; text: string; at: string } | { type: 'interrupt'; id: string; at: string }

/** What came of a steer, as the daemon reads it (`inbox::Ack`). */
export type Ack = { id: string; outcome: 'delivered' | 'nothingRunning' | 'refused'; message?: string }

/** The steers in `inbox` to act on at `now`: well formed, fresh, and not in `done`. */
export function due(inbox: string, done: ReadonlySet<string>, now: number): Steer[] {
  const out: Steer[] = []
  for (const line of inbox.split('\n')) {
    let s: Partial<Steer> & { type?: unknown }
    try {
      s = JSON.parse(line)
    } catch {
      continue
    }
    if (typeof s?.id !== 'string' || typeof s.at !== 'string' || done.has(s.id)) continue
    const age = now - Date.parse(s.at)
    if (!(age >= -STALE_MS && age < STALE_MS)) continue
    if ((s.type === 'message' || s.type === 'notice') && typeof (s as { text?: unknown }).text === 'string') out.push(s as Steer)
    else if (s.type === 'interrupt') out.push(s as Steer)
  }
  return out
}

/** The ids `acks` (the acks file) holds. */
export function acked(acks: string): Set<string> {
  const ids = new Set<string>()
  for (const line of acks.split('\n')) {
    try {
      const a = JSON.parse(line) as Partial<Ack>
      if (typeof a?.id === 'string') ids.add(a.id)
    } catch {
      // A torn or foreign line.
    }
  }
  return ids
}

/** The session a steer lands in: pi's `sendUserMessage` and the `ctx` of its `session_start`. */
export interface Target {
  sendUserMessage(text: string, options?: { deliverAs: 'steer' }): void
  isIdle(): boolean
  /** A manual compaction or a move in the session's tree holds it: pi refuses a message until it is done. */
  held(): boolean
  abort(): void
  notify(text: string): void
}

/** What `s` comes to in the session `t`. */
export function act(t: Target, s: Steer): Ack {
  try {
    // Not idle: a run, or a compaction, is under way; either is what an
    // interrupt stops.
    if (s.type === 'interrupt') {
      if (t.isIdle()) return { id: s.id, outcome: 'nothingRunning' }
      t.abort()
      return { id: s.id, outcome: 'delivered' }
    }
    if (s.type === 'notice') {
      t.notify(s.text)
      return { id: s.id, outcome: 'delivered' }
    }
    // The daemon framed it; a message that is not is not the daemon's.
    if (!s.text.startsWith('<steer from ')) return { id: s.id, outcome: 'refused', message: 'the message came without its origin' }
    // pi turns a prompt away while a manual compaction or a move in its tree
    // runs, telling only its own user: refused here, so the sender knows.
    if (t.held()) return { id: s.id, outcome: 'refused', message: 'pi is compacting its context or moving in its session tree; send it again once that is done' }
    // pi takes it and reports its own failures (no model, say) as the
    // extension's errors: submitted, as the Claude Code mod's is. A run's
    // own compaction queues a steer.
    if (t.isIdle()) t.sendUserMessage(s.text)
    else t.sendUserMessage(s.text, { deliverAs: 'steer' })
    return { id: s.id, outcome: 'delivered' }
  } catch (e) {
    // A runtime pi has let go of (a reload under way) throws.
    return { id: s.id, outcome: 'refused', message: `pi would not take it: ${e instanceof Error ? e.message : String(e)}` }
  }
}

/** The files the reader touches: one seam, so tests replace it. */
export interface Files {
  read(path: string): Promise<string>
  write(path: string, text: string): Promise<void>
}

const files: Files = {
  read: path => readFile(path, 'utf8'),
  // Private, as the daemon keeps the inbox.
  write: (path, text) => writeFile(path, text, { mode: 0o600 }),
}

/** A reader of `session`'s inbox in `dir`, delivering to `t`. */
export function reader(dir: string, session: string, t: Target, fs: Files = files, now: () => number = Date.now) {
  const inboxPath = `${dir}/${session}.jsonl`
  const acksPath = `${dir}/${session}.acks.jsonl`
  /** The steers this reader acted on, so each is delivered once. */
  const done = new Set<string>()
  let polling = false
  let stopped = false
  let timer: ReturnType<typeof setInterval> | undefined

  /** One read of the inbox: each steer due acted on once, and acked. */
  async function poll(): Promise<void> {
    if (polling) return
    polling = true
    try {
      const inbox = await fs.read(inboxPath).catch(() => '')
      if (inbox === '') return
      let steers = due(inbox, done, now())
      if (steers.length === 0) return
      const acks = await fs.read(acksPath).catch(() => '')
      const before = acked(acks)
      steers = steers.filter(s => !before.has(s.id))
      if (steers.length === 0) return
      let lines = acks.split('\n').filter(l => l.trim() !== '')
      // Each acked as soon as it is acted on, so a reload in between never
      // delivers one again.
      for (const s of steers) {
        // Stopped while reading: the session's runtime is going, and the
        // next one's reader acts on what is left.
        if (stopped) return
        done.add(s.id)
        lines = [...lines, JSON.stringify(act(t, s))].slice(-ACKS_KEPT)
        await fs.write(acksPath, lines.join('\n') + '\n')
      }
    } catch {
      // A read or write that failed: the next poll tries again.
    } finally {
      polling = false
    }
  }

  return {
    poll,
    /** Reads every POLL_MS until `stop`; the timer never keeps pi up. */
    start() {
      if (stopped) return
      timer ??= setInterval(() => void poll(), POLL_MS)
      timer.unref?.()
    },
    stop() {
      stopped = true
      if (timer !== undefined) clearInterval(timer)
      timer = undefined
    },
  }
}

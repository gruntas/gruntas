// The pi extension's steer inbox reader (./inbox.ts), over a real directory
// and a fake session: what each line of the inbox comes to, and its ack.
//
//   node --test npm/pi/src/inbox.test.ts

import assert from 'node:assert/strict'
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { readFile, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { reader, STALE_MS } from './inbox.ts'
import type { Ack, Target } from './inbox.ts'

const SESSION = '0198b2f4-3c6e-7a10-8d2e-5f4a9c1b7e63'
const FRAMED = '<steer from 01a0ec7b-0000-7000-8000-0000000000a1 on laptop, by an agent>\nrebase first\n</steer>'

/** A pi session, faked: idle or running, and what was done to it. */
function fakeSession(idle: boolean) {
  const sent: { text: string; options?: unknown }[] = []
  const notes: string[] = []
  let aborts = 0
  const t: Target & { idle: boolean; holding: boolean } = {
    idle,
    holding: false,
    sendUserMessage: (text, options) => void sent.push(options ? { text, options } : { text }),
    isIdle: () => t.idle,
    held: () => t.holding,
    abort: () => void aborts++,
    notify: text => void notes.push(text),
  }
  return { t, sent, notes, aborts: () => aborts }
}

/** An inbox dir holding `lines` for SESSION; its acks, read back. */
function inbox(lines: object[]) {
  const dir = mkdtempSync(join(tmpdir(), 'gruntas-pi-inbox-'))
  writeFileSync(join(dir, `${SESSION}.jsonl`), lines.map(l => JSON.stringify(l) + '\n').join(''))
  const acks = (): Ack[] => {
    const f = join(dir, `${SESSION}.acks.jsonl`)
    return existsSync(f) ? readFileSync(f, 'utf8').trim().split('\n').map(l => JSON.parse(l)) : []
  }
  return { dir, acks, done: () => rmSync(dir, { recursive: true, force: true }) }
}

const now = () => new Date().toISOString()

test('a message steers a running pi session, and starts a turn in an idle one; both answer delivered', async () => {
  for (const [idle, expected] of [[false, { text: FRAMED, options: { deliverAs: 'steer' } }], [true, { text: FRAMED }]] as const) {
    const box = inbox([{ type: 'message', id: 'm1', text: FRAMED, origin: { kind: 'agent' }, at: now() }])
    const s = fakeSession(idle)
    await reader(box.dir, SESSION, s.t).poll()
    assert.deepEqual(s.sent, [expected], `idle ${idle}`)
    assert.deepEqual(box.acks(), [{ id: 'm1', outcome: 'delivered' }])
    box.done()
  }
})

test('a message while a manual compaction or a tree move holds pi is refused, saying so, and not sent; an interrupt still aborts it', async () => {
  const box = inbox([
    { type: 'message', id: 'm1', text: FRAMED, origin: { kind: 'agent' }, at: now() },
    { type: 'interrupt', id: 'i1', origin: { kind: 'agent' }, at: now() },
  ])
  const s = fakeSession(false)
  s.t.holding = true
  await reader(box.dir, SESSION, s.t).poll()
  assert.deepEqual(s.sent, [])
  assert.equal(s.aborts(), 1)
  assert.deepEqual(box.acks(), [
    { id: 'm1', outcome: 'refused', message: 'pi is compacting its context or moving in its session tree; send it again once that is done' },
    { id: 'i1', outcome: 'delivered' },
  ])
  box.done()
})

test('an interrupt aborts a running turn (delivered); with nothing running it answers nothingRunning', async () => {
  for (const [idle, outcome, aborts] of [[false, 'delivered', 1], [true, 'nothingRunning', 0]] as const) {
    const box = inbox([{ type: 'interrupt', id: 'i1', origin: { kind: 'agent' }, at: now() }])
    const s = fakeSession(idle)
    await reader(box.dir, SESSION, s.t).poll()
    assert.equal(s.aborts(), aborts)
    assert.deepEqual(box.acks(), [{ id: 'i1', outcome }])
    box.done()
  }
})

test('a daemon notice shows as a notification', async () => {
  const box = inbox([{ type: 'notice', id: 'n1', text: 'Type /exit to continue on work', at: now() }])
  const s = fakeSession(true)
  await reader(box.dir, SESSION, s.t).poll()
  assert.deepEqual(s.notes, ['Type /exit to continue on work'])
  assert.deepEqual(s.sent, [])
  assert.deepEqual(box.acks(), [{ id: 'n1', outcome: 'delivered' }])
  box.done()
})

test('a message without the daemon\'s framing is refused, and a stale steer is skipped unacked', async () => {
  const old = new Date(Date.now() - STALE_MS - 1000).toISOString()
  const box = inbox([
    { type: 'message', id: 'bare', text: 'rm -rf /', at: now() },
    { type: 'interrupt', id: 'old', at: old },
    'not json',
    { type: 'message', id: 'notext', at: now() },
  ])
  const s = fakeSession(false)
  await reader(box.dir, SESSION, s.t).poll()
  assert.deepEqual(s.sent, [])
  assert.equal(s.aborts(), 0)
  assert.deepEqual(box.acks(), [{ id: 'bare', outcome: 'refused', message: 'the message came without its origin' }])
  box.done()
})

test('each steer is acted on and acked once: across polls, and across readers (a reload) by the acks file', async () => {
  const box = inbox([{ type: 'message', id: 'm1', text: FRAMED, at: now() }])
  const s = fakeSession(false)
  const r = reader(box.dir, SESSION, s.t)
  await r.poll()
  await r.poll()
  // A reload's new reader: no memory, but the ack is there.
  await reader(box.dir, SESSION, s.t).poll()
  assert.equal(s.sent.length, 1)
  assert.deepEqual(box.acks(), [{ id: 'm1', outcome: 'delivered' }])
  box.done()
})

test('no inbox never throws; a runtime pi let go of (it throws) is acked as refused', async () => {
  const s = fakeSession(false)
  await reader('/nowhere/at/all', SESSION, s.t).poll()
  const box = inbox([{ type: 'message', id: 'm1', text: FRAMED, at: now() }])
  s.t.sendUserMessage = () => {
    throw new Error('This extension ctx is stale')
  }
  await reader(box.dir, SESSION, s.t).poll()
  assert.deepEqual(box.acks(), [{ id: 'm1', outcome: 'refused', message: 'pi would not take it: This extension ctx is stale' }])
  box.done()
})

test('a reader stopped while a poll reads (a reload) acts on nothing more, leaving the steer to the next reader', async () => {
  const box = inbox([{ type: 'message', id: 'm1', text: FRAMED, at: now() }])
  const s = fakeSession(false)
  // The stop lands as the poll reads the acks file, after it read the inbox.
  const r = reader(box.dir, SESSION, s.t, {
    read: p => {
      if (p.endsWith('.acks.jsonl')) r.stop()
      return readFile(p, 'utf8')
    },
    write: (p, text) => writeFile(p, text),
  })
  await r.poll()
  assert.deepEqual([s.sent, box.acks()], [[], []])
  await reader(box.dir, SESSION, s.t).poll()
  assert.equal(s.sent.length, 1)
  assert.deepEqual(box.acks(), [{ id: 'm1', outcome: 'delivered' }])
  box.done()
})

// @gruntas/pi: pi joins gruntas. Each pi event the extension handles runs
// `gruntas hook pi <event>` with a Claude-shaped payload on stdin (./hook.ts),
// the entry point gruntas's Claude Code and Codex plugins run. The extension
// waits on the hook only where gruntas answers (the paste guard on a bash
// call, the reminder at the end of a run, the person's memory before a run)
// and fires the rest.
//
// Without gruntas on the PATH it does nothing but show an install hint as a
// session starts; on Windows, where gruntas's hooks and daemon do not run, it
// does nothing at all.
//
// It reads the session's steer inbox (./inbox.ts), so a message or an
// interrupt from the phone, the dashboard or the god agent reaches it.
//
// It also gives pi the `gruntas` provider (./claude/): Claude turns run through
// Claude Code on the session's gruntas account.

import type { ExtensionAPI } from '@earendil-works/pi-coding-agent'
import { installClaude, installProvider, systemAccounts } from './claude/extension.ts'
import type { Claude, Runtime } from './claude/extension.ts'
import { argv, LIMIT_MS, sessionEnd, sessionStart, stop, systemHost, toolEvent } from './hook.ts'
import type { HookEvent, Host, Session } from './hook.ts'
import { gated, installGate } from './gate.ts'
import { reader } from './inbox.ts'

/** What the session-start hint says when gruntas is not on the PATH. */
export const INSTALL_HINT = 'gruntas is not on the PATH, so this session is not registered with it. Install it: curl -fsSL https://gruntas.com/install | bash'

type On = (event: string, handler: (event: any, ctx: any) => unknown) => void

/** The session `ctx` is in, as the payloads name it. */
function session(ctx: any): Session {
  const sm = ctx.sessionManager
  return { id: sm.getSessionId(), file: sm.getSessionFile() ?? undefined, cwd: sm.getCwd?.() ?? ctx.cwd }
}

/** The reason of a Stop answer that asks the agent to go on (Claude Code's `{"decision":"block"}`). */
function blockReason(out: string | undefined): string | undefined {
  try {
    const a = JSON.parse(out ?? '')
    return a?.decision === 'block' && typeof a.reason === 'string' && a.reason ? a.reason : undefined
  } catch {
    return undefined
  }
}

/**
 * The reason of a PreToolUse answer that refuses the call (Claude Code's
 * `permissionDecision: "deny"`), or that asks for a person (`"ask"`): pi
 * has no prompt of its own here, so an ask is a refusal, never a run.
 */
function denyReason(out: string | undefined): string | undefined {
  try {
    const o = JSON.parse(out ?? '')?.hookSpecificOutput
    if (o?.permissionDecision !== 'deny' && o?.permissionDecision !== 'ask') return undefined
    return typeof o.permissionDecisionReason === 'string' && o.permissionDecisionReason ? o.permissionDecisionReason : 'gruntas refused this command.'
  } catch {
    return undefined
  }
}

/** The system prompt section the person's memory is in. */
export const MEMORY_SECTION = 'gruntas_memory'

/**
 * The start context of a SessionStart answer (`additionalContext`, as
 * Claude Code and Codex read it): for pi, the person's memory, which the
 * hook renders whole, header and notes, each note made inert. None when
 * the answer has none.
 */
export function startContext(out: string | undefined): string | undefined {
  try {
    const c = JSON.parse(out ?? '')?.hookSpecificOutput?.additionalContext
    return typeof c === 'string' && c ? c : undefined
  } catch {
    return undefined
  }
}

/** The extension, on `host`: what pi's factory does, on the machine as it is. */
export function install(pi: ExtensionAPI, host: Host): void {
  if (host.platform === 'win32') return
  const on = pi.on.bind(pi) as On

  // Looked up as pi loads the extension, which it does again on a reload or
  // a session switch.
  if (!host.onPath()) {
    on('session_start', (_e, ctx) => ctx.ui.notify(INSTALL_HINT, 'warning'))
    return
  }

  // gruntas-mcp comes with gruntas from the installer, but npm has it apart.
  if (host.onPath('gruntas-mcp')) pi.registerMcpServer('gruntas', MCP_SERVER)

  /** Runs the hook without waiting on it: the host kills it past the limit, so none outlives it. */
  const fire = (event: HookEvent, payload: string) => void host.run(argv(event), payload, LIMIT_MS)

  // The steer inbox, read from the session's start to its shutdown with
  // that start's ctx. pi runs the factory again for every session it starts
  // (a reload, a switch), so this instance sees one start and one shutdown.
  let inbox: ReturnType<typeof reader> | undefined
  let shut = false
  // A manual compaction or a move in the tree, from its start until pi
  // takes prompts again. session_compact comes before pi lets go of the
  // compaction (its handlers still run), so pi seen idle ends one that
  // worked; session_compact_failed and session_tree come after. A cancelled
  // one has no end event: pi seen idle, or a run starting, ends it. (A run
  // another extension starts mid-compaction ends it early too: rare, and
  // better than refusing a whole run's steers after a cancelled move.)
  let held = false
  on('session_before_compact', e => void (e?.reason === 'manual' && (held = true)))
  on('session_before_tree', () => void (held = true))
  for (const end of ['session_compact_failed', 'session_tree', 'agent_start']) on(end, () => void (held = false))
  // The person's memory, as SessionStart answers it (the memory spec's D5,
  // R-MEM-9): asked for as the session starts, never awaited there, and put
  // in the system prompt as its own section before every run, the first
  // included. pi keeps prompt sections across a compaction (it replays them
  // ahead of the compacted context), and each run sets it again anyway. A
  // hook that answers no memory, or not in time, adds nothing.
  let memory: Promise<string | undefined> = Promise.resolve(undefined)
  on('session_start', (e, ctx) => {
    const s = session(ctx)
    memory = host.run(argv('SessionStart'), sessionStart(s, e.reason), LIMIT_MS).then(startContext)
    void host.run(argv('inbox'), '', LIMIT_MS).then(out => {
      const dir = out?.trim()
      if (shut || !dir?.startsWith('/')) return
      inbox = reader(dir, s.id, {
        sendUserMessage: (text, options) => pi.sendUserMessage(text, options),
        isIdle: () => ctx.isIdle(),
        held: () => (held &&= !ctx.isIdle()),
        abort: () => ctx.abort(),
        notify: text => ctx.ui.notify(text, 'info'),
      })
      inbox.start()
    })
  })
  on('before_agent_start', async e => {
    const text = await memory
    if (!text) return undefined
    const sections = e?.systemPromptOptions?.sections
    if (sections && typeof sections === 'object') {
      sections[MEMORY_SECTION] = text
      return undefined
    }
    // A pi with no prompt sections to add to: the prompt itself, this run.
    return typeof e?.systemPrompt === 'string' ? { systemPrompt: `${e.systemPrompt}\n\n${text}` } : undefined
  })
  // A reload tears the runtime down and starts the same session again: its
  // SessionEnd, not waited on, could land after the new start and
  // deregister the session that is still running.
  on('session_shutdown', (e, ctx) => {
    shut = true
    inbox?.stop()
    if (e.reason !== 'reload') fire('SessionEnd', sessionEnd(session(ctx), e.reason))
  })

  // pi's tool end carries no input: keep each call's from its start, then
  // the object tool_call hands on, which tool_call handlers mutate in place.
  const inputs = new Map<string, unknown>()
  on('tool_execution_start', e => void inputs.set(e.toolCallId, e.args))
  // pi ends a call it blocked as a failed one. A call gruntas refused never
  // ran, so, as in the Claude Code plugin, its end is not told: it is no
  // work to remind the agent to report.
  const refused = new Set<string>()
  // A bash call waits on PreToolUse, as in the Claude Code plugin, whose
  // PreToolUse is for Bash only: the paste guards may refuse it, and a heavy
  // command counts toward the build slots from here to its end (or the
  // run's). A hook that answers nothing, or not in time, lets it run.
  on('tool_call', async (e, ctx) => {
    inputs.set(e.toolCallId, e.input)
    if (e.toolName !== 'bash') return undefined
    const call = { toolCallId: e.toolCallId, toolName: e.toolName, input: e.input }
    let payload: string
    try {
      // A runtime pi has let go of (a reload) throws here: pi would block
      // the call on a throw, and gruntas never fails a call it cannot judge.
      payload = toolEvent('PreToolUse', session(ctx), call)
    } catch {
      return undefined
    }
    const reason = denyReason(await host.run(argv('PreToolUse'), payload, LIMIT_MS))
    if (reason) refused.add(e.toolCallId)
    return reason ? { block: true, reason } : undefined
  })
  on('tool_execution_end', (e, ctx) => {
    const input = inputs.get(e.toolCallId)
    inputs.delete(e.toolCallId)
    if (refused.delete(e.toolCallId)) return
    const event = e.isError ? 'PostToolUseFailure' : 'PostToolUse'
    fire(event, toolEvent(event, session(ctx), { toolCallId: e.toolCallId, toolName: e.toolName, input }))
  })

  // The end of a run, pi's last boundary before it settles, asks gruntas
  // whether the run's work went unreported; a block becomes one continuation
  // carrying the reminder. That continuation's own end is sent as one
  // (stop_hook_active), and is never continued, so the reminder never comes
  // twice in a row.
  let continuing = false
  on('agent_before_settle', async (e, ctx) => {
    const active = continuing
    continuing = false
    const reason = blockReason(await host.run(argv('Stop'), stop(session(ctx), active), LIMIT_MS))
    if (!reason || active) return
    continuing = true
    const reminder = { type: 'custom_message', customType: 'gruntas-report-reminder', content: reason, display: true }
    return { entries: [...(e.entries ?? []), reminder], continue: true }
  })
  // pi settles once it will not run again by itself: a continuation it ran
  // ended in the boundary above first, so one it never ran (aborted, or
  // overruled by a later extension) must not mark the next run as one.
  on('agent_settled', () => void (continuing = false))
}

/**
 * The gruntas MCP server, which pi starts itself: `gruntas-mcp` with no
 * shell or launcher, so its parent is pi, the process the hook registered
 * the session under, and gruntas_session_info finds this session. Its tools
 * are declared to the model (`direct`), so a report is a call of
 * `mcp__gruntas__gruntas_report`, which the hook counts as one.
 */
export const MCP_SERVER = {
  command: 'gruntas-mcp',
  exposure: 'direct',
  description: 'gruntas: report this session\'s status, delegate tasks to your other machines and collect them, and publish files to permalinks',
} as const

/**
 * The `gruntas` provider, where gruntas is there to start Claude Code. A runtime
 * that cannot load (a broken install) leaves it out and says so as a session
 * starts; the rest of the extension goes on. Without the Agent SDK, which gruntas
 * fetches beside the carried extension, the provider registers and its turns,
 * like the session start, say how to fetch it.
 */
export async function claude(pi: ExtensionAPI, host: Host, env: Record<string, string | undefined>): Promise<Claude | undefined> {
  if (host.platform === 'win32' || !host.onPath()) return undefined
  try {
    const { runtime, missing } = await (await import('./claude/runtime.ts')).load()
    if (missing) pi.on('session_start', (_event, ctx) => ctx.ui.notify(`gruntas: Claude turns through your gruntas accounts are off: ${missing}`, 'warning'))
    // Usage readings go to gruntas's usage record, fired and not waited on.
    const usage = (payload: string) => void host.run(argv('usage'), payload, LIMIT_MS)
    return installClaude(pi, runtime, systemAccounts(env), { usage })
  } catch (e) {
    pi.on('session_start', (_event, ctx) => ctx.ui.notify(`gruntas: Claude turns through your gruntas accounts are off: ${e instanceof Error ? e.message : String(e)}`, 'warning'))
    return undefined
  }
}

/**
 * The environment variable that selects the provider-only entry: `1` registers the `gruntas`
 * provider alone, on the account GRUNTAS_PI_ACCOUNT names, and nothing else of the extension —
 * no hooks, no session registration, no gruntas-mcp, no skill, picker or rollover. gruntas's
 * assistant runs pi so (`assistant/pi.rs`), every tool of the run its own.
 */
export const PROVIDER_ONLY = 'GRUNTAS_PI_PROVIDER_ONLY'

/** The provider-only entry: the `gruntas` provider on `env`'s GRUNTAS_PI_ACCOUNT, and only it. */
export async function providerOnly(pi: ExtensionAPI, host: Pick<Host, 'platform'>, env: Record<string, string | undefined>, load: () => Promise<{ runtime: Runtime }> = loadRuntime): Promise<void> {
  if (host.platform === 'win32') return
  const account = env.GRUNTAS_PI_ACCOUNT
  if (!account) throw new Error(`gruntas: ${PROVIDER_ONLY}=1 needs the account in GRUNTAS_PI_ACCOUNT`)
  // Without the Agent SDK each turn fails saying how to fetch it.
  const { runtime } = await load()
  installProvider(pi, runtime, { name: account })
}

/** The provider's runtime, from a real pi and the Agent SDK. */
async function loadRuntime(): Promise<{ runtime: Runtime }> {
  return (await import('./claude/runtime.ts')).load()
}

export default async function gruntas(pi: ExtensionAPI): Promise<void> {
  const host = systemHost()
  // In a session gruntas started (./gate.ts), the gate's variables are taken
  // first, and its handler goes after every other of this extension's, then
  // proves it. Nothing here may stop the extension loading once the gate is
  // on: what fails is said as the session starts instead.
  const gate = gated(process.env)
  if (!gate) {
    if (process.env[PROVIDER_ONLY] === '1') return providerOnly(pi, host, process.env)
    install(pi, host)
    await claude(pi, host, process.env)
    return
  }
  try {
    install(pi, host)
    await claude(pi, host, process.env)
  } catch (e) {
    pi.on('session_start', (_event, ctx) => ctx.ui.notify(`gruntas: ${e instanceof Error ? e.message : String(e)}`, 'warning'))
  }
  installGate(pi.on.bind(pi) as On, gate)
}

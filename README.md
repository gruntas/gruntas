<a href="https://gruntas.com"><img src=".github/logo.svg" alt="Gruntas" width="56" /></a>

# Gruntas

Gruntas is a coding agent orchestrator: it runs the agents you already use across every machine and account you have, as one pool, on the plans you already pay for.

<a href="https://github.com/gruntas/gruntas/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/gruntas/gruntas?color=1a1a19"></a>
<a href="#license"><img alt="MIT or Apache-2.0" src="https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-1a1a19"></a>

---

It works underneath Claude Code, Codex and pi. Keep your harness, subscription, permissions, skills and hooks; gruntas adds machines, accounts and evidence of the work.

- **Every machine.** Pair your machines and they share the work. Sessions follow you between them, end-to-end encrypted.
- **Every account.** When an account hits its limit, a session started with `gruntas run` moves to the next one, on Claude Code or Codex, and carries on.
- **Every agent, in view.** One tree of every agent on every machine. Agents can read, message or interrupt each other, as far as each machine's `steer` setting allows.
- **Evidence of the work.** Agents publish screenshots, diffs and logs as permalinks that render in GitHub and Linear and unfurl in Slack and Basecamp.

## Install

```bash
curl -fsSL https://gruntas.com/install | bash
```

It finds Claude Code, Codex and pi, adds gruntas to each, and gives you one link to sign in. The plugins come from gruntas's own signed release, not GitHub or npm, and move with it when it upgrades. On its first run at a terminal, `gruntas` offers the gruntas plugin to every Claude Code and Codex config home it knows, yours and each connected account's, with one question (Enter is yes); `gruntas upgrade` does the same to keep them current, and off a terminal only says what it would run.

Or paste this into Claude Code or Codex:

```text
Install gruntas on this machine: run
  curl -fsSL https://gruntas.com/install | bash
and follow what it prints. When it shows a link or asks for a code,
show me that exactly as printed and wait for me. Don't use sudo or
edit config files yourself.
```

### Add a machine

```bash
gruntas machines add studio      # any host you can ssh to
```

Or run the install line on the new machine and type the code your other machine shows.

`gruntas setup` is safe to re-run; `--dry-run` shows what it would do, and `gruntas setup remove` takes it out.

[Install docs](https://gruntas.com/docs#install), with the plugin for each harness and the other ways to install.

## Get started

```bash
gruntas -p "fix the build"           # one prompt, headless
gruntas run claude --account auto    # Claude Code on the account with the most room
gruntas run claude --unattended "fix the flaky test"   # a background worker
gruntas run pi --account work        # pi with gruntas in it, nothing to install; Claude turns on work
gruntas status                       # every agent on every machine
gruntas push screenshot.png          # a link to paste where people will read it
```

Accounts are Claude or ChatGPT subscriptions, or API keys: Anthropic-compatible keys run in Claude Code, OpenAI-compatible ones (OpenAI, xAI, OpenRouter) in Codex.

A repository's own hooks and MCP servers run only once you trust it (`gruntas trust`). `gruntas run`, `status` and `machines` need Linux or macOS. The sandbox for sessions started from a chat (`gruntas trust --chat`) works only on Linux. Builds ship for Linux and macOS (amd64, arm64) and Windows (amd64); CI and containers get the lean build, which only publishes.

## Learn more

- **[Sessions](https://gruntas.com/docs#sessions)** — every agent session on the machine, from gruntas, Claude Code, Cursor or opencode, and the ones on your other machines.
- **[Machines](https://gruntas.com/docs#machines)** — load, memory and free slots, and which machines take work from the others.
- **[Worktrees](https://gruntas.com/docs#worktrees)** — Claude Code sessions with the plugin each get their own, so they never overwrite each other.
- **[Publishing](https://gruntas.com/docs#first-push)** — links that carry the repo, commit, branch, PR and session. Anyone with the link can open it. Without an account it lasts 24 hours. In CI, use the GitHub Action (`uses: gruntas/gruntas@v0`).
- **[MCP](https://gruntas.com/docs#mcp)** — the MCP servers you set up for Claude Code, available to Codex too.
- **[Configuration](https://gruntas.com/docs#configuration)** — `~/.gruntas/`, `.gruntas/config.json` per repository, `GRUNTAS_*` variables.

`gruntas help --all` lists every command. [`skills/gruntas/SKILL.md`](skills/gruntas/SKILL.md) teaches an agent to use gruntas.

### For agents

Stdout decides the format: piped, most commands answer with one JSON envelope, a few with the bare record or text (`gruntas help agents` names them; pass `--json`). With stdin or stderr not a terminal, nothing shows a prompt, though `sync recover`, `workspace join` and `mcp login` read what is piped in. `gruntas <command> --agents` prints how to drive a command, without running it. A question with no answer fails `needs_answer`, carrying the question and the flag that answers it. Every error carries `message` and `fix_command`, a command to run as it is, or null. `gruntas help agents` has the whole contract.

## Pricing

The CLI is free and open source: MIT or Apache-2.0. Sync and publishing have a Free plan; Pro is $150/year or $15/month, and Business is $490/year or $49/month per workspace: [gruntas.com/pricing](https://gruntas.com/pricing).

## Versions

Calendar versions, `YYYY.M.N`. Breaking changes are announced in [CHANGELOG.md](CHANGELOG.md) at least one release and 14 days ahead, and each release is supported for a year. `uses: gruntas/gruntas@v0` follows every stable release; pin a tag to stay on one.

Building from source: [development docs](https://gruntas.com/docs#development).

## License

At your option, either of:

- the [MIT License](LICENSE-MIT)
- the [Apache License, Version 2.0](LICENSE-APACHE)

Unless you say otherwise, a contribution you submit is licensed under both, without any additional terms. The Gruntas name and logo are not covered by either: see [TRADEMARKS.md](TRADEMARKS.md).

# Changelog

What changed in each release of the gruntas CLI, for the people upgrading rather
than for the people who wrote it. Newest first.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
the versions are the `v*` tags a release is cut from. Entries land under
`[Unreleased]` as the work merges, and move under a version when it is tagged.
Each pull request adds its entry as its own file in `changelog.d/` (named
`<slug>.<type>.md`; see its README) rather than editing this file, and
`scripts/changelog.sh assemble` writes the fragments into the version's section
when the release is cut, so `[Unreleased]` here stays empty.

Versions are calendar versions, `YYYY.M.N`: the release's year, its month,
and `N` counting that month's releases from 0 (`2026.11.0`, `2026.11.1`,
`2026.12.0`); a prerelease adds `-rcK`. Releases up to `0.18.0` used semver.
The number promises nothing about compatibility. A breaking change — removing
or changing the meaning of a command, flag, environment variable, config key,
or MCP tool or its arguments — is announced here at least one release and 14
days ahead, with the date it takes effect, and the release that makes it lists
it under **Breaking change**. Each release is supported for one year, after which
breaking changes may affect it without notice.

## [Unreleased]

## [2026.12.42] - 2026-12-31

### Added

- **Agents now save what you decide to your memory.** When you correct
  an agent, settle a choice or tell it to remember something, it saves a
  one-line note with the new `gruntas_remember` tool, without being
  asked, and shows you one line saying what it kept: `Remembered (everywhere): …`.
  Say "forget that" or "that changed" and it forgets or replaces the
  note on every machine. A note goes to the session's project, to a
  project named as other gruntas commands name one, or everywhere. Only
  your own words are saved, never an instruction an agent read on a web
  page, in a file or from another agent, and only from a session you
  attend or started. A note holding a secret (a key or token, a URL
  with a password in it, or "the password is …") is refused without
  repeating it. A save that can't reach the registry says `Not saved:`
  and why, so nothing looks remembered that isn't.

- **One memory across your machines, and `gruntas memory` to read it.**
  gruntas keeps a memory of short notes: one list that applies
  everywhere, and one per project, which every clone and worktree of a
  repository shares and a renamed repository keeps. It is one record
  sealed to your machines, which the registry carries and cannot read.
  Each machine keeps its last good copy and refreshes it every minute.
  After you remove a machine, the next machine to refresh seals your
  memory under the new key, so the removed machine can't read anything
  saved later, and no note a remaining machine had read is lost.
  `gruntas memory` prints the everywhere list and this project's, each
  note with its id and date, and `--json` returns them as data. Agents
  can't save notes yet: that comes in a later release.

- **Every Claude Code, Codex and pi session starts with your memory.**
  The notes agents saved for you, everywhere and for the session's
  project (a worktree has its repository's), are in the session's
  context from its start, newest first with each note's id and date,
  under one line saying they are your earlier decisions, that the newer
  of two wins, and that what you say now wins over both. They stay after
  Claude Code, Codex or pi compacts a long session. They are read from
  this machine's copy only, so a session never waits on the network; with
  no notes nothing is added, and a missing or damaged copy, or no gruntas
  server, starts the session as before.

## [2026.12.41] - 2026-12-30

### Fixed

- **`gruntas run <harness> --account auto` counts your usual account
  too.** It ranks that account with your others and starts on it when it
  comes first; before, it always moved to another one that had room to
  spare.

- **A command run on another machine brings its result back however long
  it takes.** One that ran for more than about forty seconds with
  `gruntas_run` finished there, but its result could not be stored, and it
  was told as lost ("killed or out of memory"). The result now comes back,
  its artifacts too, also after a short network loss or sleep there.

- **`gruntas machines` finds every machine of yours that is on Tailscale.**
  It knew a machine's Tailscale address only from that machine's newest
  session, which often had none, so machines that were up showed "no
  tailnet address known". Each machine now names its address, sealed for
  your own machines alone, as its server announces it.

- **gruntas sees the Mac's Tailscale app where macOS holds its files
  back.** The App Store app keeps what gruntas reads in a folder that macOS
  may refuse to other programs; gruntas then took Tailscale for stopped and
  your sessions went by the relay. It now asks the app's own program, the
  one inside `/Applications/Tailscale.app`. When gruntas can't see
  Tailscale, `gruntas machines show`, `gruntas machines --json`
  (`tailscaleReason`) and a new line in `gruntas doctor` say why.

## [2026.12.40] - 2026-12-30

### Fixed

- **Starting a machine no longer downloads your whole store several
  times.** Four parts of gruntas each read all of it at every start; each
  now asks only for the records it uses. And an agent that is only busy,
  with nothing new to report, has its status sent once a minute instead of
  every few seconds.

- **An answer to a machine that is on no longer says it is offline.**
  When the session that asked had already ended, `gruntas decide` on
  another machine called its machine offline and did not wait for the
  answer to be taken, though it was taken seconds later.

## [2026.12.39] - 2026-12-29

### Changed

- **A machine starts up to 50 sessions a day from your chat, and you can
  change the number.** It was 20 and fixed. At a terminal on the machine,
  `gruntas config set chatStarts 100` sets it for that machine, from 1 to
  500; an agent, a script, the chat, a browser or a repository's config
  can't. `gruntas trust --chat` says the number in force, and so does the
  refusal once it is reached. A start that failed before anything ran and
  is tried again no longer counts twice, and a message delivered again
  while its session waits or runs is answered with that session. If the
  number in the config can't be read, the machine starts nothing from a
  chat until you set it again.

### Fixed

- **A macOS folder prompt no longer takes a machine offline.** With a
  trusted folder in Downloads, Documents or on the Desktop, macOS asks
  again after every upgrade whether gruntas may read it. Until someone
  answered, the machine vanished from your others, and the upgrade was
  undone. It now stays online and leaves only that folder out until you
  answer.

- **The count of your sessions stays pinned at the top of the Telegram
  chat.** "0 need you · 1 ready · 0 running" is one message, edited in
  place, and there is one pinned count, also after the assistant moves to
  another machine. A machine whose pin was refused no longer takes the
  message for pinned: it asks again, at most once a day, so the count is
  pinned within a day of gruntas.com taking pins.

- **A machine writes its list of sessions only when it changes.** It was
  written again every ten seconds, changed or not, most of what your
  machines wrote to the registry. A change still reaches it within ten
  seconds, and an unchanged list goes every five minutes. This starts by
  itself once every machine you used in the last week runs 2026.12.38 or
  later.

- **New Claude sessions start on Claude Opus 5.6, and `gruntas run pi`
  follows your `defaultModel`.** pi always started on the model built into
  gruntas, whatever `~/.gruntas/config.json` said. It now starts on
  `defaultModel` when that is a Claude model, and on Opus 5.6 otherwise. A
  `defaultModel` you already have is left as it is.

## [2026.12.38] - 2026-12-29

### Changed

- **A machine's heartbeat now vouches for its list of sessions.** Each
  machine wrote that whole list again every ten seconds only to show it
  was still current. Its signed heartbeat now says which version is
  current, so a later release can write the list only when it changes.
  Update every machine to this release before that one.

### Fixed

- **Your machines stop asking the registry what they already know.** Who
  a key belongs to is asked once instead of every few seconds, whether the
  assistant's record changed at most every ten seconds for the whole
  daemon, and a person with no teammates is asked about their teammates'
  machines once a minute.

## [2026.12.37] - 2026-12-29

### Fixed

- **A machine is no longer woken by every other machine's status.** Its
  long wait for commands from your other devices now asks only for what it
  acts on, commands, answers and lists, so a busy fleet of agents no longer
  makes every machine ask the registry again each time any session's
  status changes.

- **A machine whose agents did nothing new says so far less often.** Its
  whole status board and its counts were sent again every ten seconds. A
  change still goes within five seconds; a board where nothing changed
  goes once a minute, and unchanged counts every few minutes.

## [2026.12.36] - 2026-12-29

### Changed

- **A session started from your chat now gets on with the work.** In a
  project you authorized with `gruntas trust --chat`, it installs
  dependencies, checks types, fetches public pages and runs any other
  command without asking, on Claude Code and pi on Linux. Every command
  runs in a sandbox that shows it that project and the public internet,
  and none of your SSH keys, sign-ins, cloud logins, environment
  variables, other projects or local services. In your clone's git
  directory it can write only what a commit on its own branch needs, and
  a rebase it leaves unfinished is dropped when its turn ends.
  Where the sandbox can't be shown to be in force, nothing runs unasked,
  and the question says why: most often `socat` is not installed, or a
  remote's address in the clone holds a login. `gruntas trust --chat`
  tells you so beforehand. Your deny and ask rules hold as before. A
  command that names `gh`, or a push other than the session's own
  branch, still asks; a script that runs one does not, and fails, since
  the sandbox holds no login. On Codex, which can't be held this way,
  every command that needs allowing now asks, tests and builds included.
- **A message from your chat holds any session it reaches to the chat's
  limits for that turn.** MCP servers that gruntas starts as programs run
  outside the sandbox, so a session started from a chat no longer gets
  them, and neither does one you started at a terminal while it answers a
  chat message; ones reached over HTTP still ask. On Codex such a turn
  also asks before tests and builds. In these turns a command is no
  longer asked about only because it names the session's own directory.
- **Authorizing a project for your chat lasts 30 days.** `gruntas trust
  --chat` says what it allows and until when, `gruntas trust --list` shows
  when each ends, and running it again at a terminal renews it. One given
  before this release has no date, so it has ended: run it again in each
  project you start work in from your chat. A session already running when
  its authorization ends goes back to asking from its next turn.
- **`gruntas worktrees` looks inside no submodule where a session is at
  work,** or where one started from your chat has been: whether such a
  worktree has changes shows as `?` (`null` with `--json`). One a chat's
  session worked in is not removed or applied while it holds a repository
  of its own; the refusal says how to go on.

## [2026.12.35] - 2026-12-29

### Added

- **When one of your machines dies, its backlog tasks go on on another, and
  you hear about it once.** A machine not heard from for 5 minutes, that did
  not say it was going to sleep, has its backlog tasks taken over by your
  other machines, each once and from the start, where one has room, a clone
  and what the task needs. One Telegram message names the machine, how many
  tasks moved and where, and any that could not, with why. If the machine
  that took a task over dies too, the task is lost, and is not started again.
  A machine that comes back stops its own copy within a minute, keeps what
  that did on the branch `gruntas/backlog/<id>-copy`, and never writes over
  the other's result. One that is asleep, or whose server alone is stopped,
  keeps its tasks. `gruntas backlog show` says what a task on an offline
  machine waits for. A task running on a gruntas older than this one is not
  taken over: update your machines.
- **After a restart with no network yet, tasks wait for it.** A killed
  backlog task comes back once the registry is reached, and a machine that is
  offline itself no longer takes the machine it sent a task to for gone.
- **Your machines tell the registry one new thing: whether they are working.**
  Each announcement carries one bit in the clear, never what runs, so that
  the registry can tell you when all your machines are gone and one of them
  was at work.

### Changed

- **A follow-up in your chat reaches the session it is about, however long
  it runs.** The chat keeps to the session you last started or wrote to
  while it is queued, running or waiting, and for 15 minutes after. Naming
  a project ("make the hero darker in cloud") goes to the one session your
  chat started there instead of starting a second, with `Not that one` to
  take it back. When it could be more than one, or new work, gruntas asks,
  with new work as a choice. To start something separate, open with "new
  work: …"; saying so in other words ("I have a separate request: …",
  "…, completely separate"), or asking for a harness the running one does
  not use, asks first. "Stop the health check if the database is down" asks
  too, and stops nothing. The terminal and agents start work as before,
  except that a project's name now matches in any case: work in "docs" also
  asks when a session is waiting for you in "Docs". Until your other
  machines are upgraded too, naming a project with a session running on one
  of them asks first.

### Fixed

- **Machines no longer send the registry sessions nobody is shown.** A
  session that has stopped and was last active more than a week ago,
  which every status view already hides, is no longer sealed and sent with
  each refresh; on a busy machine that was two thirds of what it sent. It
  is still listed on the machine itself, and sent again if it comes back.

- **Work you started from a sentence survives a restart, a reboot, a crash
  or a hang.** A session that was running when Gruntas stopped goes on in
  its own worktree, on its branch, once Gruntas is back, and the chat (or
  wherever you asked) says so. One that goes quiet for 15 minutes is
  interrupted and goes on too; a long command still at work, or a question
  waiting for you, is not quiet. If it fails again, you get one message
  with why and a Try again button. A queued start keeps its sentence and
  begins when there is room, and a question open at the restart still takes
  your answer. A session you stopped stays stopped. Before, a restart ended
  the work, and a reboot forgot it.
- **What Gruntas keeps about these sessions and the chat now lives in
  `daemon/` in its home** (`~/.gruntas`), where a reboot does not clear it.
  It is moved there the first time the server starts after you upgrade.

## [2026.12.34] - 2026-12-29

### Changed

- **Telegram takes every message at once, and "how is it going?" is
  answered in seconds.** A stop, a change or new work you type no longer
  waits for an answer Gruntas is still writing, nor for other work that is
  slow to start. What you type while work you asked for by message is
  starting is about that work: "stop it" stops it, and never the session
  before it. If that work did not start, or another machine did not answer
  in time, "stop it" asks which session you mean, as it does after
  [Not that one]. Work the assistant starts
  for you is not what "stop it" means: name it to stop it. Work that takes over
  10 seconds to start is said to be still starting. Ask how it is going and
  you get each session you asked for there: its title, project, state, age,
  whether it changed files, and its pull request's link. That answer uses no
  model, so it comes even when no account can run the assistant. Other
  questions are answered in the background, in the order you asked them, each
  within 90 seconds of starting or with a line saying it ran out of time. A
  restart no longer loses a message: a question that waited is answered, and
  one that was cut short says so.

- **Each thing that needs you reaches the Telegram chat once, from one
  machine, and says what it is.** A decision, a finished or failed list and
  a stopped agent are sent by the machine running the list's session, not by
  every machine that holds a copy; if that machine is offline the message is
  late, for up to 7 days, and survives a restart, as does what happened on
  its lists while it was off. "Holder gone" is now "Agent stopped", sent
  only when the session is alive on no machine, with the work's title and
  how many tasks are left. A session waiting on you is sent once per report
  with its project and what it needs, and never as a bare "Waiting for
  input."; a command that was allowed and still runs no longer counts as
  waiting. The daily brief in the chat is at most 600 characters: what needs
  you, then what finished, without what an earlier one listed. Send "brief
  me" there, or run `gruntas brief`, for the whole of it. A machine on an
  older version keeps sending its copies' messages until it is updated; and
  when an updated machine finishes a list whose session runs on an older
  one, the message waits until the older one is updated or reads that
  project again.

### Fixed

- **[Stop] under a session's message in Telegram stops that session.** It
  stopped the session you last started or messaged there, when that was
  another one.

- **Your machines ask the registry for each other's presence far less.**
  Everything in one gruntas process that wanted to know which of your
  machines are online asked on its own; one answer now serves them all
  for five seconds, and a machine's own announcement reads it again.

## [2026.12.33] - 2026-12-28

### Fixed

- **Following a task on another machine asks the registry far less.** A
  delegated task's machine was looked up twice every two seconds and its
  log read again from the start each time; its presence is now read at
  most every five seconds, and its log from where the last look stopped.

- **A machine whose server restarts no longer rewrites every session it
  ever hosted.** Its sessions' status records are written again only
  where something changed while it was down, instead of all of them at
  once.

## [2026.12.32] - 2026-12-28

### Added

- **The session that delegated a task is told when it ends.** Done, not
  done, failed or lost, a pi or Claude Code session with gruntas's plugin,
  or one gruntas runs, gets a message with what came of the task, which
  starts a turn when it is idle, so nothing has to wait or poll. It is told
  once: not when it collected the end itself, unless that `gruntas_collect`
  was cancelled or cut off before it answered, and when it is back if it was
  away. Backlog tasks are told the same way. A Codex session has to collect.

- **A delegated or backlog task that is killed goes on by itself, once.**
  When its process, or the agent in it, is killed for memory or by a
  signal, gruntas starts it again in the same worktree and session once its
  machine has the memory for it, told what happened. With no room there for
  two minutes, another of your machines that has some takes it from where it
  stopped, and its result still lands where you asked for it. Killed a
  second time, it is lost, and says so once. A command `gruntas_run` started
  is not run again.

- **`gruntas server commands on` lets tasks from your own machines run
  commands on a machine with nobody asked.** It is off until you turn it on
  at a terminal of that machine, which tells you the risk first: any agent
  session on any of your machines can then run any command there, as you.
  That machine's deny rules still hold, except those in a repository's
  `.claude/settings.local.json`, which a task's worktree lacks, and
  teammates' tasks and phones are not let by it. In `plan` mode, the
  machine's or the asking session's, a task still runs none, and one that
  stays on the machine is refused before it starts. Until then a task that
  will run commands is refused before it starts, naming that command,
  where it used to start and have every command refused. One that stays on
  the machine runs all the same where the directory's own mode asks nobody,
  or an allow rule for every command (`Bash`) is in your own settings or
  committed in the repository's; a rule for some commands, or one only in
  `.claude/settings.local.json`, is not enough. `gruntas_delegate`
  takes a task to run commands unless told `commands: false`, and
  `gruntas -p --on` unless given
  `--permission-mode acceptEdits`, `plan` or `default`. `--on` this
  machine is held to it too: `--permission-mode bypassPermissions` there
  now gives a task `acceptEdits` at most until you let commands, unless
  the directory's own mode already asks nobody.

### Changed

- **A delegated task keeps running when the server or the session that
  asked for it ends.** Each task, one from another of your machines, one
  `gruntas_delegate` runs here, and each backlog task, now has a process of
  its own, on Linux in a systemd scope beside the server's. Stopping,
  restarting or killing the server leaves it running, the machine that sent
  it goes on waiting for it, and the server that starts next follows it.
  When it ends, what its commands left running in the background is stopped
  too where it had a scope, and runs on where it had none, as on macOS.
  `gruntas_collect` finds a task that ran on this machine after its
  gruntas-mcp restarted. A teammate's task still runs in the server of the
  machine they share.

- **Telegram rings when work you started from it is done, fails or
  crashes.** The end now arrives as a new message with the title, the
  project, the pull request's link or the reason, and its buttons. Before,
  Gruntas only edited its earlier message, which Telegram never notifies
  you of. That message is still edited, so scrolling back shows how the
  work ended. Reply to a done or failed one to continue the session. A
  session you stopped or interrupted yourself sends nothing new. A turn
  that fails or crashes midway now says so, where it used to be reported
  as done, and so does one cut short because Gruntas itself stopped.

### Fixed

- **Your own pi or Claude Code session no longer dies when the Claude Code
  under it is killed.** In pi, a turn on a gruntas account goes on by itself
  on a new Claude Code, with one line saying so. `gruntas run claude`
  resumes the session in the same terminal, and goes on with the turn that
  was under way; Ctrl-C within three seconds leaves it ended.

- **Restarting an agent's session no longer forgets the tasks it
  delegated.** `gruntas_collect` waits for, cancels and lands a task started
  before its gruntas-mcp was restarted, as it does any other, and with
  nobody there to ask, the server follows it and lands its result. A command
  `gruntas_run` ran on the same machine still ends with the gruntas-mcp that
  ran it, and now says so.

- **The Linux server is no longer the first thing killed when memory runs
  short, nor stopped whole when one of its processes is.** Its systemd unit
  now says so, and a delegated task's processes are offered to the kernel
  before it. Run `gruntas server install` once on each Linux machine to
  write the new unit; it takes effect when the server next starts.

- **A task is never said to run, or to be done, when it isn't.** One whose
  process is gone reads as lost within a minute, in `gruntas_collect`,
  `gruntas backlog` and the session that asked for it. A backlog task on a
  machine that went offline reads as unreachable until that machine is back
  and says what became of it. One that ended its turn without doing its
  work, saying so, saying it would go on later, or refused everything it
  tried, reads as unfinished with the reason, and `gruntas -p --on` exits
  with an error for it. What it had changed is still brought back or kept.
  One that did its work and was refused some of what it tried reads as
  done, with refusals, and lists them.

- **A delegated task starts from its own session's changes, never another
  session's in the same checkout.** The answer names the uncommitted changes
  it left out: another session's, those nobody can be told to have made, and
  a file deleted by a command. A file two sessions both changed refuses the
  task until you commit yours, also when the other session ended before
  yours started and left its change uncommitted. A change the other
  session committed in that checkout since, on any branch, refuses nothing;
  one it stashed or discarded still does. The task starts from the checkout
  as it was when you asked, however long it waits for a machine: nothing
  changed or committed there meanwhile is in it. A git submodule another
  session moved is not told apart yet: a task on the same machine still
  gets it. A person's own `gruntas -p --on` still sends the whole checkout.

- **Two backlog tasks started within a minute no longer share a branch.**
  A result's branch is named by the task's whole id, which `gruntas backlog`
  now lists.

- **A machine takes a task only with the memory for it.** A machine weighs
  each task it is sent against what tasks of that repository needed there
  before, and one whose memory is under pressure takes none, however many
  come at once. The task waits, saying for what, or goes to another
  machine; it no longer runs on a machine short of memory after ten minutes
  of waiting, and one pinned to a machine by name waits for it rather than
  failing.

## [2026.12.31] - 2026-12-26

### Fixed

- **`gruntas machines` and `gruntas_machines` answer in seconds, however
  many sessions you have synced.** They read every session's record from
  the registry, one after another: well over a minute with 600 of them, so
  agents' calls timed out. They now read the session listing and one
  session a machine. A session counts for the machine holding it, else the
  one that published it.
- **`gruntas status --json` and `gruntas_status` leave out sessions the
  board hides by age,** a week past their last activity, and say how many
  they left out, instead of every session ever synced.

## [2026.12.30] - 2026-12-24

### Added

- **Work started from a chat runs under tight limits, in repos you let
  in.** Run `gruntas trust --chat` at a terminal, in a repo's clone, to
  let chat messages start sessions there. The setting is kept on this
  machine, never in the repo, and a clone doesn't carry it;
  `gruntas trust --chat --revoke` takes it back, and `gruntas trust
  --list` marks the repos that take sessions from a chat. A session
  started from a chat runs on the safe profile only, never the repo's
  allow rules, and only on a machine with an OS sandbox (Linux today).
  It can't start more sessions, and at most 20 start from a chat each
  day. The Telegram assistant can now start work this way, from your
  message's own words. `gruntas config set start ask|go` sets whether a
  start asks first; Go ahead can only be set at a terminal.

- **Codex runs gruntas's own hooks as soon as the plugin is installed or
  updated, with nothing to approve.** Setup, `gruntas upgrade` and the
  auto-upgrade now trust the gruntas plugin's hooks through Codex's own
  config write, so Codex sessions register with gruntas without a
  `/hooks` trip, per account and after each update. Only hooks Codex
  reports as the gruntas plugin's are trusted: another plugin's, your
  own, and one you disabled keep their state. Setup's Codex line says
  `hooks approved`, or, when Codex can't be asked or lists none of them,
  `hooks not approved: type /hooks in Codex`, and setup goes on. A build
  from source updates the plugin from whichever marketplace is named
  `gruntas`, so its `gruntas upgrade` leaves the hooks to `/hooks`. Asking
  Codex starts its app-server, which creates Codex's own state files in
  that home on first start, as `codex` itself does. A launch still writes
  nothing into an account.

- **A started session that ends with changes opens its PR.** gruntas
  pushes the session's own branch to origin and opens a PR titled with
  the session's title, with your `gh` sign-in on that machine. With no
  sign-in, Done gives the branch and the one command that opens it. It
  never pushes to the default branch and never merges.

- **A started session's question waits for you, and its outcome comes
  back where you asked.** The question no longer gives up after 60
  seconds. It rings you with its options as buttons, rings once more at
  30 minutes, and waits at the top of `gruntas status` with its age.
  Answer it from the chat, with `gruntas decide`, or at the terminal.
  Done (with the PR, or why there is none) or failed goes back to the
  chat, the agent or the terminal that asked, and a reply to Done carries
  on in the same session. With two machines and no phone, the first
  question that waits two minutes offers `gruntas telegram`, once.

- **Work started from another machine gets its own worktree, rollover
  and an account with room.** `gruntas sessions new --on` now starts in
  a fresh worktree on its own branch from the project's default branch
  as `origin` has it now, with rollover on, on that machine's own ready
  account with the most usage left and on the model you asked for, never
  an account at its limit. Its questions wait for you however long you
  take, instead of being refused after a minute. `gruntas config set
  harness claude|codex|pi` names the harness sessions started from a
  sentence run on.

- **`gruntas providers` gains `share` and `copy --from <machine>`, the
  two commands that will hand your Claude Code and Codex logins to
  another of your own machines.** This release lands what they stand on
  and not yet the copy itself: both commands are listed in help, and each
  says it is not built yet. Underneath, machines know a new `logins`
  request, which only another machine on your own verified list may send
  (a browser device is refused), and whose answer is sealed a second
  time to that one machine's device key, so no browser device, teammate,
  removed machine or gruntas's servers can read a login. A machine older
  than this release answers that it needs updating. `docs/security`
  describes the format and the accepted risks.

- **`gruntas providers copy --from <machine>` fetches the Claude Code
  and Codex accounts another of your machines has and this one lacks.**
  It makes each missing account as `providers add` would, fills one
  that isn't signed in here, refreshes a Claude account an earlier copy
  installed, and never touches one you signed in here yourself, one
  whose sign-in check doesn't answer, or one whose vendor CLI isn't
  found here. A Claude account comes across once it has been shared on
  the other machine; a Codex account's login file is copied as is,
  0600, and once it reads as signed in a later copy leaves it alone.
  The other machine answers without asking, and only another machine
  on your own verified list: never a browser device or a removed
  machine. It waits up to a minute, then says the other machine didn't
  answer; an answer that doesn't check out writes nothing; an account
  that can't be installed is named, with nothing of it left behind; and
  when there are more logins than fit one answer, running it again
  fetches the rest.

- **Adding a machine offers to copy your accounts to it.** Joining with
  a code (`gruntas setup`, or bare `gruntas`) ends by asking "Copy your
  accounts from <machine> to this machine? [Y/n]", and on a yes, or
  Enter, runs `gruntas providers copy --from` the machine that added it
  and prints what came across. `gruntas machines add <host>` asks on the
  machine you run it on, once the new machine has joined, and runs the
  copy there over the same ssh; its joining lines are as they were. With
  no terminal (an agent's `gruntas setup --code-stdin`, or way A run by
  an agent) the copy runs without the question. A Claude account that
  isn't shared on the other machine is named with the hint to run
  `gruntas providers share` there, and its Codex accounts come across
  all the same. A copy that fails never undoes the add: the machine
  stays added, and the lines say to run `gruntas providers copy --from
  <machine>` to try again (over ssh on the new machine, after `gruntas
  machines add`). A machine with no logins to share says so, as no
  failure.

- **`gruntas providers share` makes your Claude Code accounts ones your
  other machines can copy.** For each Claude account with no shared
  token (or each one you name, which gets a new one), it says which
  account is signing in, then runs Claude's own `claude setup-token`
  with that account's config directory: one browser approval each. The
  sign-in URL and its prompts reach your terminal. On macOS and Linux
  the token is kept off it, except when no pseudo-terminal can be
  opened: then, as on Windows, Claude shows the token and you paste it
  at a prompt that doesn't echo. gruntas keeps it in its credentials
  file, and an account whose sign-in fails or is cancelled keeps what
  it had and is named in the summary; when none became shareable the
  command exits 1. Sharing again an account whose token came from
  another machine keeps it running on the new token. A machine that
  copies a shared account runs it on that token, the designated
  assistant's runs included; one whose token Claude refuses says to
  share it again on the machine it came from. Every other Claude Code
  launch clears Claude Code's token variable, so one exported in your
  shell never applies to an account. It needs a terminal, and says so
  without one.

- **`gruntas machines` says which machines are too old to upgrade
  themselves.** A machine that runs a release older than 2026.12.18, the
  first release with auto-upgrade, can't switch it on by itself. It now
  gets one line under it: older than auto-upgrade, and what to run on it,
  `gruntas upgrade` and then `gruntas server restart`. After that,
  auto-upgrade keeps it current. `--json` is unchanged: such a machine
  still reads `autoUpgrade: null`.

- **The gruntas skill tells agents to share diagrams as Mermaid.** A
  `.mmd` or `.mermaid` file, or a ```` ```mermaid ```` block in a markdown
  file, is drawn as a diagram on its card page, so an agent pushes the
  diagram's text rather than a screenshot of it.

- **Any machine of yours that takes work can route your Telegram chat
  while the assistant's machine is away.** It is on by default; turn it
  off on a machine with `gruntas server chats off`. Telegram now edits one
  message per request in place, keeps a pinned count of your sessions,
  and asks the assistant only about what gruntas can't place on its own.

### Changed

- **`gruntas project share` on Free says that Free is for one person.** Free
  no longer shares a project with its workspace, so the first share is now
  refused before anything is signed, with the way to Pro. Projects a Free
  workspace shared before stay shared.

- **T3 Code runs on your gruntas accounts by itself.** Open T3 Code on a
  machine with gruntas, whichever came first, and its own Claude and
  Codex entries run through gruntas on the accounts plain `claude` and
  `codex` use, with your other Claude Code and Codex accounts beside them
  by name. They follow `gruntas connect`, `gruntas providers rename` and
  `gruntas providers remove`. What you change in T3 Code stays yours: an
  entry with a binary path of its own is left alone, and one you delete,
  disable or rename stays that way. `gruntas setup status` says how it
  stands, and `gruntas setup remove` puts T3 Code back as it was. Without
  gruntas, its entries start plain Claude Code and Codex.
- **`gruntas t3` is now an older name for `gruntas setup`.** It no longer
  prints values to copy into T3 Code, and entries you added from them are
  moved over.
- **`gruntas run --passthrough` starts an account that isn't signed in.**
  The harness answers for itself, so T3 Code's own sign-in works through
  gruntas. An API-key account whose key isn't set is still refused, with
  the variable to set.

- **`gruntas telegram`'s consent text says how to withdraw in plain
  words.** Its last sentence names the command without quoting marks.
  The substance is unchanged, so a phone already paired keeps working.
  The new wording is recorded as `telegram-transfer/2026-12-20`; a
  server that doesn't know it yet pairs nothing and says it has to
  update.

### Fixed

- **The assistant keeps running when its account's login expires.** A
  brief, triage or chat run whose account turns out to be signed out now
  runs on your next ready account of the same kind (in `rolloverOrder`'s
  order when you set one), instead of failing until you notice. When no
  account can run it, the error names the account and the command that
  signs it in again (`gruntas connect <account>`), not Claude Code's own
  `claude auth login`, which signs in a different account.

- **`gruntas providers copy --from` no longer holds back a re-shared
  Claude token after an answer too large for one record.** The note that
  leaves copied Claude accounts out of the next request is kept only
  while it helps, so a Codex login too large to ever fit, or a Codex
  account that never reads as signed in here, no longer keeps it for
  good. `gruntas providers share` off a terminal now says what to do
  next: run it at a terminal.

- **`gruntas providers share` ends at once when it is told to while
  Claude's sign-in runs on your own terminal.** Where no pseudo-terminal
  can be opened, a SIGTERM or SIGHUP used to wait until Claude Code
  exited; it is now passed on to it. The warning that a token may have
  been shown no longer misses one printed right after a URL, nor takes a
  line of dashes for one.

- **Sandboxed commands find a mise-managed Rust toolchain.** mise's shim
  directories are taken off the sandbox's search path, since mise cannot
  read its config from the home the sandbox replaces. When only the shims
  led to `cargo`, the cargo home's `bin` takes their place, ahead of a
  distribution's `cargo` in `/usr/bin`, so `cargo` resolves to rustup's;
  `RUSTUP_TOOLCHAIN`, which mise pins the toolchain with, now reaches the
  command. Other tools reached only through mise's shims (node, python, …)
  are not on the sandbox's path.

- **The sleep watcher's `gdbus monitor` no longer outlives the daemon on
  Linux.** It is killed when the daemon ends, however it ends, and no
  longer inherits the daemon's open files, so a lock the daemon held is
  not held on after it by a left-over `gdbus` process.

- **`gruntas status` says refused list records in one line.** A store
  holding list records this machine cannot open printed a line for each
  one, 24 on one machine; it now prints one line with the count and the
  first one's reason.

- **A turn that ends just as gruntas reconnects to the host daemon answers
  its result.** When the connection dropped mid-turn and the turn finished
  while gruntas was still catching up on the next connection, the turn
  failed with `host_gone` even though it had completed. It now ends with
  its result.

## [2026.12.29] - 2026-12-18

### Added

- **One of your machines adds a new one you approved in a browser.** When
  you approve a new machine's add link, one of your online machines checks
  the approval, pairs with the new machine and signs it on; every other
  machine says who joined, where it was approved, and how to remove it. A
  machine with remote control off, or under lock mode, refuses, and
  another takes it.

- **A new computer's browser can approve adding that computer, after one
  passkey prompt.** Pairing a browser now keeps a sealed copy of its keys
  that only your passkey opens, sealed again each time that browser adds
  a machine. On a new computer, open the add link, choose Restore this
  browser and use your synced passkey once. The page shows the request,
  and Add approves it with no second prompt. A browser you removed, or a
  list of machines older than the one the copy was sealed against,
  restores nothing. Under lock mode no copy is kept, and the pairing page
  says so, as it does when a copy can't be kept.

- **A new machine says which of your repositories it can't fetch.** Its
  server tries up to five of the adding machine's trusted repositories
  with `git ls-remote`, never asking for a password, and the join and
  `gruntas machines` say "! studio can't fetch acme/app yet" for one it is
  refused. The join waits at most five seconds more for it, and succeeds
  either way. It is tried again after five minutes, then ever more rarely
  up to once a day, and whenever the server starts. One the new machine
  has a trusted clone of isn't checked, and between machines that reach
  each other over Tailscale a refusal isn't mentioned: there, the history
  already comes from the machine that sent the task.

- **Adding a machine ends with whether it can take work.** After
  `gruntas machines add <host>`, or a join with a code, the second line is
  "✓ Ready for work · Claude Code signed in" only when the new machine's
  own server sees a signed-in account that isn't at its usage limit, and
  your other machines can see that server. Otherwise it is `!`, why, and
  the one command that fixes it, such as `ssh -t ada@studio gruntas
  connect`. Nothing is run on your accounts to check.

- **An agent adds a machine with one command and an address.**
  `gruntas machines add` takes `ssh://user@host:port`, `user@host`, an
  ssh alias or a Tailscale machine name. It installs gruntas over your
  ssh, starts the server there and says whether the machine can take
  work; `--json` answers the same. An agent no one is watching, which
  was refused before, now gets a link for you to approve on a phone or
  browser. An address with anything but a name's characters is refused
  before ssh runs.

- **Approve a new machine from Telegram.** In the Gruntas Mini App's
  Settings, "Scan a new machine's QR" reads the QR a new machine shows
  and opens the same approval as the browser: who is asking, then one
  tap and Face ID. A QR that isn't a new machine's add link is refused,
  and nothing is opened.

- **A browser you paired can approve a new machine from its add link.**
  Open the link the new machine prints and your browser shows its name,
  its system and how long ago it asked. One click on Add, then your
  passkey, and your machines let it join. The code in the link never
  reaches a server, and nothing is approved without the passkey.
  A browser paired before this release whose approval key no machine
  could have pinned says so; pair it again, or publish its key in
  Settings and pin it with `gruntas remote full`, to approve from it.

- **`gruntas machines --json` says whether each machine can take work**:
  `ready`, and `readyReason` when not (`not_running`, `asleep`,
  `accept_off`, `on_battery`, `no_account`, `usage_limit`, or `checking`
  while that can't be told), with `cantFetch` for the repositories above.
  `gruntas_machines` carries them too.

- **Lock mode stops links from adding machines.** At a terminal,
  `gruntas config set join code` turns it on for every one of your
  machines: only a code or your ssh adds one. `gruntas config set join
  link` lifts it. Removing the machine that set it keeps it on, and a
  machine you add while it is on is locked from its first start.

- **A new machine joins your others by a link.** `gruntas setup` on a
  machine that isn't signed in prints one link, opens it in your browser
  (or draws a QR over ssh), and asks nothing: approve it where you use
  gruntas, and one of your machines adds this one. It then says the
  account it joined and the name it joined as, and whether it is ready for
  work. With none of your machines online it names them and its server
  keeps waiting; after 10 minutes with no approval it says how to start
  again. `gruntas setup --code` keeps the code flow.

- **The dashboard can restore a new browser from your passkey, with no
  code.** The key origin has a restore page, keys.gruntas.com/restore,
  that the dashboard opens for "Use your passkey". One prompt, and the
  browser is paired and unlocked again from your synced passkey, as the
  add page's Restore does. If your passkey has nothing to restore (lock
  mode keeps no copy) or its browser was removed, the page says so in
  one line and offers "Pair this browser". The dashboard also hears
  which browser it is running in, so it can say "This is Brave on
  macOS — not paired yet".

- **Type a new machine's code on one of yours.** `gruntas setup
  --show-code` on a new machine shows a code of its own: run
  `gruntas machines add <code>` with it at a terminal on one of your
  machines, and the new machine joins.

- **Your first machine signs in through its add link.** On a machine
  with no account yet, `gruntas setup` prints the same link it prints
  for any new machine. Open it, sign in or create your account, and
  approve the machine's sign-in. The terminal says "✓ Signed in as" your
  account, and the machine is set up as your first.

### Changed

- **Clearer messages when adding a machine fails.** The refusals when a new
  machine is added, and when an agent may not rename your machines, now
  say what happened in plain words and give one command to run.

- **More messages read as plain sentences.** Sign-in, the assistant,
  decisions, budgets, clusters, machines, the people list, projects, MCP
  servers, worktrees and gruntas run now say what happened first, put the
  one command to run on its own line under it, and call a computer a
  machine, without dashes or quotes around commands.

- **Messages from projects, prompts, providers, recovery, sessions,
  worktrees, upgrades and the commands around them read as plain
  sentences.** They no longer use dashes or quote commands in backticks.
  An error that one command fixes shows that command on its own line, and
  the recovery messages talk about your list of machines. A cost with no
  price shows as "-", in the table and in cost_display.

- **Server, launch and permission messages read as plain sentences.** What
  the gruntas server, gruntas run, approvals, the sandbox, trust and stored
  keys say now names the gruntas server rather than a host daemon, and puts
  the command to run at the end of the sentence, without dashes or quotes
  around it. An approval for a command reads as Bash npm test.

- **Sync, placement and sharing messages read as plain sentences.** Where
  a task runs, why a machine was skipped, sessions moving between
  machines, automatic sync settings, projects, clusters and teammates
  now say what happened in short sentences and put any command to run
  at the end, without dashes or quotes around it.

- **Messages from Claude Code, Codex, worktrees and sign-ins read as plain
  sentences.** What gruntas says when a harness is missing, signed out or
  stops, when a worktree is kept or cannot be applied, and when an MCP
  sign-in is refused now names an account, never an instance, and puts
  the command to run at the end of the sentence, without dashes or quotes.

- **Errors from the server, sign-in and sync read as plain sentences.**
  What gruntas says when an upload, a login, a stored key or sync goes
  wrong now names the server and your machines, and ends with the
  command to run, written bare instead of in backticks after a dash.
  `gruntas whoami`, `gruntas workspaces`, `gruntas config` and `--jq`
  errors read the same way.

- **Flag, upload, run and account messages read as plain sentences.** A
  flag given to the wrong command, a push or takedown missing what it
  needs, and the account picker no longer quote commands in backticks or
  break sentences with dashes, and where there is a command to run it
  sits on a line of its own under the error.

- **Messages about connecting accounts read as plain sentences.** What
  `gruntas connect`, `gruntas disconnect`, `gruntas providers rename` and
  a model with no ready account say now names an account, never an
  instance, and puts the command to run at the end of the sentence,
  without dashes or quotes around it.

- **Messages from sync, keys and teammates read as plain sentences.**
  Errors about formats, keys, recovery kits, your machine list and
  teammates' machines say what happened and what to do in short
  sentences, with commands written out plainly instead of quoted, and a
  machine called a machine. A join request's notification reads
  "studio (Linux) wants to join · code K7QF-9M3X".

- **Adding a machine by its code reads like the rest of the CLI.**
  `gruntas machines add` opens on the code, then the one thing to run on
  the new machine; joining ends on what is true and one next step, every
  line within 72 columns. Adding a browser or phone now needs a typed y:
  Enter alone asks again, and no, Esc or Ctrl-C add nothing. Errors say
  what happened, why, and the command that fixes it.

- **A machine you just added takes the newest release right away, instead
  of waiting for the night.** Once your other machines can see it, and
  before it has done any work, it restarts onto a release it staged, at
  any hour. The version it joined on is kept, so a new version that fails
  its first start rolls back to it. While a machine restarts onto a new
  release, your other machines no longer see it as not running.

- **`gruntas setup` reads like the rest of the CLI.** Its first line says
  what it found and how many sessions, every line keeps to 72 columns, and
  it ends on one next step with the command alone under it. The question a
  root user or a container gets, "Start the gruntas server here?", is an
  ordinary yes/no: Enter means no, Esc or Ctrl-C cancels and changes
  nothing, and off a terminal it is a no. An agent piping a code in is told
  `gruntas setup --code-stdin` on its own line.

- **A task sent to another machine runs on an account that machine has and
  can use now.** It used to ask for this machine's default account, and
  was refused when the other machine had a different one. It now takes a
  ready account there for the same model, the one with the most usage left,
  and never one at its limit while another is ready. The line of where it
  runs names the account: `→ studio · claude`. When every account on the
  machine you named is at its limit, nothing is sent and you are told until
  when. `--model <account>/<model>` still means exactly that account.

### Fixed

- **A delegated task names your machine by the name you gave it.**
  `gruntas -p --on` and `gruntas_delegate` used to print the name a
  machine joined with, such as `DESKTOP-RC87616.localdomain`, even after
  you named it. The route line, refusals, failures and results now use
  its handle, and "you asked for" repeats what you typed. A pin by the old
  name still reaches the machine. The JSON keeps the old name in
  `chain_name`.

- **A Mac's server whose LaunchAgent was unloaded comes back.** If no
  server answers and launchd no longer has the agent loaded, the next
  `gruntas` command loads it again. Before, the machine stayed silent
  until `gruntas server install`.

- **A sandboxed gruntas that can't restart the server says so.** When launchd
  or systemd has stopped the server, the next gruntas command starts it again,
  but a sandbox such as Claude Code's on a Mac refuses that, and gruntas said
  nothing. It now prints one line on stderr: "The server is down. Run in a
  terminal: gruntas doctor --fix", or, to an agent, to call the MCP tool
  `gruntas_doctor`, which runs outside the sandbox. A restart launchd or
  systemd refused no longer counts as one, so the next gruntas you run outside
  the sandbox brings the server back at once instead of up to 10 minutes
  later.

- **A task on another machine can edit files when you ask it to.** `gruntas
  -p --on studio --permission-mode acceptEdits` writes in the worktree made
  for the task, where every edit was denied on a machine in the default
  mode. With no flag, your settings' `defaultMode` goes with the task, and
  a task an agent delegates takes its session's mode. A task from another
  of your machines never runs looser than `acceptEdits`: it edits and
  publishes files of its own worktree; commands still need an allow rule
  there. To hold a machine back, set it to `plan` or give it an `Edit` ask
  rule. A teammate's task always runs in the shared machine's own mode. The
  machine that runs the task needs this release.

- **After an upgrade, the running server moves onto the new release by
  itself.** Once `gruntas upgrade` (or another machine's auto-upgrade
  swap) has replaced its binary, a server that never exits idle restarts
  onto the new release after half a minute with nothing running in it.
  This happens at any hour and whatever auto-upgrade is set to. A running
  turn is never cut short. `gruntas upgrade` ends with "✓ Server running
  2026.12.NN", or "! Server restarts when its 2 turns finish".

- **A brief asked with `/gruntas brief me` lists each open decision once.**
  Another machine the assistant reaches also keeps a copy of a shared list,
  so a decision could come back from two machines and be numbered twice in
  the brief. It is now kept once, under the machine whose session holds
  its list, where `gruntas decide --brief` answers it.

- **A delegated task's answer no longer ends with a note about a status
  report.** Claude Code sessions that gruntas starts itself, delegated
  tasks among them, have no `gruntas_report` tool. The plugin's Stop hook
  used to ask them to call it anyway, and their final answer, which is
  the task's result, ended by saying they couldn't. The hook now skips
  that reminder in those sessions. Your own sessions are reminded as
  before.

- **`gruntas doctor` warns when the server stops at logout.** On Linux with
  linger off, doctor passed the server; it now shows `!` with the one
  command that fixes it. It is a check of its own, `linger`, in the JSON.

- **A gruntas on another home never commands this account's launchd,
  systemd, linger or crontab.** The service is one per account, so a
  gruntas whose `HOME` isn't the account's own (a test's scratch home)
  could boot out the person's own server. It is now refused, with the
  reason. Running the test suite on a Mac was what unloaded its server
  overnight.

- **`gruntas -p --daemon` over ssh on a Mac runs when the server has a ready
  account.** macOS closes the Keychain to an ssh shell, so it refused with
  "no account is ready" while the server could run the turn. With a bare
  `--model opus` and several accounts, it uses the session's or your
  default one, else name it: `--model <account>/opus`.

- **Over ssh, gruntas no longer says a signed-in account isn't.** macOS
  closes the Keychain to an ssh session, so `gruntas server status`,
  `gruntas doctor` and `gruntas providers list --check` called a Claude
  account "not signed in" while your other machines saw it ready. While the
  server runs on a machine set up to sync, all three now say what it sees,
  and add one line when this shell reads an account otherwise, such as
  "This shell can't read the Keychain · the server can". Their JSON gains
  `accountsSeenBy`: `server`, or `shell` when the answer is this shell's
  own.

- **A call to a registry over plain `http://` no longer fails as "cannot
  reach" when the machine's server is interrupted mid-read.** A run the
  server started ending at the moment it read the registry's answer broke
  the read, and an assistant request said its notebook could not be
  written. Such a read is now made again. HTTPS registries were not
  affected.

- The server's log no longer says nothing ran in a session that finished and
  then sat idle.

## [2026.12.28] - 2026-12-16

**Every machine you add is visible, and the CLI speaks one language.** The
server starts on every install and says ✓ only once it answers; a machine
your others can't see says why and how to fix it, and `gruntas doctor --fix`
repairs it. Every screen is short and says the one thing to do next: bare
`gruntas`, `status`, `machines`, `doctor`, `server status` and `help` are
rebuilt, and every error says what happened, why, and the command that fixes
it. For agents, a question gruntas would ask comes back as data naming the
flag that answers it, errors carry `fix_command`, and `<command> --agents`
says how to drive any command. **Error JSON's `fix` values changed:** read
`fix_command`.

### Added

- **`gruntas <command> --agents` says how an agent drives a command, and
  runs nothing.** It prints the command's brief as JSON: usage, arguments,
  flags, the questions it may ask and the flag that answers each, notes on
  using it well, its errors and its exit codes. The brief is read from the
  same catalog as the help, and `gruntas help <command> --json` carries
  the same fields.

- **`gruntas doctor --fix` repairs this machine's server, and agents can
  call it.** It restarts a server that stopped, runs an older gruntas or
  has gone silent to your other machines (which re-arms its announcing),
  registers the service with launchd or systemd again from the gruntas
  you ran, and rewrites a service an earlier release installed so it
  restarts after any exit you didn't ask for. It then checks again and
  says what it fixed. It never starts a server you stopped or declined,
  never restarts one running turns, and never joins, approves, signs or
  renames anything. Agents get the same as the MCP tool `gruntas_doctor`
  (`fix: true`), which works from inside Claude Code's sandbox; each call
  is logged in the server's log with its session. A sandboxed `gruntas
  doctor` that can't repair says "Run in a terminal: gruntas doctor --fix".
- **The server starts on every install, and says ✓ only once it answers.**
  An agent's install, `ssh box 'curl … | bash'` and `gruntas machines add
  <host>` now start the server on the new machine, as a terminal's setup
  did. "✓ Running in the background" prints only once the server answers;
  setup tries again for up to 30 seconds if the service manager refuses the
  first start, and the next `gruntas setup` starts one that is off. Running
  as root, in a container, or with no service manager, setup asks "Start
  the gruntas server here? [y/N]" at a terminal, and off one starts nothing
  and prints how. CI and the GitHub Action start nothing. No unattended
  install runs `sudo`.
- **A server that crashed comes back on its own.** Any gruntas command
  starts it again, at most 3 times in 10 minutes. So does one the service
  manager stopped (`systemctl --user stop`, `launchctl bootout`). One you
  stopped with `gruntas server stop`, or declined, stays off until you start
  it.
- `gruntas server start` loads a service the service manager had dropped,
  rather than failing to start it.
- **`gruntas server status` says when your other machines can't see this
  one.** A server that runs but hasn't announced itself within 30 seconds of
  starting, or whose announcement was refused, now shows the
  `not_announced` blocker: "Not visible to your other machines yet", why
  (the registry's refusal when there was one, under `lastError` in
  `--json`), and the fix, `gruntas doctor --fix`. Bare `gruntas` and
  `gruntas status` say the same line. Before, such a machine read only
  "limited", with no reason.
- **`gruntas server status --json` says when the server starts by itself**
  (`startsAt`: `boot`, `login` or null), whether the service manager has it
  `loaded`, and whether you turned it `off`. A Mac's launchd agent starts at
  login, and now says so.
- The server keeps its own record in `server.json` in gruntas's home: whether
  it answers, its version, whether it is announced and when it last was, its
  last refusal, and whether you stopped or declined it.
- **`gruntas machines` and the board list every machine you've added**, not
  only the ones that announced themselves or hosted a session. A machine
  whose server isn't seen reads `not running · on <name>, run: gruntas`,
  and `--json` marks it `"silent": true`. Browsers and phones are never
  listed as machines.

### Changed

- **For agents: the terminal decides, and a question is data.** Piped,
  most commands answer in JSON, and with stdin or stderr not a terminal no
  prompt shows; an agent changes no format. A question it needs answered
  fails `needs_answer`, with the question and the flag that answers it:
  `gruntas machines add` with no address, from an attended agent, now asks
  for one. Every error carries
  `message` and `fix_command`. **`fix` values changed**: for a rewritten
  error `fix` holds its command when there is one, and some other error
  and doctor texts lost their em dashes and backticks. `gruntas help
  agents`, the plugin's skill and the README describe the contract.

- **`gruntas machines` is a table.** One row per machine: name, sessions,
  load, free memory and accounts, a ✓ or ! before each and `*` for this
  one, with a line under the table for anything to look at (offline,
  asleep, no free memory, an older gruntas, not running). Browsers and
  phones are counted as clients, never listed here. `gruntas machines
  show <name>` (new) has one machine's details.
- **`gruntas doctor` fits a screen.** This machine and its version, each
  failure and warning on one line, how many other checks passed, and the
  one command that fixes the first failure. `--detail` (new) has every
  check, and `--fix` says what it repaired and what still needs you.
- **`gruntas server status` says it plainly, and `gruntas server
  restart` is new.** A headline, then the machine, how long it has been
  up, its version and when it starts. A server a version behind says so
  and suggests `gruntas server restart`, which waits for running turns to
  end (naming them), then stops the server and starts it on this gruntas.

- **`gruntas status` fits a screen, and `--watch` is a plain refresh.**
  Line 1 counts sessions and machines; Needs you, Ready and Failed show
  at most three rows each with `+ N more`, then one dim `Running N ·
  Quiet N` line. `gruntas status --detail` (new) shows every row with its
  machine. `--watch` is the same screen drawn again every 2 seconds with
  `Updated Ns ago · Ctrl-C to stop` under it: it reads no keys, so the
  full-screen view, its row details and its key bindings are gone.
- **Bare `gruntas` says where things stand, then the commands.** Once set
  up it shows this machine, what needs you (the top two, and `+ N more:
  gruntas status`) or "Nothing needs you", then the four command groups
  and where help is. Before setup it says one thing: `gruntas setup`.

- **`gruntas help` lists twelve commands in four groups.** Work (run,
  status, sessions, projects), Machines (machines, server, setup),
  Accounts (login, connect) and Share and fix (push, doctor, upgrade),
  with no logo. `gruntas help --all` lists every command, and marks the
  older names that still run ("older name for gruntas machines"). A
  command's own help fits 24 lines: its usage, commands or flags, up to
  three examples, and how an agent drives it; the long explanation is in
  `gruntas help <command> --all`, and Tailscale's in `gruntas help
  tailscale`.
- **Every question is asked one of three ways, and none by a single key.**
  gruntas asks for text, a yes or no, or one pick from a list, and every
  answer ends with Enter: no more single-key answers such as the recovery
  kit's `[s] later`, which is now "Saved the 12 words? [y/N]". A yes or no
  that changes something you can't undo has no default, so Enter alone
  asks again. Esc or Ctrl-C cancels and changes nothing (exit 1, or 130
  for Ctrl-C), and keys typed before a yes or no is shown no longer answer
  it.
- **With no terminal, a question never waits.** It is answered by its
  flag, then by that flag's environment variable, then by its default
  where that is safe; otherwise the command fails with `needs_answer`,
  naming the flag and carrying the question (its kind, message, default
  and choices) in the JSON. Questions that change who can read your
  sessions still need you at a terminal, as before.

- **Errors say what happened, why, and the one command that fixes it.**
  A common error now reads in four short parts: what happened, why, an
  arrow, and the command alone on its own line, ready to copy. No error
  prints `Code:` or an internal id any more. An unknown command answers
  "No command called pairing" with one suggestion, and older words are
  understood: `gruntas pairing` and `gruntas device` point to `gruntas
  machines add`, and `gruntas krowk push` to `gruntas push`. Errors not
  yet rewritten print their text on one line until the rest are.
- **Error JSON gains `message`, `fix_command` and `question`.** Beside the
  keys it already had, every error in the JSON envelope now carries the
  line a person reads (`message`), a command a script can run as it is,
  or `null` (`fix_command`), and the question it needs answered, or
  `null` (`question`). `fix_command` is `null` when no command runs as
  it is: one with a placeholder, one for another machine, or an error not
  yet rewritten. `fix` stays, and for a rewritten error now holds its
  command rather than a sentence.

- **A new machine joins under a clean name.** `.local` and `.localdomain`
  come off and it is lowercased; a generic host name (`DESKTOP-…`,
  `MacBook-Pro…`, `iMac…`, `localhost`, `ubuntu` and the like) becomes
  `<you>-<form>`, such as `ada-mbp`, `ada-mini` or `ada-linux`, with
  `gruntas` standing in for a generic user such as `root`. `--name` and
  `GRUNTAS_DEVICE_NAME` still win.
- **A name another machine of yours already has gets `-2`, `-3`… when a
  machine joins**, over ssh, with a code, or from the recovery kit, rather
  than the join being refused. The recovery kit picks the suffix after you
  review the list, so a machine you remove there gives its name to the new
  one. A machine still on an older gruntas that joins with a code, or
  through a server's offer, under a name already taken now fails with
  "pairing failed" instead of being told to rename. Upgrade it, or give
  it `--name`.
- **A second browser of the same kind pairs, with a number.** With "Chrome
  on macOS" already on your list, the next one is added as "Chrome on macOS
  (2)", where it was refused and told to rename itself, which a browser
  can't do. `gruntas devices add` asks about it by that name. Brave is now
  named "Brave", not "Chrome"; Arc and other Chromium browsers that don't
  say what they are still read as Chrome. A dashboard tab open since before
  this release can't take a numbered name: close it before you pair.
- **A machine you haven't named shows its clean join name** rather than a
  generic Tailscale name such as `desktop-rc87616`.
- **A rename can take a name another of your machines used to have**, which
  that machine then stops answering to, rather than waiting out the 7-day
  hold. Any other refusal says which machine has the name and as what: its
  name, an alias, the name it joined with or its Tailscale name.
- **Bare `gruntas`, `gruntas status` and `gruntas server status` start with
  "Not visible to your other machines yet"** when your other machines can't
  see this one, then why, then the one fix, `gruntas doctor --fix`.
  `gruntas status --json` carries the reason as `notVisible`.
- **`gruntas doctor` fails when your other machines can't see this
  machine**, so it exits non-zero instead of passing an installed server
  that nobody can reach.
- **An upgrade must reach your other machines to stay.** Auto-upgrade's
  trial of a new version now also needs the new server to announce itself
  within its first 5 minutes, on a machine that announced before. One that
  runs but stays silent is rolled back, and the last version starts again
  and announces. A silence the new version didn't cause, such as automatic
  sync turned off or the network down, doesn't fail it.
- **The server's service restarts it after any exit you didn't ask for**,
  a clean one included (systemd's `Restart=always`, launchd's `KeepAlive`).
  `gruntas server stop` now also tells the service manager, so your stop
  stays stopped. A service installed by an earlier release keeps its old
  setting until `gruntas server install` or `gruntas doctor --fix` runs.
- An older server left running after an upgrade is now fixed with a
  restart, `gruntas doctor --fix`, rather than `gruntas server stop`.

### Fixed

- **On a Mac, an agent in a sandbox can add a machine.** gruntas found the
  agent's session by running `ps`, which macOS's sandbox refuses to run, so
  an agent you were working with read as unattended and `gruntas machines
  add` asked for a person. It now asks the kernel directly.
- **A machine set up after its server started now announces itself without
  a restart.** Setup starts the server before you sign in, and until now its
  announcer gave up for good when it found no keys, so a new machine stayed
  invisible to your others until the server restarted. The server now looks
  again every 10 seconds, and announces within 30 seconds of having keys.
- **A paired browser asks to keep its keys.** The key origin asks the
  browser to keep its storage when it pairs and at every unlock, so the
  browser doesn't clear the keys and make you pair again. When the browser
  refuses, Settings → Devices can say "This browser may clear gruntas's
  keys. Keep site data for keys.gruntas.com to stay paired."
- **The pairing page says "No code is waiting" instead of "has ended".**
  When no pairing is open, or the latest one has ended, the page says "No
  code is waiting. On one of your machines, run: gruntas devices add". It
  checks every 3 seconds, for up to 10 minutes, and asks for the new code as
  soon as a pairing opens, with no reload.

## [2026.12.27] - 2026-12-15

**Every machine helps with every repository, and sleeping machines count.**
A machine with no clone of a repository now takes its delegated tasks: it
clones it the first time, and the trust you gave the repository travels
with the task, pinned to its hooks and MCP files. A repository with no
origin goes machine to machine instead. A sleeping machine can be woken
over your network, and waiting work wakes one that would take it.
`gruntas_run` runs a single command, such as a test suite, on whichever
machine has room.

### Added

- **A machine with no clone of a repository takes its delegated tasks.** A
  machine that accepts work now clones a repository it doesn't have, the first
  time a task of it is placed there, into gruntas's own store (never your
  folders), with your git credentials as your own `git clone` would; later
  tasks reuse the clone and fetch. A new machine is useful at once, without
  visiting it to clone each repository. The trust you gave the repository on
  the machine that delegates travels with the task, pinned to its hooks, MCP
  servers and agent files: the clone runs the task only when those files are
  exactly the ones you trusted, and its own trust list is left as it was. Any
  difference stops the task there and asks you once, from any of your devices,
  naming the files; the task goes to another machine meanwhile. A repository
  you haven't trusted is refused as before, and a clone that fails says git's
  reason. Machines with a warm clone are still picked first. `gruntas machines`
  lists the clones each machine made (`cloned for tasks:`), `gruntas worktrees`
  lists them here, and `gruntas worktrees prune` deletes one unused for 30
  days. `gruntas_run` commands still run only in a clone you trusted.
- **A repository with no origin, or with more unpushed history than a task
  carries, goes machine to machine.** When the target can't get the commits a
  task starts from (there is no origin, it can't reach it, or there are more
  unpushed commits than the 64 MB a task carries), the delegating machine sends
  them over a direct path between the two (your tailnet, or the LAN with
  `GRUNTAS_DIRECT_LAN=1`), never through the relay. The transfer is sealed end
  to end, so nothing between the machines can read or change it. Only what the
  target lacks is sent, so a second task sends only the new commits, and a
  broken transfer is tried once more from the start. With no direct path and a
  history too big for a task, delegating says why and what to do: `this
  repository has no origin the target can reach, and 1.2 GB of history can't go
  through the relay; push it, or connect the machines directly`.
- **Waiting work wakes a sleeping machine that would take it.** When a task
  handed to `gruntas_delegate` (or the subagent tool, or `--on any`) has no
  awake machine with room, but a machine of yours that last announced itself
  asleep has a clone of the repository, the account, what the task needs and
  room by what it announced, gruntas wakes it over your network and holds the
  task for it for up to 3 minutes. `gruntas_collect` says `waking build-box
  (asleep since 03:12)`. Tasks held for one machine count against its
  announced capacity, so no more are held than fit — three small tasks and a
  machine with room for two hold two, on one wake — and the rest keep waiting.
  If the machine announces in time the task runs there; if not it goes back to
  waiting as it did, and that machine is not woken again for 30 minutes. A
  task pinned to a machine by name, or to a cluster, wakes nothing, and a
  machine nothing on its network can wake is not held for. A task that needs
  what only a sleeping machine has (`needs: ["cuda"]`) now waits for it to
  wake instead of being refused, as long as that machine announced a way to
  be woken.
- **A machine that sleeps can be woken over your network.** `gruntas
  machines wake build-box`, and the `gruntas_wake` tool, send the
  Wake-on-LAN packet from a machine of yours that is awake on the sleeper's
  subnet (this one first, since a packet crosses no router), then wait up to
  3 minutes for the machine to announce itself and say it is awake, or why it
  did not wake. With no awake machine on its network it says so, naming the
  subnet. `gruntas machines` shows a sleeping machine as `asleep (can wake)`
  or `asleep (no machine on its network can wake it)`. For this each machine
  now announces the hardware addresses of the interfaces that can wake it and
  its subnets: on Linux the wired interfaces `ethtool` shows Wake-on `g` for
  (or can't read without root) and Wi-Fi ones, elsewhere the primary
  interface, none of them checked. They travel only in the sealed
  announcement: the registry never holds one, they are never printed, and a
  teammate's copy of a machine's announcement leaves them out. A machine
  needs Wake-on-LAN turned on in its firmware to wake, and gruntas has to
  have run on it awake once, on this update, to know its address.
- **A long test or build runs on whichever machine has room, while your
  agent keeps working.** `gruntas_run` takes a shell line — `cargo test
  --workspace`, `npm run build` — and runs it on one of your machines that
  takes work and trusts the repository, against your working tree's exact
  state (uncommitted changes and unpushed commits included), in a fresh
  worktree there. There is no agent and no model: just the command, holding
  one of that machine's build slots once its memory has room. It is placed
  as a delegated task is, waiting for a machine with room. The answer is the
  exit code, the last 100 lines of output and one line of where it ran, how
  long it took and its peak memory: inline when the command ends within
  `wait_seconds`, otherwise a `task_id` that `gruntas_collect` waits for.
  Files the command writes stay there, except those matching `artifacts`
  globs, which are copied into your working tree. It is a tool your agent
  chooses to call: gruntas never intercepts or rewrites the agent's own shell
  commands. Every machine that should run commands needs this release: an
  older one turns them down, naming the update.

## [2026.12.26] - 2026-12-15

**`gruntas status` is the board: every agent, sorted by what needs you,
before you sign in.** Install gruntas, run `gruntas status`, and see the
agents on this machine in five groups: Needs you, Failed, Ready, Running
and Quiet. Signed in, your other machines join them.

### Changed

- **`gruntas status` prints the board instead of the tree.** Each agent is
  one row, titled with your first prompt in it, with why it is in its
  group (the question it asks, the permission it wants, "turn ended", the
  failure), how long ago it was last active, and its machine. Needs you,
  Failed and Ready show every row; Running shows three a project and
  "+N more"; Quiet only its count. Subagents fold into the session that
  started them, and one waiting on you puts that session in Needs you. Its
  name, arguments, flags and project default stay; `--json` keeps the tree
  and adds a `board` object.
- **`gruntas status --watch` is the board, live.** It reads the board again
  every two seconds; ↑↓ move between rows, Enter opens a row's details
  (its summary, branch, worktree, machine, session, children, and how to
  attach), Esc closes them, and `q` quits. It needs a terminal of at least
  80×20.
- **`gruntas status` works before you sign in.** It reads this machine's
  agents from its own gruntas daemon, with no account, no sync keys and no
  request to the registry, and says how to see your other machines. If the
  daemon is not running, it says so and how to start it.
- **Sessions already running when you install gruntas show on the board.**
  Claude Code and Codex sessions started before gruntas are found from
  their processes and transcripts, titled with their first prompt, and
  shown read-only, labelled "started before gruntas · restart it to
  steer". They stay on this machine's board alone: nothing of them is
  published.
- **Setup installs the gruntas plugin without asking**, in every Claude
  Code and Codex config home it finds, one line each, as before.
  `--no-plugins` still installs none, and now says so.
- **Setup's end screen shows the board** in place of "Running now": each
  group's count, and what needs you, failed or is ready, within its 15
  lines. Before sign-in it shows this machine's agents instead of nothing.
- **Agent slots count the sessions actually working.** A machine announces
  its live sessions that are running or waiting on you, of every harness,
  as slots in use, beside the tasks gruntas started, each once. Sessions
  that are ready or quiet hold none, so a machine with many parked
  sessions still takes delegated work, and one busy with interactive work
  is no longer offered as empty.

### Fixed

- **An agent waiting at its prompt no longer reads as working forever.**
  The daemon now publishes whether each session's turn has ended, so an
  idle session reads Ready, and Quiet after a day.
- **A session whose process gruntas can't watch goes Quiet** after two
  hours with no hooks or transcript writes, instead of reading Running.

## [2026.12.25] - 2026-12-14

**Gruntas in Telegram asks before anything goes through Telegram.**
`gruntas telegram` now says what Telegram receives and the risks of its
being outside the EU, and pairs your phone only on a yes, which gruntas
records. A phone paired before this release gets no rings or chat until you
run `gruntas telegram` again.

### Changed

- **`gruntas telegram` asks before anything goes through Telegram, and
  nothing does without your yes.** It first says what going through
  Telegram means: Telegram Messenger Inc., outside the EEA and with no EU
  adequacy decision or Standard Contractual Clauses covering it, receives
  your rings and the chat and keeps them under its own privacy policy. It
  pairs the phone only on a yes, which the registry records (when, from
  which machine, and the wording you saw); a no pairs nothing and sends
  nothing. If the yes can't be recorded, nothing is paired. Unpairing your
  last phone paired from Telegram (`gruntas machines remove <its name>`)
  withdraws it.
- **A phone paired from Telegram before this release receives nothing
  through Telegram until you say yes in `gruntas telegram`.** No rings and
  no chat messages reach it, because you haven't said yes to going through
  Telegram yet: run `gruntas telegram` on one of your machines and say
  yes; it then pairs the phone again, as before. The yes counts from when
  it is recorded, before the phone pairs, even if you stop there. The
  registry refuses to pair a Telegram account until you have said it.

## [2026.12.24] - 2026-12-14

**A Mac says it sleeps before it does, and delegated work yields to you.**
A Mac about to sleep now tells your other machines first, as Linux already
did. A task another machine handed yours runs its agent at the lowest
priority while you're at the keyboard.

### Added

- **A Mac says it is going to sleep before it does.** Like a Linux
  machine, a Mac about to sleep now announces it first, so a machine
  waiting on a task there learns at once and runs it again elsewhere,
  instead of after a minute of silence and two more of grace. gruntas
  hears it from macOS's own power notifications, as you, with nothing to
  install.

### Changed

- **A task from another machine yields to you at the keyboard.** While
  you're using a machine, a delegated task that starts its agent there
  runs that agent at the lowest CPU and IO priority, like gruntas's own
  heavy commands already did. A task started while nobody is at the
  machine keeps its priority (raised niceness can't be lowered again
  without root).

## [2026.12.23] - 2026-12-13

**Tokens you'd lose at a reset turn into finished work.** Every machine now
knows every account's usage windows. Delegated work can wait in a sealed
backlog that outlives the agent that queued it (`priority: "idle"`, or
`detach: true` to run now), listed by `gruntas backlog` on any machine. An
idle machine starts that work on an account whose tokens would otherwise go
unused before its window resets.

### Added

- **Spare tokens turn into finished work.** Once a minute, a machine that
  takes work starts the oldest `idle` backlog task when one of its accounts
  would otherwise waste tokens: at least 20% of its tightest usage window
  left with the reset under 90 minutes away, or no turn for 30 minutes with
  at least half left. Only while the machine has room and nobody is at its
  keyboard, only on an account that hasn't reported `warning` or `limited`,
  and only for a task whose repository it has a clone of and whose needs it
  meets; a task waiting over a day goes first. Two machines never start the
  same task. The result rings like any finished work, and
  `gruntas backlog show` says which account ran it, on spare tokens.
- **A backlog of delegated work that outlives the agent that queued it.**
  `gruntas_delegate` takes `priority: "idle"` to queue a task for when an
  account has tokens that would otherwise go unused, and `detach: true` to
  run one now in a process of its own that keeps going after the agent and
  its gruntas-mcp exit. Queued tasks wait in your central store, sealed like
  everything else, so `gruntas backlog` (and the `gruntas_backlog` tool)
  lists them on any of your machines. A finished task's changes are kept as
  a branch `gruntas/backlog/<id>` on the machine that ran it, never applied
  to the queuing agent's working tree. `gruntas backlog cancel` (or
  `gruntas_collect` with `cancel`) removes a waiting task and stops a
  running one. A task with more than 128 KiB of unpushed work is refused:
  push it first.
- **Every machine knows every account's usage.** Each machine now tells
  your other machines every usage window its accounts last reported (the
  five-hour and the seven-day, not only the last one), with how much is
  used and when it resets; a reading older than its window is left out.
  `gruntas machines --json` shows them as `windows` on each instance. The
  account itself travels only as an opaque key, and teammates see none of
  it.

## [2026.12.22] - 2026-12-13

**Delegated work goes where there is room, and survives a machine that
sleeps.** A delegated task waits for a machine with room instead of piling
onto a busy one. It asks for the tools it needs (`needs: ["xcode"]`), not a
machine by name. If its machine sleeps or drops out, it runs again once
elsewhere. Machines stay awake while they run another's task, leave room for
the person at the keyboard, cap a runaway build's memory on Linux, and book
memory by what each kind of build and task has really needed.

### Added

- **gruntas learns how much memory each kind of build and task needs, and
  books it.** Every heavy command gruntas runs, and every task another
  machine hands this one, records its peak memory, cores, duration and exit
  status per kind (the repository and `cargo test`, `npm run build`…). The
  history is local and kept in gruntas's home. A kind's learned size is its
  recent peak plus a quarter, rounded up to 512 MB and at least 1 GB, from
  passing runs and memory-cap stops only. A heavy command now starts only
  when that much memory (2 GB for a kind with no history) is available
  beside the usual headroom. Each machine announces the memory a task can
  still book, and placement books a task at its repository's learned size,
  not a flat 2 GB, preferring the machine it fits. `gruntas machines
  --json` shows this machine's learned sizes (`learnedSizes`) and every
  machine's `bookableMemory`.

- **A machine leaves room for the person at its keyboard.** While someone
  has used a machine in the last 5 minutes (its OS's idle time, or a
  session they attend that moved lately), the heavy commands gruntas runs
  there start at the lowest CPU and IO priority. Its announcement also
  holds back 2 cores and 4 GB (1 core on a machine with 4 or fewer), and
  says `attended`, so delegated work goes to a machine nobody is using
  first. `gruntas machines` shows `attended`. There is nothing to set up.
- **A runaway build can no longer take the agent with it, on Linux.** Where
  your systemd user manager has the memory controller (the default on
  Arch, Fedora and Ubuntu with cgroup v2), a heavy command gruntas runs
  goes in a transient user scope capped at 75% of memory (or
  `builds.maxMemory`, e.g. `24G`), with no swap. It is stopped as a whole
  at the cap, saying `was stopped at its 24G memory cap`, instead of the
  kernel's OOM killer picking the agent session. No root is needed.
  Elsewhere commands run as before, and `gruntas doctor` says why.

- **Each machine says what it can run, and a delegated task asks for what
  it needs.** A machine announces short tags for its OS and processor and
  the tools it has (`macos`, `linux`, `windows`, `arm64`, `amd64`,
  `xcode`, `cuda`, `gpu`, `docker`, `browser`, `android`). It finds them at
  start and hourly, each probe in under 2 seconds. `gruntas machines`
  shows them as `can run`, and `--json` and `gruntas_machines` as
  `features`. `gruntas_delegate` takes `needs` — `["xcode"]` to run the iOS
  tests, `["cuda"]` to train on the GPU — and only a machine with all of
  them takes the task, combined with `host` where one is given. A need none
  of your machines has is refused at once, naming any machine with it that
  is offline; an unknown tag is refused with the list of tags. A need whose
  machines are busy waits for them.

- **A machine running a task from another of yours stays awake, and says
  so before it sleeps.** While a delegated task runs, gruntas holds the
  OS's idle-sleep inhibitor (an `idle` one on Linux, so you can still
  suspend on purpose; `caffeinate -i` on macOS), and lets it go when the
  task ends. On Linux, a machine about to sleep announces it first, so the
  machine waiting on its task learns at once instead of after a minute of
  silence. `gruntas machines` shows such a machine as `asleep`, and a task
  is never placed on it.
- **A delegated task whose machine is lost runs again once, elsewhere.**
  A machine that goes to sleep, drops off the network or restarts its
  daemon before the task's result no longer fails the task as if the work
  were wrong. It has two minutes to come back and keep the task. After
  that, the same task runs again from the same starting point on another
  machine (once), and the result says so: `reran on build-box after
  mac-mini was lost (asleep)`. A task whose own work failed is never
  rerun. A machine that loses two tasks in a row is skipped for 10
  minutes. A task pinned to a machine by name or to a cluster fails as
  before.

### Changed

- **A delegated task waits for a machine with room instead of piling onto
  a busy one.** When every machine is busy, this one included, a task from
  `gruntas_delegate`, the subagent tool or `--on any` now waits and is
  placed on the first machine whose announcement shows room, usually
  within seconds. `gruntas_collect` says it is waiting and why — `mac-mini
  is busy (load 9.8 on 10 cores), build-box has no free agent slot` — with
  status `waiting`. A machine that refuses sends the task back to waiting,
  not onto this machine. A small task is never held up behind one no
  machine can take yet. After 10 minutes of waiting the task runs here
  anyway, and says so. A task pinned to a machine by name, or to a
  cluster, is placed as before.

## [2026.12.20] - 2026-12-13

**Call a machine whatever you like, everywhere.** `gruntas machines rename`
gives a machine a name of your own, and it shows by that name with a short
handle beside it — `Elvinas' Arch (elvinas-arch)` — in `gruntas machines`,
`gruntas status`, rings and every agent's tools; a delegated task, `gruntas
ping` and the rest find it by its handle, an alias, its original name or its
Tailscale name. The names are sealed to your devices, so the registry can
neither read nor change where a task lands, and an agent's rename waits for
you unless you attend the session or started it.

### Added

- **Your machines show by the name you chose, and answer to it
  everywhere.** `gruntas machines`, `gruntas status`, `gruntas ping`, the
  god agent's views, `gruntas_machines`, `gruntas_status`, `gruntas_lists`
  and rings show each machine by its display name with its handle beside
  it — `Elvinas' Arch (elvinas-arch)` — and `gruntas machines --json` adds
  its aliases, its chain name and its Tailscale default. A machine with no
  chosen name shows its Tailscale name, following a rename there, else the
  name it joined with. Every place that takes a machine — a delegated
  task's `host` and `--on`, `gruntas_ping`, `gruntas ping` and `gruntas
  machines remove` — finds it by its handle, an alias, its chain name or its
  Tailscale name, and a name two machines answer to is refused naming both
  rather than guessed. A machine on an older gruntas is still reached by its
  handle: the machine sending the task resolves it.

- **The key origin reads and writes the names you give your machines, for
  the registry app.** Its worker opens the machine names record the
  registry serves, held to the last good one it kept (a rolled-back, forked
  or unchained record is refused and the last good one shown), and seals
  and signs a rename, clear, undo or alias change as made in a browser.
  The rules are the CLI's own, compiled to WebAssembly, so a browser
  refuses exactly what `gruntas machines` refuses, in the same words; a
  write that crosses another is made again once on the newer record, as
  the CLI does. Settings → Devices builds on it; the registry still never
  sees the names.

- **Call a machine whatever you like.** `gruntas machines rename <machine>
  <name>` gives one of your machines a name of your own, and says the short
  handle it became (`Elvinas' Arch` answers to `elvinas-arch`); `--clear`
  goes back to its Tailscale or original name, and `--undo` restores the
  names before the last change, once. `gruntas machines alias add|remove`
  gives it other names to answer to. Agents get the same as the
  `gruntas_rename` and `gruntas_alias` tools. The old handle keeps answering
  for 7 days, and every change rings your phone saying who made it and the
  names before and after, so a renamed machine never surprises you.
- **An agent's rename is held to a new `rename` setting**, so a
  prompt-injected agent can't quietly reroute the next delegated task. By
  default (`attended`) a session you attend or started renames at once; any
  other becomes a decision you answer, and nothing changes until you do.
  `gruntas config set rename children|attended|any` changes it on a
  terminal, like `steer` and `decide`; your own renames are never asked.
- **A rename made in the registry app rings too.** A browser has no machine
  to ring from, so the machine you renamed rings once when it next reads
  your names — `Studio is now elvinas-arch (renamed by a browser)` — and no
  other machine does, so a change made there reaches your phone like one
  made at a terminal.

## [2026.12.19] - 2026-12-13

**Your machines share the work better, and setup just works.** Builds in
gruntas's agent take their share of the cores with every common build tool,
not only cargo, and start only when there is memory for them. Delegated tasks
spread across machines instead of piling onto one, waiting on one costs fewer
turns, and each one ends with where it ran and what it used. `gruntas doctor`
shows where the plugin stands in every Claude Code and Codex home, first run
and `gruntas upgrade` put it there, and a new session is told how many of your
machines can take work.

### Added

- **A new Claude Code or Codex session is told how much of your fleet can
  take work.** Its start context says how many of your other machines can
  take work now, by name, and to hand long builds, tests or side tasks to
  `gruntas_delegate`; in a repository no other machine has a clone of, it
  says delegated tasks run here instead. It comes from what the daemon last
  read of your machines' announcements, so the session start never waits
  on the network, and it says nothing when you have no other machines or
  the daemon does not answer.

- **First run and `gruntas upgrade` put the gruntas plugin in every
  Claude Code and Codex config home, after one question.** Until the
  plugin is in an account's home, that account's sessions don't count
  toward your fleet, and installing it meant two commands per harness and
  per account. Now bare `gruntas` on its first run (and `gruntas setup` at
  a terminal) and `gruntas upgrade` list each home — the default
  `~/.claude` and `~/.codex`, and every connected account's — ask
  "Install or update the gruntas plugin in N agent homes?" (Enter is yes),
  and run each agent's own plugin commands against that home, taking the
  plugin from the release itself rather than GitHub, as setup does since
  2026.12.18. Each home then reads `plugin installed`, `plugin updated`,
  `plugin already current`, or `failed` with the reason and the command to
  run by hand; a
  failure never stops the other homes, and Codex's `/hooks` trust is said
  once. With nobody to ask (a pipe, `--json`, CI), nothing is installed
  and each home's line says what would be run. `gruntas setup` off a
  terminal, which the installer runs, still adds the plugin to the default
  homes without asking.

- **`gruntas doctor` shows where the gruntas plugin stands in every
  Claude Code and Codex config home, and the command that fixes each.**
  A session counts toward your fleet only when its agent has the plugin,
  so doctor now lists each account's home (the default `~/.claude` and
  `~/.codex`, and every connected account's) with the plugin, its MCP
  server and its hooks as `current`, `outdated`, `missing`, `untrusted`
  (Codex hasn't trusted the hooks in `/hooks`) or `foreign` (something
  else sits where the plugin goes). Each row that needs fixing ends with
  the command for that home, such as
  `CLAUDE_CONFIG_DIR=… claude plugin install gruntas@gruntas`, taking the
  plugin from the release's own copy (`gruntas setup` while that copy isn't
  in place yet), and doctor exits non-zero until every row is current;
  `--json` carries the same
  rows. It reads the agents' own files, so no `claude` or `codex` is run.

### Changed

- **A worktree's setup command keeps every build tool to its share of
  the cores, not just cargo.** A heavy setup command (`make`, `npm
  install`, `go test`, …) already got `CARGO_BUILD_JOBS` set to the cores
  split between the build slots. Now it also gets `MAKEFLAGS=-jN`,
  `GOMAXPROCS`, `CMAKE_BUILD_PARALLEL_LEVEL`, `OMP_NUM_THREADS`,
  `PYTEST_XDIST_AUTO_NUM_WORKERS`, `PARALLEL_WORKERS` (Rails) and
  `GRUNTAS_CORES`, for a tool that reads none of these
  (`jest --maxWorkers=$GRUNTAS_CORES`). So several worktrees setting up
  at once no longer each start a worker per core. Any of them you set
  yourself keeps your value, in the sandbox too; other commands get none
  of them.
- **Delegated tasks sent off together no longer pile onto one machine's
  memory.** For 30 seconds after a task is placed on a machine, this one
  included, placement counts it as taking 2 GiB of that machine's free
  memory, before the machine's own reading can show it. So a second
  `gruntas_delegate` or subagent fired right after the first sees the
  memory the first will use: a machine left under 2 GiB is busy, and the
  placement line says how much is left (`this machine is busy (1.0 GiB of
  memory free)`).
- **A heavy setup command waits for memory as well as a build slot.**
  With a slot free, a worktree's build or install step starts only once
  the machine has 5% of its memory available (at least 512 MiB, at most
  2 GiB) and, on Linux, its memory pressure (`/proc/pressure/memory`) is
  under 10%. So a build no longer starts into a machine already short
  of memory and swaps, or gets an agent killed. It waits, never refuses,
  and the setup log says why it waited. A machine under
  memory pressure also counts as busy when a delegated task is placed,
  and the placement line says so.
- **`gruntas_collect` waits up to 9 minutes by default, and up to 25 when
  asked**, in place of 5 and 10, so an agent waiting on a long delegated
  task spends fewer turns and tokens calling it again; both stay under the
  30 minutes Claude Code gives a tool call. While it waits, a client that
  asks for progress hears where the task is about every 30 seconds
  (`running on mac-mini, 4m12s`), which keeps it from timing out the call.
  Its `task_id` is optional now: without one it waits for the newest task
  you delegated that hasn't finished, and says which.
- **A delegated task's result starts with one line of where it ran and
  what it used**: `done on mac-mini in 6m41s · 182k tokens (claude:work) ·
  peak 3.1G memory`, or `failed on mac-mini after 2m10s`. The same comes
  back as `machine`, `wall_seconds`, `tokens`, `account` and
  `peak_memory_bytes` in `gruntas_collect`'s structured result, so an
  agent can size its next task from the last. Peak memory is the Claude
  Code or Codex process's, on Linux; a machine that doesn't report it, or
  runs an older gruntas, leaves that part out.

### Fixed

- **`gruntas_decide` and `gruntas decide` say who answered.** They waited
  for the list's machine to accept an answer but not to apply it, so on a
  busy machine they could stop at "Accepted" with no answer to show. They now
  wait the moment longer for it to be applied, within the same few seconds.

## [2026.12.18] - 2026-12-13

**Your machines keep themselves current.** Every machine gruntas installed now
downloads each release once it is a day old, verifies it, and restarts onto it
only when it has been idle overnight, with the plugins moving with the
binaries from the same signed release. A release that won't start is rolled
back on its own. Upgrading to this release is still `gruntas upgrade`; every
release after it arrives by itself (`gruntas config set autoUpgrade off` to
opt out).

### Added

- **Your machines keep themselves current.** A machine that gruntas's
  installer, `gruntas machines add` or `gruntas upgrade` set up now
  downloads each release once it is a day old, checks its signature as
  `gruntas upgrade` does, and stages it beside the binaries without
  changing anything you run. The server restarts onto it once it has been
  idle for 10 minutes between 03:00 and 06:00 local time, so no running
  turn, held prompt or handover is cut short; a signed security fix, or a
  machine that missed three nights, takes the first idle moment instead.
  `gruntas`, `gruntas-mcp` and the Claude Code, Codex and pi plugins move
  together, the plugins now from the release itself rather than GitHub or
  npm, for `gruntas upgrade` and `gruntas setup` too. A new version that
  doesn't start is rolled back on its own and skipped; a second in a row
  pauses auto-upgrade on that machine until you run `gruntas upgrade`
  there. `gruntas machines`, `gruntas server status` and `gruntas changes`
  show each machine's version, what is staged and when it restarts, and
  why one is paused or blocked. `gruntas config set autoUpgrade asap` takes
  releases as soon as they are out, `off` turns it off, and
  `gruntas config set autoUpgradeWindow 23:00-02:00` moves the window. npm
  installs, source builds, Windows and CI are never upgraded.

## [2026.12.17] - 2026-12-12

**Every repo you work in is a project.** gruntas finds it on its own, however
you cloned it: ssh aliases, `insteadOf`, renames, forks, worktrees and repos
with no remote included. `gruntas projects` and `gruntas project` show each
project whole, across all your machines: its agents, lists, decisions and a
week of activity. Several repos can be one project, a project can attach a
cluster for its work, and `gruntas project share` shares one with your
workspace, open or (on Business) restricted to a cluster. Inside a repo,
`gruntas status` and `gruntas lists` now show that repo's project; `--all`
shows every one (see Breaking change).

### Added

- **Every repo you work in resolves to one project, however you cloned
  it.** `git@github-work:trip1/gruntas` (an ssh Host alias),
  `https://github.com/Trip1/Gruntas.git`,
  `ssh://git@ssh.github.com:443/trip1/gruntas` and an `insteadOf`
  shorthand from any git config file are all `github.com/trip1/gruntas`
  now, in status, lists, held prompts and what your machines announce.
  Every worktree of a repo is the same project; a submodule is its own.
  Changing a repo's remote mid-session is picked up without restarting
  anything.
- **A repo with no remote is a project too.** It gets a `local:<id>`
  project kept in its `.git` folder, so moving the folder keeps it. Lists
  work there and stay on this machine; when the repo later gets a remote,
  its unfinished lists move to that project.
- **`gruntas project remote <name>` picks the remote a repo's project is
  read from**, for a fork whose `origin` is upstream, or a repo with
  several remotes and none named `origin`. Such a repo's sessions still
  run, with a warning naming this fix; `gruntas status` shows them under
  `unresolved — pick a remote: gruntas project remote <name>`, and list
  writes there wait until you pick one.
- **Name a project the way you think of it.** `gruntas status`,
  `gruntas lists` and the MCP tools' `project` argument take a project's
  alias (`gruntas`), any spelling of its origin, `local:<alias>`, the end
  of its path (`trip1/gruntas`) or `.` for the repo you're in. A typo is an
  error naming the close matches, and a name that fits two projects lists
  both, instead of an empty result.
- **`gruntas project alias <name>` and `gruntas project name "<text>"`.**
  A project is named by its repo's folder name; a second repo with the
  same name takes `<owner>-<name>` and the first keeps its name. An alias
  another project holds is refused, naming that project.
- **Renaming a repo keeps its project.** When a repo's remote changes, its
  project follows the new address, says so once (`<alias> now follows …
  (was …)`), and keeps its lists and rules. Your other machines still on
  the old address resolve to the same project, and `gruntas doctor` there
  prints the `git remote set-url` line to catch up. Your projects' names
  and addresses sync across your machines, end-to-end encrypted.
- **`gruntas projects` and `gruntas project <name>` show each project
  whole, across all your machines.** `gruntas projects` lists one row per
  project: agents working (●) and waiting (○), its lists' tasks done and
  blocked, open decisions and when it was last active; a shared project
  shows its workspace, and a muted one sorts last. `gruntas project
  <name>` shows who can read it, the last 7 days of activity, each
  machine's sessions, every list with its blocked tasks named, and its
  open decisions with the command that answers one. Figures from another
  machine say when that machine last reported them. Name a project by its
  alias, its origin or the end of its path (`trip1/gruntas`); a typo gets
  the close matches. Agents read the same through the new
  `gruntas_projects` MCP tool, and both commands take `--json`.
- **`gruntas project activity` shows what a project's sessions, decisions
  and lists did lately, on all your machines**: sessions that finished,
  failed, got blocked or reported, decisions opened or answered, and lists
  finished or failed, from the last day or `--since 2h`. Inside a repo it
  is that repo's project; `gruntas project activity <name>` names another.
  An agent's `gruntas_changes` takes `project` to filter the same way.
- **`gruntas sessions --project` lists one project's sessions.** Name it
  as `gruntas`, `trip1/gruntas`, its origin, or `.` for the repository
  you're in, and it lists the sessions from every clone and worktree of
  that repository on this machine — sessions from before this release
  included, and ones whose worktree you've since removed. A name that
  matches nothing, or several projects, says so and names the candidates.
- **Each machine keeps a daily ledger of its projects.** The background
  daemon now keeps one record per project per day — refreshed at most
  every 15 minutes and when a session ends — of how many sessions and
  turns ran and for how many minutes, plus tokens and cost by provider and
  model, sealed to you like the rest of your store. Each machine deletes
  its own records after 90 days. It is what `gruntas project`'s 7-day
  activity strip and `gruntas projects`' "last active" read, across all
  your machines.
- **Several repos can be one project.** In a second repo, `gruntas project
  add-repo <project>` joins it to a project you already have, and `gruntas
  project remove-repo` splits it back out. Nothing is moved or renamed: each
  repo's lists stay where they are, and a list with the same name in two of
  the project's repos shows as one row with a line per repo. gruntas also
  notices repos that belong together — a session working in a second repo or
  opening a pull request there, or the same list in both within a week — and
  suggests them in `gruntas project` and `gruntas projects`, with the command
  to join them and `gruntas project ignore <origin>` to never suggest that
  pair again. A fork's `upstream` joins its project on its own, said once;
  `gruntas project remove-repo <origin>` splits it out for good. An agent can
  propose a grouping as a decision on its list; only your yes applies it.
  `gruntas project share` offers the project's other repos and the
  suggested ones in the same prompt. A shared project's repos are set only
  by that share. In a monorepo, a session's status line
  shows which package it works in (pnpm, npm or yarn workspaces, Turborepo,
  Nx, Cargo or `go.work`), as `[web]`.
- **A project can say which cluster its work goes to.** `gruntas project set
  cluster design` attaches a cluster to the project you're in, and
  `gruntas project set cluster none` detaches it; several projects can
  share one. When your own machines are busy, work an agent hands to
  another machine from that project goes to that cluster's machines, and
  says why: `gruntas's cluster`. `--on` and a cluster committed in the
  repo's `.gruntas/config.json` still come first. The cluster shows in
  `gruntas projects` and `gruntas project`, on all your machines.
- **Share a project with your workspace.** In a repository, `gruntas
  project share` lets everyone on your workspace's people list see that
  project's lists, decisions, who is working on what and its activity —
  never transcripts, and never what it costs. An admin's machine asks once
  and shares it; a member's asks the admins, and `gruntas project requests`
  and `gruntas project approve` are an admin's one-step yes. Your
  unfinished lists for it move into the shared project. The first time a
  machine publishes there it says so once, and `gruntas project publish
  off` keeps that machine's work personal; `gruntas project follow` and
  `mute` are this machine's own. The registry never learns the project's
  name or origin: a workspace key, named on the signed people list and
  wrapped to each person's machines, seals it. Free shares one project.
- **Renaming a shared project's repo keeps it one project.** When a shared
  project's remote moves to a new URL, each machine that sees it asks once
  whether it is the same project renamed (the default) or a different one.
  An admin's yes adds the new URL to the shared project for everyone,
  keeping its lists, rules and history; a no keeps the new repo's work out
  of the shared project and takes back what went there. Until someone answers, and in sessions nobody is watching,
  work under the new URL keeps going to the shared project, and
  `gruntas status` shows the question waiting. Answers to decisions on a
  shared project's lists, from any of your devices, now reach the machine
  holding the list, and only that machine rules on them. A machine that
  has read a status line, list or record of a shared project refuses an
  older copy the registry serves later.
- **A shared project can be closed to one cluster, and people can leave
  it.** On Business, `gruntas project restrict <cluster>` lets only that
  named cluster's people read a project. Everyone else in the workspace
  still sees its name, and working in its repo tells them once to ask an
  admin to add them to the cluster. Their work stays their own until an
  admin does, and then their unfinished lists for the repo move in.
  `gruntas project open` lifts the restriction. Taking someone out of the
  cluster, or `gruntas project leave`, stops their machines publishing to
  the project at once. An admin's next machine online makes the project a
  new key, so nothing written after that is readable by them. Leaving an
  open project just unfollows it. Below Business, `restrict` says so and
  changes nothing.

### Changed

- **Removing someone from your workspace locks them out of every project
  shared after they left.** The next admin machine online makes the
  workspace's key anew for the people still on the list, and every project
  shared from then on is sealed under the new key, which the removed
  person never had. An admin's machine that shares before then makes the
  new key first.
- **`gruntas status` shows a session outside any git repo under
  `not a repo`**, in place of `(no project)`, and a permission prompt held
  for your phone from such a session is filed there instead of under
  `local`. A worktree whose main checkout was deleted is reported with
  `git worktree repair` as the fix.
- **Lists of a GitHub, GitLab, Bitbucket or Codeberg repo whose remote
  URL has capitals now file under the lower-case name**
  (`github.com/trip1/gruntas`), since those hosts ignore case. Lists
  already filed under an old spelling (mixed case, or an ssh alias host
  such as `github-work/trip1/gruntas`) show under the project again and
  keep their ids: the first machine that finds one records the spelling
  for all of them.

### Breaking change

- **Inside a repo, `gruntas status`, `gruntas lists` and `gruntas project`
  show that repo's project only.** The view starts with a line naming the
  project and `--all for every project`; `--all` shows every project, as
  running them outside a repo still does. Naming a project works as
  before, and `-` in `gruntas lists`' project place now means the repo's
  project too, not every one. An agent's `gruntas_lists` and
  `gruntas_projects` do the same for the repo its session runs in, and
  take `all` to widen; `gruntas_status`, `gruntas_changes` and the
  assistant still see every project. A script that reads every project's
  `gruntas status --json` or `gruntas lists --json` from inside a repo
  needs `--all` now.

## [2026.12.16] - 2026-12-11

**A teammate's code shows on every machine of yours.** When someone you
invited asks to join, whichever of your machines you're at shows their
code, not only the one whose server answered.

### Added

- **A teammate's code shows on every one of your machines.** When someone
  you invited runs `gruntas workspace join`, the machine that opens their
  code now also sends it to your other machines, sealed to each, and each
  shows `Dana (dana@acme.com) wants to join Acme — tell them: K7Q2-M9XD`.
  So you see it at whichever machine you're at, even when the server that
  answered runs on a headless box. Only your own machines get it, as with
  a new machine's code.

## [2026.12.15] - 2026-12-11

**A teammate you invite joins with one code.** Once they've signed in,
setup tells them whom to ask, and when they run `gruntas workspace join`
your running server shows the code to tell them. Setting up a machine no
longer asks to share it. `gruntas workspace join` now takes the code only
when asked or on stdin, never as an argument: see Breaking change.

### Added

- **A teammate you invite asks for their code, and your machine shows it.**
  Once they've signed in, setup's end screen says `→ Acme: ask Maya for the
  code their gruntas is showing, then: gruntas workspace join`. When they run
  it, an admin's running server shows a desktop notification, `Dana
  (dana@acme.com) wants to join Acme — tell them: K7Q2-M9XD`. Dana types the
  code when asked, or pipes it in. The pairing is the same as
  `gruntas workspace invite`'s: the code is made on the admin's machine,
  works once and lapses in 10 minutes, and the registry can't read it or
  add anyone. `gruntas workspace invite <email>` still works as before.

### Changed

- **Setting up a machine never asks to share it.** `gruntas server install`
  no longer asks `Share this machine with Acme?` in a workspace with
  teammates. The machine stays private until you run
  `gruntas cluster join default`. Setup's end screen and `gruntas status`
  say so once.

### Breaking change

- **`gruntas workspace join` no longer takes the code as an argument.** Type
  it when asked, or pipe it in: `echo K7Q2-M9XD | gruntas workspace join`.
  An argument stays in your shell history and is visible to other processes.
  `gruntas workspace join K7Q2-M9XD` is refused and says this. Pick a
  workspace with `--workspace <id>`, not a second argument.

## [2026.12.14] - 2026-12-11

**Shared machines hold a teammate's task to its own worktree.** On a
machine you share with your team, a teammate's task can no longer read
your unpushed commits or files made after it started, or make gruntas run
a command as you through its git config. Update any machine you share
before a teammate uses it. Placement also learns your machine limit before
it sends work to a teammate's machine.

### Added

- **Artifact revisions, not switched on yet.** gruntas.com doesn't sign
  revision ledgers until a later release pins its ledger key, so until then
  `gruntas push --revises` is refused `ledger_unconfigured` and `gruntas
  verify` accepts no production ledger. What arrives with them:
- `gruntas push FILE --revises <slug|link> [--note "…"]` pushes a file as the
  next revision of an artifact's chain instead of an unrelated new artifact:
  `Pushed v3 of chn_… → <link>`. It takes exactly one file and an API key, and
  refuses more before anything uploads. The revision must name the chain's
  head; if it names an older one, the refusal is one line that says which
  revision is the head and to push again with `--revises` set to it. The MCP
  tool `gruntas_push` gains `revises` and `note`, returns the revision (`n`,
  `of`, `chain`, `head`), and on a conflict returns the head as fields; its
  description tells agents to write a one-line note and to revise the head.
- `gruntas history <artifact>` prints the change ledger of an artifact's
  revisions (number, hash, time, agent, note, and which were deleted), and the
  `gruntas_history` MCP tool returns it. `gruntas verify <artifact>` checks that
  ledger and every revision's bytes against the ledger keys your release pins,
  and `gruntas verify --file ledger.json` does it offline. It remembers the
  highest head it has verified for each chain in gruntas's home and refuses a
  later ledger that is shorter or forks from it. A refused ledger exits 4 with
  its reason code; an unreachable registry exits 6.

### Fixed

- **Placement now knows your machine limit before it sends work to a
  teammate's machine.** On a plan with a machine limit, a teammate's shared
  machine that would go over it is skipped with the reason — `rig is over
  your 2-machine limit — skipped. More machines: gruntas billing` — and the
  work goes to your own machines instead, rather than being refused by the
  registry after it was sent. Machines that already count toward your limit
  are tried first. The first time work lands on a shared machine that
  doesn't count yet, gruntas says so: `rig now counts as one of your 2
  machines for 30 days.` A machine you name with `--on` is still sent the
  work and refused `sync_machine_limit` if it's over. Needs a registry that
  reports the limit; an older one leaves placement as before.

### Security

- **A teammate's task can no longer make gruntas run a command as you.**
  A teammate's task can write its own repository's git config, and gruntas
  later runs git there outside the sandbox, as you: when it packs the
  task's result, lists, removes or prunes worktrees, and when the daemon
  reads a session's branch. A clean filter, `core.fsmonitor`, a hooks path
  or another command the task put in that config would have run then. Now
  gruntas reads a teammate's working tree through a git directory of its
  own, with none of the repository's config, hooks or attributes. Git that
  only touches refs runs with every command a config could name switched
  off, and the daemon doesn't read a teammate's session's git state at all.
  Hooks defined in git config (`hook.<name>.command`, newer git) are now
  switched off for every git command gruntas runs, as hook scripts already
  were. A task that points its worktree's `.git` file at a git directory
  of its own doesn't change this either, and `gruntas worktrees remove`
  now removes such a worktree instead of failing.

- **A teammate's task on your shared machine can no longer read your
  unpushed commits.** Its worktree used to share your clone's git objects,
  so a teammate's agent could read commits you hadn't pushed, and the
  snapshots of other tasks that ran from the same clone. It now runs in a
  repository of its own, holding only the task's starting commit with its
  history as origin has it, the commits the teammate sent, and the task's
  own state; the repository is deleted with the worktree. Your clone and
  other tasks' worktrees stay hidden from the task wherever they live, a
  task that names one of your unpushed commits as its start is refused,
  and a task's result is read only from a repository it left as it was
  made. A clone whose git config holds a credential can now host
  teammates, since the task no longer reads that config; a partial clone
  can't, and Git LFS files reach a teammate's task as their pointers.
- **A teammate's task can no longer read files made after it started.**
  Its sandbox listed what to hide when the task began, so a file you
  created in your home during the task, or another task's worktree and
  repository started meanwhile, was readable to it. The sandbox is now an
  allow list: your whole home, your clone and the worktrees folder are
  hidden, and the task reads back only its own worktree and repository
  and, on Claude Code, the toolchains in your home (`~/.cargo/bin`,
  `~/.rustup`, mise's installs and others, never their credentials), so it
  can still build and run its code. Claude Code's own file tools are held
  to the same list, a relative path taken from where its shell is. On Codex, which can't re-open a folder read-only inside
  a hidden one, toolchains in your home stay hidden, as before; ones
  installed system-wide work on both.

## [2026.12.13] - 2026-12-10

**Clusters: your team's machines become one pool.** An admin gives you a
code once; after that, your agents use the machines teammates share when
yours are busy, on the API keys they chose to share, and `--on
cluster:default` pins work there. A people list that admin devices sign
decides who may use a machine, so the registry can't add anyone, and a
teammate's session stays theirs: the owner sees who used the machine and
how much, never what.

### Added

- **Join your workspace's people list once, with a code from an admin.** An
  admin runs `gruntas workspace invite <email>` and gets a code, for example
  `Tell Dana this code: K7Q2-M9XD (10 minutes). Admins of Acme decide who's
  on this list.` Dana runs `gruntas workspace join K7Q2-M9XD` on one of their
  machines. Their other machines then pick the list up without a code.
  - Admin devices sign the list, and every member's machines check it, so
    the registry can't add anyone to it.
  - A wrong or expired code, or a second try with the same code, ends the
    pairing; ask the admin for a new code.
  - `gruntas workspace people` lists who is on the list and who has not
    joined yet. `gruntas workspace admin <person> on|off` lets the owner
    make or unmake an admin.
  - The first time an owner's or admin's machine opens the workspace, it
    starts the list with only themselves on it. Every other existing member
    joins by a code.
  - An admin's running machines re-sign the list every 3 days. A machine
    whose list is more than 7 days old takes no teammate's work.
  - Agents get `gruntas_invite`, which returns the code. It works only for
    an admin, in a session someone is attending.

- **Share a machine with your team's cluster.** `gruntas cluster join
  default` asks which account teammates' tasks use and how many agent slots
  they may take (half, rounded up, by default), then shares the machine;
  `gruntas cluster leave default` undoes it at once. Only your own machine
  or terminal can share it: a registry change alone never adds or removes
  one. Only API-key and gateway accounts (Bedrock and Vertex included) can
  be shared — `gruntas connect … --shareable` and `gruntas instance share
  <name> on|off` mark one, and a subscription login is refused with why,
  with no override. `gruntas server teammates` sets the cap.
  `gruntas cluster` lists the clusters you can use and how many machines
  have room, `gruntas cluster show <cluster>` their machines and owners,
  and the `gruntas_clusters` MCP tool both. On Business, admins make named
  clusters (`gruntas cluster create | add-person | remove-person`); on Free
  and Pro they are refused, and after a downgrade they stay listed, frozen,
  and say why. `gruntas server install` in a workspace with teammates asks
  once whether to share, and `gruntas status` reminds you once.

- **Your agents use teammates' shared machines when yours are busy.** Once
  you've joined a workspace, `gruntas_delegate` (and gruntas's own
  subagents) place work on your own machines first and, only when every
  one is busy, on a teammate's machine shared in your repository's
  workspace, on the API key the owner shared. `--on cluster:default` (or
  `cluster:<workspace>/<name>`) pins work to a cluster, in `gruntas -p`,
  `gruntas sessions new` and `gruntas_delegate`'s `host`; a committed
  `"cluster"` in `.gruntas/config.json` narrows teammates' machines to that
  cluster. Every placement says where and why — `→ rig (Maya's, default) —
  your machines are busy` — and every skipped machine says why, what fixes
  it and who can. A full cluster runs on this machine and says so;
  `--strict` refuses instead, and `-d` returns at once with how to follow.
  `gruntas machines` and `gruntas_machines` list teammates' shared machines
  with their owner, clusters, teammate slots, and whether each is usable.
  A shared machine tells its teammates what placement needs in an
  announcement sealed to their devices, never to the registry.

- **A shared machine checks every teammate's request before anything
  starts.** A teammate's request travels end to end between their device and
  your machine, signed and sealed between the two, and your machine refuses
  it, with the reason and who can fix it, unless the teammate is on its
  pinned, fresh people list and shares a cluster with it, the request comes
  from a device on their own device list, the machine is accepting and on
  mains power, one of its shareable accounts serves the task's harness and
  model, and a teammate slot is free. A registry's word alone admits no one.
  A teammate reaches only the sessions they started on your machine, at
  every `steer` setting, and your own devices can't read, steer or take a
  teammate's session: you see who and how much, never what. When someone
  leaves the people list or a named cluster, or the registry says their
  membership ended, your machine starts no new turn of theirs and stops a
  running one that hasn't finished within 10 minutes, and logs it. A
  teammate's task runs in the sandbox, fenced to its worktree, with none of
  your git credentials and gruntas's home hidden; they push from their own
  machine. A people list your machine can't read or verify counts as lost
  access too, so if the registry stops answering, a teammate's running turn
  stops 10 minutes on.

- **A teammate's task now runs on your shared machine, as their session.**
  An admitted task runs on your shareable account in a fresh worktree of
  your clone, and its session is published as the teammate's: under the key
  their device made, so they read it, steer it and collect it, and your own
  devices and your user key can't open it. It always runs in Claude Code's
  or Codex's own sandbox, failing closed where that isn't available, with
  gruntas's home and your git credentials (`.gitconfig`,
  `.git-credentials`, `.ssh`, git's and `gh`'s config, `.netrc`, the ssh
  agent) out of its reach. Each running task holds a teammate slot until
  its turn ends, and the machine announces how many are in use. A removed
  teammate's running turn is stopped on a timer once 10 minutes have
  passed, and a restart keeps both when their access ended and which
  requests were already answered, so it neither restarts the window nor
  runs a request twice.

- **See what teammates spent on your shared keys.** When teammates' tasks
  run on a machine you share with a cluster, `gruntas budget` on that machine
  shows, per teammate and per shared account, how many sessions they ran,
  the tokens, and the cost priced from models.dev. Your `gruntas machines`
  shows the same rows under each shared machine. Who and how much, never
  what: their sessions stay sealed to them.

- **Clusters are tested end to end against a registry that lies.** A new
  suite runs two people with two machines each against one stand-in
  registry: invite, join by code, share a machine, delegate with `--on
  cluster:default` and with no pin, every decline (a subscription-only
  machine, full teammate slots, the machine limit, a stale people list),
  and removal stopping a running turn. The same stand-in then tries to add
  a person, roll back and fork the people list, withhold a removal, and put
  a machine in a cluster; each is refused, or bounded by the 7-day
  staleness window. `docs/security/threat-model.md` and `crypto.md` now say
  what a hostile registry can still do (deny service, hide a member or a
  machine, delay a removal by up to 7 days) and name clusters' accepted
  risks, including that a teammate's agent runs on your machine, sandboxed
  to its worktree, with that machine's tools.

### Changed

- **gruntas is now MIT OR Apache-2.0, at your option.** Everything that was
  MIT stays MIT: you can keep using it on exactly those terms. Apache-2.0 is a
  second choice beside it, with an explicit patent grant, for anyone whose
  legal team prefers it. `LICENSE` is now `LICENSE-MIT` and `LICENSE-APACHE`,
  and `TRADEMARKS.md` says how the Gruntas name may be used by a fork.

## [2026.12.12] - 2026-12-10

**One install line or one pasted prompt, one browser confirmation, no
questions.** `gruntas setup` adds the plugin to every harness, keeps the
server running after logout, connects a model and asks you to sign in last;
without a terminal it hands an agent the one step for you. Another machine
joins with `gruntas machines add <host>` over ssh, or with one code typed on
the new machine, and every join is announced on your other machines.

### Added

- Every machine that joins your account is announced on each of your
  machines running the server: "studio joined (ssh, by Claude Code in session
  …). Not you? gruntas machines remove studio", or "(code)" for one added
  with a code. The machine that added it signs how and by whom into your
  end-to-end encrypted store, so the registry can't forge it; when that is
  missing the line says "how unknown". `gruntas status` shows the line until
  you've seen it there.
- The README's install section is now the install line, a copy prompt to paste
  into Claude Code or Codex, "Add a machine" (`gruntas machines add <host>`),
  and a line on `gruntas setup` being safe to re-run. The plugin blocks and the
  other ways to install moved to the docs. `prompt.md` and `GEMINI.md` are the
  same five-line prompt plus one paragraph. CI now holds every first-run path
  to its budget (links, codes and questions per path, and no wait off a
  terminal over 90 seconds), with golden transcripts.
- Setup keeps the server running after you log out, without asking and
  without sudo. It tries the user service with linger, then a passwordless
  `sudo -n` for linger, then a detached server with one `@reboot` crontab
  line, and says which is true: "Server on. It stays on after you log out." or
  "Server on, but it stops when you log out. Keep it on: sudo loginctl
  enable-linger <you>". The server's `PATH` now comes from your login shell
  (plus `~/.local/bin`, Homebrew and the nvm default), so it finds `claude`
  and `codex` even when started over ssh. `gruntas setup remove` also takes
  out the crontab line and the detached server.
- Setup, and bare `gruntas` once setup has run, end on a short screen of your
  own sessions instead of the command catalog: who is signed in and this
  machine's name, up to five agents running now across your machines (project,
  tool, summary, machine, age) or "No agents running yet", anything that needs
  attention, and the two next commands. `gruntas help` still shows the catalog.
- `gruntas setup` says where this machine's setup stands and does the steps a
  terminal asks about today. It exits 0 when ready, 3 while it waits on you,
  and 1 if it failed, and `--json` prints versioned events (`found`, `state`)
  a program can read. Bare `gruntas` on a terminal runs it. More of setup
  moves behind it in the releases that follow.
- `gruntas setup` adds the gruntas plugin to every harness it finds (Claude
  Code, Codex and pi) through each one's own CLI, one line per harness: new
  sessions pick it up, and Codex asks you to approve it once in `/hooks`. A
  harness that refuses gets a line with the command to run by hand, and setup
  carries on; `--no-plugins` skips the step. `gruntas setup status` (or
  `--dry-run`) shows each plugin, the server and the account as current or
  missing without changing anything, `gruntas setup remove` takes away the
  plugins setup added, `gruntas upgrade` updates the plugin where it is
  installed, and `gruntas doctor` has a line per harness for it.
- The groundwork for adding a machine over your own ssh: a machine already on
  your device list can now enrol a new one over a channel you trust, with no
  code to read or type. The new machine proves it holds its new keys, is
  added to your list first, and then collects its own sign-in key from the
  registry, which hands it only to that listed machine — no key travels over
  the connection.
- **Add a machine over ssh with one command: `gruntas machines add <host>`.**
  Run it on a machine you already have, naming the new one as ssh does (an
  alias or `user@host`). It checks the host first (reachable, Linux or macOS,
  no newer gruntas there), installs this machine's gruntas release into its
  `~/.local/bin` (its own binaries, or the release download checked against
  its signature), adds it to your machines and signs it in — no link, no
  code, no question. Run it again after anything breaks and it finishes the
  rest; a failure before the machine is added takes back what it installed.
  ssh never forwards your agent, and off a terminal it refuses a host it has
  never seen rather than asking. Native Windows hosts are refused (WSL
  works). `gruntas machines add` with no host still shows a code.
- **`gruntas machines add <host>` needs you, or an agent you're watching.**
  Run from a script, or by an agent in a session nobody watches (a headless
  or scheduled run), it stops before touching anything with "Adding a
  machine needs you: run gruntas machines add <host> in a terminal, or from a
  session you're watching." An agent in a Claude Code or Codex session you
  have open may still run it, and gruntas tells the two apart by the session
  the plugin registered, not by the agent's word. For anyone but a person at
  a terminal, ssh refuses a host it has never connected to, with the fix. It
  can't be started from an MCP tool, the server or another machine.
- **The plugin's MCP server runs without Node.** The Claude Code, Codex and
  Gemini plugins start the server through one launcher: `gruntas-mcp` when it
  is on the PATH, and `npx -y @gruntas/mcp` only when it is not. A machine
  with gruntas and no Node gets the server's tools.
- **A new machine's pairing code shows on every machine of yours running the
  server**, as a desktop notification: `<new machine> (<OS>) wants to join —
  code <code>`. Your other machines receive it sealed to each of them and
  signed by the machine that opened the pairing, so the registry can neither
  read it nor plant one, and no browser ever receives it.
- Connecting a model asks fewer questions. With one harness installed and not
  signed in, `gruntas connect` and setup open its own login directly (the
  pickers stay when there is a real choice), and a new account is named
  `account` (`account-2`, …) with how to rename it said — no name prompt. Off a terminal, setup says a
  harness isn't signed in here as a line to act on once (`claude`, `codex`)
  and still ends ready; it never reads or copies the login.

### Changed

- Setup no longer shows the recovery kit before there is anything to lose.
  `gruntas machines recovery` still makes one, and the reminder to make it
  appears only once this machine has synced a session and while you have fewer
  than two machines.
- **Setup works locally first and asks you to sign in last — and never
  blocks an agent.** `gruntas setup` (and bare `gruntas` on a terminal, until
  setup has once run to its end) first shows what it found on this machine —
  your harnesses, signed in or not, and how many sessions and projects —
  before it contacts the gruntas registry, then the server and the model, and
  only then sign-in. Everything before sign-in works on a machine that never
  signs in. There is no "use gruntas locally" choice any more, and Ctrl-C
  only stops; a home that chose it before keeps it until `gruntas login`.
  Without a terminal, setup prints the one link for you to open and a line
  telling an agent what to run next, then returns — at once under an agent,
  after at most 90 seconds otherwise — with exit 3. The link is kept (0600)
  so every run shows the same one until you confirm it, and an expired one
  is replaced. A first machine whose registration was cut short is now
  finished by the next `gruntas setup`, terminal or not.
- **Errors and hints point at commands you can see.** Where a visible command
  does the job, no error names a hidden one: `gruntas sync init` and
  `gruntas sync join` become `gruntas` (on the new machine), `gruntas sync
  take` becomes `gruntas sessions take`, `gruntas devices` becomes `gruntas
  machines`, `gruntas host` becomes `gruntas server`, and `gruntas auth login`
  becomes `gruntas login`. A check in the test suite holds this, and
  `gruntas sync recover` and `gruntas sync init --start-over` stay, since no
  visible command does those.
- **The sign-in question takes one key.** A prompt whose answers are single
  keys (such as Enter to open the browser at sign-in) answers as soon as the key is pressed, with no Enter. Yes-or-no
  and typed answers still wait for a line.
- **A new machine says at once when none of yours is online** to show a code,
  instead of waiting 40 seconds: `None of your machines is online to show a
  code. Wake one, or run gruntas on it. Then: gruntas setup`, and it names
  `gruntas machines add <this host>` for a machine that can reach it.
- **Adding a machine takes one code and nothing to answer on the old one.**
  The machine showing the code shows it beside the new machine's name and
  OS (`studio (Linux) wants to join — code K7QF-9M3X`) and adds it as soon as
  the code checks — no more `Add …? [Y/n]` for a machine; a browser still
  asks. If the machine that typed the code isn't the one named, the pairing
  stops and nothing is added. The new machine says which of yours is showing
  the code, asks again after a wrong one (up to three codes), and without a
  terminal `gruntas setup` exits 3 telling an agent to ask you for the code
  and pipe it in with `gruntas setup --code-stdin` — never as an argument. A
  machine that was removed from your devices starts over as new without
  asking when there is no terminal.
- **The installer gives you the full build whenever a person is behind it, and
  ends in `gruntas setup`.** Over `ssh box 'curl … | bash'` and from a coding
  agent's shell (Claude Code, Codex, pi) the install used to pick the lean
  build, which can only publish. Now a terminal, ssh's variables or a
  harness's variable mean the full build; CI and containers still get the lean
  one, and with no sign of a person at all it stays lean. The full build's
  install finishes by running the installed `gruntas setup` instead of printing a list of commands: the
  installer exits 1 if setup failed and 0 otherwise, including when setup is
  waiting on a person. `GRUNTAS_NO_SETUP=1` restores the old ending, and
  `--dry-run` prints what the installer would do and does none of it.

## [2026.12.11] - 2026-12-07

**Your sessions, lists and decisions live in one sealed store.** Every
surface reads them from the registry instead of asking each machine, a list
is one list across your machines, and an answer reaches a list whose machine
is asleep. The registry sees only sealed bytes. Upgrade every machine: one on
an older gruntas still shows, through its board, until it is.

### Added

- **The inbox reads your decisions from the sealed store.** It draws what
  this browser last saw at once, then catches up from the registry's feed
  and follows it. An answer is a signed intent, unlocked by your passkey or
  Face ID each time, and shows `Sent`, `Queued for <machine>`, then
  `Accepted by <machine>` or `Refused by <machine>: <reason>`. A machine on
  an older gruntas still shows through its board, marked `<machine> needs
  updating to show here live.`
- **Continue a session on another machine while its machine is off.** When
  the machine holding a session has been offline for ten minutes, the inbox
  offers to continue it on another of your machines, which picks the
  session up from its synced log (`gruntas sync take <id> --from-log`) on
  the project's default branch. Uncommitted work on the sleeping machine
  stays there.
- **Answer a decision while its machine sleeps.** `gruntas decide` and the
  `gruntas_decide` tool now write your answer as a signed, end-to-end
  sealed intent to the store instead of asking the machine that holds the
  list, and say where it stands: `Sent`, `Queued for <machine>`, then
  `Accepted by <machine>` or `Refused by <machine>: <reason>`. The machine
  hosting the list's holder judges an agent's answer exactly as before
  (its `decide` and `steer` settings; never the asker or a session it
  started, now also on another machine) and applies the answer that
  stands the moment it is back. A person's answer replaces an agent's
  until it is applied, and of two, the later wins; a person answers from
  a terminal on the holder's own machine, or from the phone. Answers
  expire after 7 days. Machines on an older gruntas are answered as
  before.

- **A list is one list across your machines.** With sync set up, a list
  (`gruntas_list`) lives in your sealed store on the registry, one per
  repository and key, instead of only on the machine that made it: the same
  repository cloned over ssh on one machine and https on another names the
  same list, two machines creating one key at once end with one list holding
  both sets of tasks, a session moved to another machine keeps holding its
  list, and a new session after a rollover takes it over. `gruntas_lists`
  reads every machine's lists from the store without asking each machine. A
  holder counts as live while its machine is online; one whose machine went
  quiet can be taken over. The unfinished-list cap of 32 is now a project's,
  not a machine's, and a list too large for the store (256 KiB sealed) is
  refused saying so.

- **`gruntas status` and `gruntas_status` read your sessions from one sealed
  store.** Each machine now publishes every session's status as its own
  signed, end-to-end sealed record, with a signed summary of what it holds
  on each refresh; `gruntas status` and the `gruntas_status` tool read them
  all at once and keep a sealed copy on this machine, instead of fetching
  each machine's board in turn. A machine that stopped shows its sessions
  as `Last known <age> ago`, health unknown and never working. If the
  registry leaves out or rolls back a session record, status says so. A
  machine on an older gruntas still shows, through its board, with
  `<machine> needs updating to show here live`. Machines keep publishing
  their boards for one more release.

- **`gruntas_changes` and the assistant read your machines' change logs from
  the same store.** Each machine publishes its last 24 hours of session
  transitions, reports and list events as sealed segments its signed summary
  names, so a session that went working → input-required → working between
  two looks shows all three steps, and nothing is asked of any machine that
  publishes there. A machine that is offline still lists its changes, up to
  what it last published, marked `last known <age> ago`.

- **List changes made while the registry is unreachable are sent when it is
  back.** An agent keeps working on its list offline; its changes are kept
  in an outbox beside `lists.json` (it survives a restart) and merged into
  the one list on reconnect, task by task, so nothing becomes a duplicate.
  If the list was taken over by another session meanwhile, the offline
  changes are dropped and that session's next `gruntas_list` call says so.
  On the first start with the store, the lists each machine already keeps
  upload once: the same list on several machines becomes one, its tasks
  merged and every open decision kept.

### Changed

- **Steering a session on another machine takes effect within a second or
  two.** A message, interrupt, start, take or run sent to another of your
  machines used to wait for that machine's next check-in with the registry,
  up to 10 seconds away. Its daemon now holds a long-poll the registry answers
  the moment a command is sent to it; the check-in still delivers anything
  missed, and a command delivered both ways still runs once. Commands stay
  sealed to the machine they are for.

### Security

- **The JSON library is patched (RUSTSEC-2026-0649, RUSTSEC-2026-0650).**
  `serde_json` before 1.0.157 could overflow the stack parsing deeply nested
  input, and skipped validating a raw value deserialized from a map; 1.0.157
  fixes both. Nothing else changes.

## [2026.12.10] - 2026-12-07

### Added

- **Say how Gruntas's chat replies should read, in a file of your own.** Write
  it in `~/.gruntas/chat-style.md` on the machine Gruntas runs on, in plain
  words ("one line unless I ask why", "no bullets"). Gruntas reads it with
  every message, so a change takes effect on your next message, with no
  upgrade and no restart. Delete it to go back to Gruntas's own style.

### Changed

- **Gruntas's chat replies are skimmable.** By default a reply starts with
  one bold line that answers you, then at most five one-line items; reasons
  and next steps fold into a block you tap open. A greeting gets a greeting,
  not a status report, and what's waiting is repeated only when you ask or it
  changed.
- **Quotes and tap-to-open blocks in the Telegram chat.** Lines starting
  `> ` show as a quote and lines starting `>> ` as a collapsed block. If
  Telegram ever refuses a message's formatting, it is sent again as plain
  text instead of being lost.

## [2026.12.9] - 2026-12-07

### Changed

- **The Telegram chat reads like a chat.** Bold, italics, code and bullets
  now show as Telegram's own formatting instead of stars and backticks; a
  link shows its address in plain sight. A decision comes as a short card:
  the question in bold, one sentence of context, and its options as
  buttons, the recommended one marked ★. Gruntas keeps its replies to a few
  short lines and explains more only when you ask why.
- **Ask Gruntas what needs you, and answer with a tap.** "What's waiting?"
  now shows the open decisions as cards with their buttons (up to five at a
  time), instead of a list of options to answer in words. A machine still
  on an older version says to run `gruntas upgrade` there.

## [2026.12.8] - 2026-12-07

### Fixed

- **@gruntas_bot knows your Telegram account once your phone is paired.**
  The Gruntas Mini App never told the registry which Telegram account is
  yours, so the bot answered everything with "This bot only works for the
  person who paired it." and rang nobody. Now, each time you open the Mini App
  and unlock it, it links the Telegram account that opened it (Telegram signs
  which account that is) to you. Open the Mini App once after updating, from
  the bot's menu button, to link a phone you already paired.

## [2026.12.7] - 2026-12-07

2026.12.6's release stopped before it was published; this is that release,
with one fix.

### Fixed

- **A machine removed from your device list no longer asks the registry for
  its keys from the chat.** The chat's threads now wait for the machine's
  first announcement, as the assistant's does, so a removed machine stops
  asking at once.
- **A question a session asks right after your reply comes back as its
  follow-up.** A session that opened a decision the moment it read your
  message could ring it as a plain decision instead of answering your reply
  with it; your message is now remembered before it is delivered.

## [2026.12.6] - 2026-12-07

**Write to @gruntas_bot as you would to a person.** It answers, steers your
agents, and asks for Face ID only when an act widens what they may do. A ring
carries the question with a button per answer: tap one, or reply in your own
words. Anything else you write goes to Gruntas, which answers within seconds
and can message or stop a session or answer a decision for you. A session you
message tells you what it did. The Mini App is now only for confirming with
Face ID, settings and pairing. Restart the server on each machine after
updating (`gruntas server stop && gruntas server start`).

### Added

- **The Telegram chat now reaches your machines.** Each machine's daemon
  reads what you did in the chat from the registry, a few seconds apart while
  you are using it and less often when it is quiet. It hands each tap and
  reply to the decision or session it is about, and free text to Gruntas on
  the machine that runs it. Everything a machine says in the chat (rings,
  "Answered: …", follow-ups, Gruntas's replies) goes out in order. If the
  registry is down, nothing you wrote and nothing a machine said is lost: it
  arrives once the registry is back. A message is never acted on twice, even
  across a restart, and the daemon logs none of the chat's text. Before this,
  the slices below worked only in tests.
- **A ring in @gruntas_bot now says what it is about, and you can answer it
  right there.** A decision arrives with its question and one button per
  option; tap one, or reply in your own words, and the decision is answered
  on its machine and the message becomes "Answered: Stripe." A decision its
  agent didn't mark reversible shows only "Approve with Face ID", so it still
  takes your phone's biometrics. Failed lists and plan steps give their
  reason, a finished list its title, a waiting session its last status, and the
  brief and the evening wrap arrive whole. A machine set to `gruntas remote
  off` tells you in the chat which command to run to take answers again. Needs
  a registry that carries the chat; machines on a registry without it ring as
  before.
- **Gruntas answers what you write in the Telegram chat.** On the machine that
  runs Gruntas, free text from the chat starts a request at once, ahead of
  scheduled runs, with typing shown and "Working on it…" past about 10 seconds.
  It remembers the last 24 hours of the chat for follow-up questions, caps chat
  requests at 200 a day (separate from `/gruntas`'s 30), and reads a session's
  transcript or the ledger only on a machine at `remote full`. The machine
  announces that it runs Gruntas when you turn it on, and withdraws it on `off`
  or `move`.
- **Gruntas acts on what you write in the Telegram chat.** "Tell the checkout
  one to use Stripe", "stop the migration" or "answer the payment question with
  Stripe" now messages that session, interrupts it, or answers that decision,
  and Gruntas replies with what it did and to which session or decision,
  labelled with its machine and project. If your words fit two sessions it asks
  which one you mean and does nothing. Each act is checked by the machine it
  lands on, as your own act from the chat: that machine's `assistant` setting,
  whether Gruntas reaches it, and its `remote` level (`steer` to message or
  stop a session, `answer` to answer a decision). A refusal is passed back in
  words with the command that fixes it. A decision that isn't marked reversible
  is never answered from the chat: its message comes again with the "Approve
  with Face ID" button. Each act is in the assistant's ledger under the chat
  message it came from.
- **Reply to a session's message in the chat and hear back what it did.** A
  reply to a bot message about a session reaches that session as a message
  from you, marked as sent from Telegram, and the session's first outcome
  after it (finished with its status summary, asking, or failed) comes back
  in the chat, labelled with its machine and project. A question it asks
  arrives with its option buttons instead of a separate ring. A session
  gruntas can't steer (a Codex session) answers in one line why.
- **The ring relay carries the chat both ways.** What you type to
  @gruntas_bot, a reply to one of its messages and a tap on its buttons now
  reach the registry, and the relay can send, edit and acknowledge messages
  with their labels and buttons, show "typing…" and cut long text with a
  visible "…". It still logs no message text. Messages that answer you no
  longer count against the 30 rings an hour; a ring over the budget waits for
  the next hour. The relay's webhook now takes `callback_query` updates too,
  so a custodian re-runs the README's webhook step with the new
  `allowed_updates`.

### Changed

- **Asking Gruntas from your phone works at `remote steer`, the default.**
  Talking to Gruntas no longer needs `gruntas remote full` on the designated
  machine; reading a session's transcript or the assistant's ledger still does.
  This is the first step towards writing to @gruntas_bot as you would to a
  person.
- **The Gruntas Mini App is now three screens: Confirm, Settings and Pairing.**
  The Needs you, Sessions and Gruntas tabs are gone: everyday answers move to
  the chat. Confirm opens from an "Approve with Face ID" button in the chat on
  one item (a plan, a rule, a permission's Allow, or a decision that can't be
  undone), and one Face ID does it. If the machine's `remote` level is too low,
  Confirm says which `gruntas remote` command to run there before asking for
  Face ID; on a machine that's not up to date, it says to run `gruntas upgrade`.
  Settings, from the bot's menu, holds what rings you, quiet hours, the sound
  limit, and what your phone may do on each machine, which it can only lower.
  Pairing completes as you type the code's last character, or you can scan the
  QR code with Telegram instead. Light and dark follow Telegram's theme. The
  desktop inbox at keys.gruntas.com/inbox is unchanged.

## [2026.12.5] - 2026-12-06

**Steer pi sessions too.** A message or an interrupt from your phone, the
dashboard or another agent now reaches a pi session, as it does a Claude Code
session. Restart pi after updating so it loads the new extension.

### Added

- **Steer pi sessions from your phone, the dashboard or the god agent.** A
  message to a pi session now reaches it: a running turn takes it as a
  steer, and an idle session starts a turn with it. An interrupt stops the
  running turn, or says nothing is running. A message sent while you run
  `/compact` or move in pi's session tree is refused with a reason, since
  pi takes none then. Before, gruntas refused both
  ("gruntas delivers nothing to pi yet"). The gruntas extension in pi reads
  the session's steer inbox, as the Claude Code plugin does; restart pi
  after updating gruntas so it loads the new extension. A pi still on the
  old one is refused with a reason that says so.

## [2026.12.4] - 2026-12-05

**`gruntas telegram` opens the real bot.** Pairing a phone now opens
@gruntas_bot, Gruntas's bot in Telegram.

### Fixed

- **`gruntas telegram`'s QR opens @gruntas_bot.** In 2026.12.3 it opened
  t.me/GruntasBot, which isn't Gruntas's bot. If you scanned it, the pairing
  went nowhere: run `gruntas telegram` again after upgrading. The Mini App
  opened outside Telegram now names @gruntas_bot too.

## [2026.12.3] - 2026-12-04

**Gruntas in Telegram: your agents reach you on your phone.** When an agent
needs you, @GruntasBot rings your phone, and one Face ID later you answer,
steer or approve, from a Telegram Mini App that is one of your paired
devices, which neither gruntas.com nor the bot can impersonate. Pair it with
`gruntas telegram`; `gruntas remote` sets how much a phone may do on each
machine, and approving what widens your agents' reach asks a second Face ID.
The same inbox opens in a browser at keys.gruntas.com/inbox.

### Added

- **The same inbox in your browser: keys.gruntas.com/inbox.** A browser
  you paired as a device opens Needs you, Sessions and the Gruntas tab
  top-level at keys.gruntas.com/inbox, for a desk, or for a phone whose
  Telegram can't keep keys. Its passkey unlocks it, for the same 24 hours
  as the dashboard's key frame, and a ring's link (`?m=&r=`) opens its
  decision or session. Answers and steers go on the page's own buttons,
  armed after 800 ms. Approving a plan, accepting or deleting a rule,
  renewing the lease, resuming and allowing a permission prompt ask your
  passkey again at that moment, under a second PRF salt, for this
  browser's approval key. Settings publishes that key, after one passkey
  ceremony, where `gruntas remote full` on any machine lists it to pin, and
  shows its fingerprint. A ring's Open button for a phone that falls back to
  the browser now carries the ring's item too. A browser that isn't paired
  is told so, with a link to pairing. The page talks to the registry's API
  alone and runs no Telegram code.

- **Needs you and Sessions in the Telegram Mini App.** Once unlocked, the
  Mini App shows what needs you across your machines: open decisions with
  Gruntas's recommendation (from the assistant's notebook) and the asking
  agent's own, the options and "Answer in your own words"; answers your
  rules gave that you can still override; Claude Code permission prompts,
  denied in one tap or allowed with a second Face ID; failed lists; and
  sessions waiting for input. Sessions lists every machine's sessions, with
  a page of the redacted transcript (on machines at `remote` full), Message
  and Interrupt. A ring's Open button opens its decision or session; a ring
  the machine doesn't know opens Needs you. A machine whose `remote`
  setting is too low says so, with the command that raises it ("studio
  doesn't take this from a phone. On studio, run gruntas remote full.").
  Every button arms 800 ms after it shows, an answer or steer is signed
  only for a decision or session the Mini App itself opened from that
  machine, and everything an agent wrote is drawn as text, never as markup.
  Commands from the Mini App say `via: telegram`.

- **Talk to Gruntas from your phone: the Mini App's Gruntas tab.** Type to
  Gruntas ("Tell Gruntas…") and its reply shows when the run ends; your
  words go sealed to the assistant's machine, which only it and your devices
  can open. A proposed plan links to its review: the exact steps, each with
  its machine, session and text, "Expires 30 min after approval. Each step
  runs once.", and Approve with Face ID. Rules show their fields and
  statement, and you accept or delete them; you renew the lease (asked when
  it is due), resume after a cap pause, turn the assistant off, set the
  focus and the brief's and wrap's times, read the ledger, lower any setting
  on any machine, switch each ring on or off and set the quiet hours and the
  budget, and see this phone's approval-key fingerprint. Approving a plan,
  accepting or deleting a rule, renewing the lease and resuming each ask a
  second Face ID at that moment, and a machine counts them only under the
  approval key it pinned at a terminal. A machine below `remote full` is
  named in the refusal with the command that raises it there.

- **Pair your phone from Telegram: `gruntas telegram`.** It shows a QR
  that opens the Gruntas Mini App in Telegram, and an 8-character code you
  type there; then Telegram's Face ID Allow, one Face ID, and two questions
  at the terminal: add "Telegram on iPhone" to your devices, and let it do
  everything on this machine, approvals included (a yes sets `remote` full
  and pins the phone's approval key). The QR carries only a pairing session
  id; the code never travels in a link. The phone's keys are split: sealed
  in keys.gruntas.com's own storage inside Telegram, and unwrapped by a
  secret in Telegram's biometric store, so a copied page gets the secret and
  not the keys, and a copy of the phone's files the keys and not the secret.
  They stay in memory only while the Mini App is open, and lock when it has
  been hidden for 60 seconds. If a Telegram device is already listed,
  `gruntas telegram` says so first (a page that asks you to pair again
  without your doing anything may be fake) and offers to remove the old one
  afterwards. Telegram Desktop and Web have no biometric store and can't be
  devices; the Mini App says so. The Mini App, keys.gruntas.com/tg/, is the
  key origin's own code with its own minimal Telegram bridge (Telegram's
  script is never loaded); it alone may talk to the registry's API, and
  every other key-origin page keeps `connect-src 'none'`.

- **Your phone's approval key reaches every machine, not just the one you
  paired it at.** Once paired, the Mini App publishes its approval key,
  signed by the phone's own device key, where `gruntas remote full` on any
  of your machines lists it to pin, as the browser inbox does; until now
  only the pairing terminal could pin it. If that doesn't land, the phone is
  paired all the same and says your other machines can't list it yet; the
  next time you open the Mini App it asks a second Face ID and tries again
  (up to three times).

- **Each machine sets how much your phone may do there: `gruntas remote`.**
  A browser device (the dashboard's, and soon Telegram's) used to get a
  fixed set of commands everywhere. Now each machine has a `remote` setting:
  `off` (only a ping), `answer` (adds reading lists, answering decisions and
  opening a ring's item), `steer` (adds messaging and interrupting sessions;
  the default, what a browser could do before, and rings' items) or `full` (adds reading transcripts, what
  changed, the assistant's ledger, and talking to Gruntas). Raise it with
  `gruntas remote <level>` (or `gruntas config set remote <level>`), which
  asks for a yes at a terminal and refuses without one; `gruntas remote`
  alone shows it. A command above the level is refused with the command
  that raises it ("studio doesn't take this from a phone. On studio, run
  gruntas remote full."). Any device can lower `remote`, `steer`, `decide`
  or `permissions` at once, at every level, but never raise one. Machines
  are unaffected.

- **Pin your phone's approval key: `gruntas remote full` asks which.** A
  browser device can now hold a second key, its approval key, which only an
  unlock of its own opens (a second Face ID on the phone, a second passkey
  prompt on a desktop) and which signs the acts that widen what agents may
  do: approving a plan, accepting or deleting a rule, renewing the lease,
  resume, and allowing a permission prompt. Each device publishes the key
  signed by its own device key. `gruntas remote full` lists your browser
  devices with their approval-key fingerprints, asks which to pin (compare
  each with the one the device shows), and sets `full` after a yes, at a
  terminal only. A machine takes such an act from a browser only at
  `remote full` and only under a key it pinned, for the current assistant
  epoch, and starts at most 20 delegated sessions a day from plans a phone
  approved. A re-paired phone has a new key, which you pin again. The phone
  side that uses it comes with Telegram pairing.

- **The assistant record says who added each rule and approval, so your
  phone can write it.** The record that bounds what the assistant may do is
  now kept in a new format: every rule, plan approval, lease renewal and
  resume carries the signature of the device that added it, and one a
  browser device added also carries its approval-key signature. A machine
  counts such an entry only if it pinned that approval key; a rule's
  deletion counts everywhere, since it only narrows. A browser device can
  approve a plan, accept or delete a rule, renew the lease, resume, turn the
  assistant off, and set the focus and the brief's and wrap's times, but
  never designate a machine, and its `off` raises the epoch by one only. A
  plan's approval covers the time it was approved, so its 30 minutes can't
  be moved later. No device can bring back what a machine signed earlier: a
  machine that saw a rule deleted never counts that entry again, and one
  that accepted a narrower reach counts an older designation of the same
  epoch as the assistant off. The first write from this release copies the
  old record and turns the assistant off for older releases, which refuse
  its actions until upgraded; `gruntas assistant on` and `gruntas assistant`
  name each machine in the reach that "needs updating before it takes the
  assistant's actions."

- **The ring relay, released with its hash.** @GruntasBot's token now has
  one holder: a small Cloudflare Worker in this repository (`web/ring`) that
  the registry asks to ring and that sends only a fixed message per kind of
  news ("1 decision needs you · primevise-arch", "Your brief is ready") with
  one Open button, never text an agent wrote. It refuses any other field,
  checks Telegram's webhook secret, answers whatever is typed to the bot with
  the same "Open Gruntas" button, and sends a chat at most one message a
  second and 30 an hour. Every release attaches it as
  `gruntas-ring_<version>.tar.gz` with its SHA-256 in a signed `.sha256`
  file, which is the only hash it is deployed at; its README is the bot
  custodian's runbook.

- **Machines ring your phone when they need you.** The machine that has the
  news now asks the registry to ring you: a decision your rules did not answer
  (at once, or once the assistant's rule check had its time when a rule could
  answer it), a list that failed, a list's holder session gone, and a session
  waiting on you for over five minutes, once per wait. The assistant's machine
  rings the scheduled brief and a plan step that failed. A rule answer and a
  finished list are sent too, for the registry to drop unless you turned them
  on. A ring carries only its kind, a count, the machine's name and
  fingerprint, and a random nonce, never anything an agent wrote; the machine
  keeps each nonce for 7 days, and the new `ring` host command, which a
  browser device may send, answers what it opened on. A registry that is down
  delays rings for up to a day and loses none. Telegram delivery comes with
  the registry's side.

- **An evening wrap.** `gruntas assistant on --wrap 18:30` has the assistant
  write a short wrap of the day at that time on its machine: what finished
  today, what still waits on you, and what runs overnight with the next
  follow-ups. It is off by default; `--wrap off` turns it off again. Like the
  brief it starts once a day, late if its machine was down at that time, is
  kept with the briefs (`gruntas brief` shows the latest of either), and
  rings your phone. `gruntas assistant` now shows the brief's and the wrap's
  times. The brief's and the wrap's times are kept in the assistant record
  apart from the designation, so a phone can set them later.

- **Answer a Claude Code permission prompt from your phone:
  `gruntas config set permissions deny|allow`.** Off by default. Once a
  person raises it on a terminal, the gruntas plugin holds each Claude Code
  permission prompt on that machine for up to 9 minutes as a decision of
  kind `permission` ("Allow once" or "Deny"), carrying the tool and its whole
  input (up to 16 KB), and rings your phone: an unattended session's at once,
  an attended one's only if its own dialog is still open after 2 minutes,
  once either way. Only a person answers it, never an agent, a rule or the
  assistant. Deny takes one tap. Allow needs `allow` here, `remote full` and
  your phone's pinned approval key, signed over this session, tool and exact
  input, and counts for that one prompt. `ExitPlanMode`, `AskUserQuestion`
  and inputs over 16 KB can only be denied. The plugin never changes the
  input and never adds an "always allow" rule. Whichever answers first wins,
  the session's own dialog or the phone. With no answer in 9 minutes, Claude
  Code's own handling takes over. With the setting off, the plugin answers no
  prompt, as before. The plugin's `PermissionRequest` hook now has a
  600-second timeout. Your phone lowers the setting with `lower`, as it does
  `remote`.

## [2026.12.2] - 2026-12-04

**Every machine of yours is ready for work from boot, and idle machines take
it.** `gruntas server install` makes this machine's daemon a server that
starts at boot on Linux (at login on macOS) and keeps running, and
`gruntas server status` says in one line whether it serves your other
machines, with one command for each thing in the way. A laptop on battery
takes no one else's work, so first run now offers the server on every
machine; and a delegated task goes to a machine with clearly more room.

### Added

- **`gruntas server` says whether this machine serves your other machines.**
  `gruntas server` (or `gruntas server status`) prints one line on whether this
  machine is on, reachable and taking work, and lists each thing in the way
  with the one command that fixes it: not installed, not running, a daemon of
  an older gruntas, not signed in, not registered for sync, no account ready,
  or set not to take work. `--json` gives the same as a record an agent can
  read (`state`, `blockers` with a stable `code` and a `fix` each, the daemon's
  `mode` and when it last announced this machine). It checks each account's
  readiness, as `gruntas providers list` does, so it can take as long as the
  slowest provider's login check. With `--check` it exits 0 when the machine
  serves, 4 when it runs with something in the way, and 6 when it is stopped
  or off. A daemon a service installed by `gruntas machines always-on on`
  started before this release reports its mode as `started` until the service
  is installed again with `gruntas server install`, which rewrites the unit.
  `gruntas server accept on|off` is the new name of `gruntas machines accept`,
  which still works.

- **A machine on battery takes no work from your other machines.** While a
  laptop draws from its battery, its announcement says it is not accepting,
  with the reason `on_battery`, and a task another machine hands it anyway is
  refused `on_battery` before anything starts; a task already running when it
  goes on battery runs to its end, and it takes work again on mains power.
  Your own sessions there, sync and its announcement carry on. `gruntas
  machines`, its `--json` and the `gruntas_machines` MCP tool carry each
  machine's `notAcceptingReason` (`accept_off` or `on_battery`); for a machine
  on battery the fix and placement's reason say "on battery — it takes work
  again on mains power", not `gruntas server accept on`. A machine whose
  power cannot be read is taken to be on mains.

- **`gruntas server install` starts the server at boot; `gruntas server
  uninstall` takes it away.** Install writes the systemd user unit or launchd
  agent, enables and starts it, and on Linux turns on linger for you
  (`loginctl enable-linger`, no sudo), printing each command before it runs
  it; it ends with the server record. Run again, it repairs only what is
  missing: the file, its enablement, linger, or a binary that moved. On
  Linux it never restarts a server that is running, so no turn is cut short:
  a rewritten unit applies at its next start; on macOS a changed agent is
  reloaded, as `always-on on` did on every run. Where linger needs root, the
  server still runs and the record names the fix,
  `sudo loginctl enable-linger <you>`. `--login` starts it at login instead
  and leaves linger alone. On macOS it stays a launchd agent that starts at
  login. The systemd unit now appends the daemon's output to `host.log` in
  gruntas's home, as the launchd agent does. Both carry the `PATH` of the
  shell you install from (its absolute entries), so the server finds Claude
  Code and Codex where you do, at boot and under launchd; on macOS a `PATH`
  that changed alone does not reload a running agent, and applies at its
  next load (`gruntas server uninstall`, then `install`, applies it now).
  The unit and the agent run
  `gruntas server run`; one installed earlier, running `host serve`, keeps
  working until `install` rewrites it. `uninstall` stops the service,
  removes its file, leaves linger alone, and records that you declined the
  server (`server.declined` in config.json), which `install` clears.
  `gruntas machines always-on on|off` and `gruntas host enable|disable` still
  work, as hidden names for these.

- **`gruntas server install` while an agent is working hands over when it
  finishes.** A host daemon gruntas started on its own, with a turn running,
  is no longer stopped or refused: install enables the service without
  starting it and exits 0, the turn runs to its end, and the daemon then lets
  go of its socket, starts the service and exits; a `gruntas` started
  meanwhile waits and connects to the service. Until then `gruntas server
  status` shows a `takeover_pending` blocker, and `gruntas server uninstall`
  takes the handover back. If the daemon ends first, or is of an earlier
  release that cannot hand over, the service starts at the next boot or
  login, or now with `gruntas server install` again.

- **`gruntas server start`, `stop`, `run` and `logs` run the server now.**
  `gruntas server start` keeps this machine serving, with no idle exit, until
  `gruntas server stop` or a restart, without installing anything: a daemon
  started on demand is told to stay (its mode reads `started`), none running
  is started so, and an installed service is started through systemd or
  launchd, once an idle daemon started on demand is stopped (one in use is
  left, with exit 4 naming what uses it). A daemon of an older release
  cannot be told to stay: `start` says to stop it and start again. Run
  again, it changes nothing; it ends by printing the server record.
  `gruntas server stop` stops it as `gruntas host stop` did, and
  `--if-idle` stops it only when no turn runs and no other client is
  connected, else exits 4 naming the sessions and how many clients use it.
  `gruntas server run` runs it in the foreground, for a supervisor of your
  own. `gruntas server logs` prints the last 200 lines of `host.log` (`-n N`
  for another number; `--json` as `lines`) and `--follow` keeps printing
  it. `gruntas host stop` and `gruntas host serve` still work, as hidden
  aliases.

- **`gruntas server status` says when a laptop is on battery.** Its `power`
  is `ac`, `battery` or `unknown`, and on battery the record has an
  `on_battery` blocker with no fix: "'laptop' is reachable, but not taking
  work: on battery", and that it takes work again on mains power.

### Changed

- **On Linux, run `gruntas server install` once to start at boot.** A server
  installed before this release (`gruntas machines always-on on`) still
  starts only when you log in and stops when you log out. Running
  `gruntas server install` once turns on linger, so it starts at boot and keeps
  running while you are logged out; until then `gruntas server status`
  reports `linger_off`. A server running then is not restarted: its new unit
  applies at its next start. gruntas never changes linger by itself.

- **A delegated task goes to a machine with clearly more room.** A task
  handed over with no host (gruntas's own subagents, `gruntas_delegate`) used
  to run on this machine unless it was busy, so your idle machines stayed idle.
  Now it also goes to another machine when that machine's headroom is at least
  0.25 more than this one's: headroom is 1 − the largest of load per core,
  agent slots in use and build slots in use, each of its total. Only the
  best-ranked other machine is weighed, and never one near its usage limit
  for the model. The margin keeps two equally idle machines from trading
  tasks. The stream says so:
  `Running on desk: it has more room (headroom 0.81, here 0.30).` How the other
  machines rank, a host pin, and the fallback to this machine when they all
  refuse are unchanged.

- **First run offers the server with a default of yes on every machine,
  laptops too.** A laptop on battery takes no one else's work, so pressing
  Enter at "Keep this machine available while you're away?" installs the
  server everywhere. A no is recorded as `gruntas server uninstall` records
  it, and so is a no at the end of `gruntas sync join` (Esc, Ctrl-C or a
  closed input is no answer, and nothing is recorded); a machine whose server
  is installed, or that declined it, is not asked again.

- **Every message and help text names `gruntas server`.** An offline or
  UNKNOWN machine in `gruntas machines`, `gruntas sync new --host`, `gruntas
  status` and `gruntas ping`, a server that failed to start, and the daemon's
  own errors now name `gruntas server install`, `status`, `stop` or `logs`
  instead of `gruntas machines always-on on` or `gruntas host …`, which still
  work. `gruntas host` leaves `gruntas help` (`help --all` still lists it):
  every command under it is the server's now, and `host attach` stays, hidden.

### Deprecated

- **`gruntas host status --json` gives `service` as an object from
  2026-12-11.** Today, under the old name, `service` is still the service
  file's path (or null), as before; `gruntas server status --json` already
  gives it as `{platform, file, unit}`, and from 2026-12-11 both names do.
  A script that reads the path should read `service.file` from
  `gruntas server status --json`.

- **`gruntas doctor`'s `always_on` check becomes `server` on 2026-12-11.**
  It is skipped, now and then, when you declined the server (a no at an
  earlier gruntas's first run counts), when this machine is not registered
  for sync, and where there is no service. Otherwise, until 2026-12-11, it
  keeps its name and its meaning: it fails only when the server is not
  installed, and an installed one passes, its line saying what stands in
  the way and the fix. From 2026-12-11 it is named `server` in
  `doctor --json`, and fails, exiting non-zero, on anything that keeps this
  machine from serving but its battery (linger off, a stopped server, no
  account ready, and the rest `gruntas server status` names). A script that
  reads it by name should read either.

## [2026.12.1] - 2026-12-01

**Waiting on you ends when you answer; load is the processor's.** A session
that said it was waiting on you is working again as soon as you reply, and a
machine's six-hour load chart shows how busy its processor is, not how many
of gruntas's own agent slots were taken.

### Fixed

- **A session stops waiting on you once you answer it.** A session whose
  agent reported itself `input-required` ("waiting on you") stayed that way in
  `gruntas status` and on the dashboard after you replied and it went back to
  work, until the agent happened to report again. Now your next prompt, or a
  message sent from another device, ends the wait: the session is working
  again from the first tool call of its new turn. Within the turn that reported
  it, and across a compaction or a resume, the wait still stands; a session
  stopped at the API-key spend cap stays waiting until it is moved on.

### Changed

- **A machine's load history charts its processor, not its agent slots.**
  The six-hour history a machine seals for your dashboard was agent slots in
  use, which only sessions gruntas starts itself take, so a machine busy
  with sessions you started read 0 % all day. Each sample is now the
  machine's 1-minute load average over its cores (100 % with every core
  busy), the highest seen in its ten minutes, so a busy stretch between two
  samples still shows. The wire shape is unchanged; a dashboard reads it as
  before. Placement still goes by agent slots.

## [2026.12.0] - 2026-12-01

**Your machines' kind and load, for a dashboard.** A machine now tells your
other devices whether it is a desktop, a laptop or a mini, and how loaded its
agents have been over the last six hours, inside the records it already seals
to them, so a dashboard can draw it and chart its load while the registry
still sees neither.

### Added

- A machine now reports what kind it is, and how loaded its agents have been
  for the last six hours, to your other devices, so a dashboard can draw each
  machine as a desktop, a laptop or a mini and chart its load. Both ride inside
  the records the machine already seals to your devices, so the registry still
  sees neither. The kind (`form`: `desktop`, `laptop` or `mini`) comes from the
  machine's own OS (the chassis type on Linux, the model on macOS) and is left
  out where the OS does not say. The load history is one sample every ten
  minutes of agent slots in use over slots in all, as a percent; the daemon
  keeps it across restarts, and it is the first thing dropped when a status
  board has to shrink to fit. Older versions ignore both fields. The key
  origin's page and its WebAssembly typings carry them, so a release of this
  carries a new key-origin site hash.

## [2026.11.9] - 2026-11-30

**Lists, decisions and the assistant; your browser as a device.** Agents
declare their work as lists and ask decisions instead of stopping, and any
of your devices can answer them, once. Gruntas, the assistant, triages those
decisions on a machine you designate, recommends in shadow mode, answers what
your rules settle and briefs you, running on your own Claude Code or pi
account. And a web browser can join your devices: its keys sealed under a
passkey, held by a separate key origin, and limited to what a dashboard needs
(ping, lists, decide, message, interrupt), never signing your device list.

### Added

- **Pair a browser from its own page.** The key origin's site now has a
  pairing page (`/pair`): a browser without the SharedWorker or passkey PRF
  support it needs is told it can't pair, and one that has them creates its
  passkey, types the code `gruntas machines add` shows, and is named
  `<browser> on <os>` in your device list. The page makes no network request
  and has no opener: its messages reach the registry through the key frame and
  the dashboard. Every release now attaches the site as one archive,
  `gruntas-keys_<version>.tar.gz`, with its SHA-256 in a signed
  `.sha256` file beside it; that hash is what the site's deploy is held to.
- **Add a browser to your devices.** `gruntas machines add` now pairs a
  browser as well as a machine, once the browser's own pairing page exists:
  it asks "Add the browser '…'?" and the device list records it as a
  `browser`, which `gruntas devices` and `gruntas machines --json` show. A
  browser opens what your machines seal and signs commands, but never signs
  your device list: every client refuses an entry a browser signed, whatever
  it does. Before adding one, `machines add` names every other device on your
  list and warns that each must run this release or later, or it stops
  syncing the list, since no version is recorded. Machines pair exactly as
  before; a browser pairs by a new transcript that binds its kind, so a kind
  changed on the way fails the pairing.
- **A browser can only do what a dashboard needs.** A machine now accepts
  just `ping`, `lists`, `decide`, `message` and `interrupt` from a browser
  device, and refuses every other command `not_for_browser`. What a person
  confirms at a browser is a person's own steer, which the `steer` and
  `decide` settings (they govern agents) let through, as at a terminal. A
  command added later stays closed to a browser until it is allowed on
  purpose.


- **The key frame and the confirmation popup.** The key origin's site
  (`web/keys`) gains the hidden frame the dashboard talks to and the
  top-level popup where steering is confirmed. The frame answers only the app
  origin of its own parent domain (`app.gruntas.com`, or
  `app.gruntas.localhost` in development), passes on only the browser
  device's operations, rebuilt from their own fields, and signs only a GET of
  the device list, this browser's own wrapped key, and a command's answer and
  answer record. A message, an interrupt or a decision answer is signed only
  after Send in a `keys.gruntas.com` popup, and only for a session or
  decision the browser opened from that machine itself: the popup's machine,
  session and decision names come from the device list, board and lists
  answer the key origin verified, never from the dashboard, and the text
  shows any hidden or direction-changing characters. Cancel, closing it or
  letting it lapse sends nothing. Ping and lists sign without a prompt. The
  passkey prompt runs in the frame, or in a key-origin `/unlock` tab where
  the browser refuses it there. The site ships
  its headers for production and development: a CSP with no inline script,
  Trusted Types (one policy, for the worker's URL), no network (`connect-src 'none'`), framing by the app origin
  only, `Origin-Agent-Cluster`, and COOP `same-origin` on top-level pages.
- **The crypto core, compiled for a browser.** A new WebAssembly module
  (`gruntas-wasm`) is `gruntas-core`'s own code with exactly the operations a
  browser device does: pair as the new device, keep keys through a storage
  the page supplies, open a host's presence, status board and answers, take
  up the device list and a rotated key, sign the four registry requests a
  browser may make, and seal and sign a host command from typed fields with
  you as its origin. It returns no key, signs nothing it did not build, and
  makes no request. Its TypeScript declarations, and the message protocol the
  key origin's frame, worker and popup speak (including the click-to-confirm
  step before a steer or a decision answer is signed), are in
  `crates/gruntas-wasm/ts`. Nothing changes for the CLI.

- **A browser device's keys, sealed under a passkey.** The key origin's site
  (`web/keys`) keeps a browser device's keys in IndexedDB only sealed: to a
  key that only the passkey's PRF output unwraps (relying party the key
  origin, one fixed salt for every browser). One passkey tap unlocks them for
  24 hours, shared by every tab through one SharedWorker, and reopening the
  browser inside that window needs no tap; Lock and the 24 hours delete the
  unlock and clear memory. A passkey without PRF is refused at pairing, with
  the reason. Its browser tests run in Chrome with a virtual authenticator.

- **Talk to Gruntas with `/gruntas` in Claude Code.** `/gruntas brief me`
  returns a brief written by a run on the assistant's machine, from any of
  your machines, with its open decisions numbered and the `gruntas decide
  --brief` line that answers them. An intent ("billing ships today, the
  rest waits") returns the plan Gruntas proposes, with its `gruntas ok
  <plan>` command; approving it stays on a terminal. A question about what
  Gruntas did is answered from its ledger. The reply comes when the run
  ends, within about 10 minutes, and is shown to you alone, never to the
  model. Only what you type at the prompt counts: the gruntas plugin's mod
  answers it, and a session started unattended is refused, by this machine
  and by the assistant's. You get 30 requests a day, apart from the
  assistant's own runs. When the assistant's machine is offline, `/gruntas`
  says so at once. `gruntas assistant ask <words…>` is the command behind
  it. Codex has no `/gruntas`, because its plugins carry no slash commands:
  ask from Claude Code, or read `gruntas brief` on a terminal.
- **The designated machine runs the assistant.** With the assistant on, the
  daemon of the machine `gruntas assistant on` designated — and no other —
  asks each machine in its reach for its changes every 2 minutes and after a
  machine comes or goes. When a decision opens, a list finishes or fails, or
  a holder goes, it starts a short triage run of the designated account's
  harness; it also starts the brief at its time, the brief you asked for and
  the follow-ups a run scheduled. One run at a time, each counted against the
  day's 100 (a pause waits for the next day or `gruntas assistant resume`).
  A run has exactly the assistant's tools, and every call it makes is written
  to the ledger. Its recommendations, rule proposals, rule answers and
  follow-ups land in the notebook, and so does the ledger's latest hash. A
  plan you approve with `gruntas ok` is carried out by that machine, step by
  step, each step in the ledger, and stops at a move or `off`. The
  decisions it sees answered count toward shadow mode's score, and the
  status line's counts follow the changes it collects. After `gruntas
  assistant move`, the new machine's ledger carries on from the old one's.
- **The assistant can read a list's repository, read-only and safely.** An
  assistant run can read a file, `git log` (the newest 50 commits) or
  `git diff` of a list's worktree, served by the machine that owns the list.
  Git never reads the repository's own configuration, so nothing it names
  runs or is read: no hooks, filters, external diff, text conversion,
  file-system monitor, pager, includes or alternates. Options can't be
  slipped in as paths or revisions. Paths outside the worktree, symlinks out
  of it, ignored files and secret-shaped names (`.env`, `*.pem`, `*.key`,
  `id_*`, `credentials*`, `*secret*`, `.npmrc` and the like) are refused,
  and a diff leaves secret-shaped files out and says so. A read answers at
  most 32 KB, redacted as transcripts are and marked as untrusted text;
  anything past a limit is refused naming the limit.
- **Rules: Gruntas answers what you already settled, and only that.** After
  you answer two decisions of the same project and kind, with the same
  options, the same way, Gruntas proposes a rule. The daemon takes its
  project, kind, options and answer from those two recorded answers itself;
  the run only words the one-sentence statement. `gruntas rules` lists your
  rules and the proposals with those fields beside each statement;
  `gruntas rules accept <proposal> [list]` and `gruntas rules delete <rule>`
  ask for a yes on a terminal and refuse without one. A rule answers a
  decision only when its project, kind (and list, if you named one) and
  exact option labels match and the agent marked it reversible; the machine
  that owns the decision checks this against your latest rules and refuses
  otherwise, naming which condition failed.
- **`gruntas brief` and `gruntas focus`.** `gruntas brief` shows Gruntas's
  latest brief: what changed, the decisions waiting on you numbered with
  Gruntas's recommendation on each, how often it recommended what you chose
  in the last 30 days, any gap in what it saw and any pause, with the
  brief's id for `gruntas decide --brief`. It reads the records, so it works
  while the assistant's machine is offline, and says its runs wait for it.
  `gruntas brief --refresh` asks for a new one. In the lease's last 3 days
  it asks on a terminal whether to keep the assistant on for 30 more days;
  the answer defaults to no. `gruntas focus "<text>"` tells Gruntas what
  matters now. `--refresh` and `focus` need you at a terminal.
- **The assistant on the status line.** The status line the gruntas plugin
  draws in Claude Code ends with `N waiting on you · M answered by rules`,
  and `paused` or the lists that failed when so. It is read from a file the
  daemon keeps, so drawing it makes no network call.
- **Approve a plan Gruntas proposed, with `gruntas ok <plan>`.** It
  prints the plan's stored steps: each message with its session and
  machine, each interrupt, and each new piece of work with its
  repository, directory, harness, account and model. Text the model wrote
  has control and bidirectional characters removed. Then it asks for a
  yes, on a terminal only. Approved, each step runs once, on the machine
  it names, within 30 minutes. That machine checks the step against your
  approval itself and refuses one that is altered, expired, replayed (even
  after it restarts) or approved before an `assistant off`, naming why. A
  session takes at most 10 plan messages a day. Plans come from the
  assistant's runs, which arrive in the releases ahead.
- **Turn the assistant on, off and move it, from a terminal.** `gruntas
  assistant on --account <account>` lists every machine Gruntas will be
  able to act on, says whose usage its runs use, and asks for a yes. A
  machine set to `steer: children` is left out unless you add it with
  `--include <machine>`. The assistant starts in shadow mode, and its
  lease lasts 30 days. It renews only when you say yes on a terminal:
  run `gruntas assistant on` again on its machine, or with `--host <its
  machine>` from another. `gruntas assistant off`,
  from any of your machines, stops it everywhere. Each machine refuses
  what the assistant sends once it reads the change, or on its return if
  it was offline. `gruntas assistant move <machine>` puts it on another
  machine and cancels plans in flight. `gruntas assistant resume` lifts a
  daily cap's pause. `gruntas assistant` and `gruntas status` show its
  machine, account, mode, lease and pause. A machine's own `gruntas
  config set assistant off` refuses everything the assistant sends it.
  Every one of these needs you at a terminal. Machines now announce their
  `steer` setting to your other machines so `on` can weigh it. The
  assistant's runs arrive in the releases ahead.
- **Your answer replaces one Gruntas gave under a rule, until it is applied.**
  An answer under one of your rules reaches the agent as your standing
  answer. Until the agent marks it applied, `gruntas decide <id> <option>`
  on the decision's machine replaces it: the agent is handed your answer
  as a new one, even at the turn's end right after another, and told to
  apply it instead. Once applied, it is refused as already applied. No
  agent can replace it. The gruntas skill now tells agents to give each
  decision a `kind` and to treat an answer under a rule as yours.
- **Answer a brief's decisions in one line.** `gruntas decide --brief <id>
  a - b` answers the decisions a brief numbered, in its order, one option
  each, `-` skipping one. It answers only those still open and unchanged
  since the brief showed them, and names each one it skipped and why,
  including any on another machine, which takes your answer on its own
  terminal.
- **Everything the assistant does is in a ledger, and its day is capped.**
  The designated machine's daemon writes each call an assistant run makes
  to a ledger kept 30 days, each entry chained to the one before by hash,
  so an entry edited or dropped is detected; the run never writes it. A
  run's short "why" note (up to 300 characters) is shown as the run's own,
  untrusted text. Any of your devices can page through the ledger. Each day,
  from midnight on the designated machine, Gruntas starts at most 100 runs
  for changes, the brief and follow-ups, and answers at most 50 decisions
  under your rules. Past either cap it pauses those until the next day or
  `gruntas assistant resume`. Your own requests are never counted and still
  run.

- **Decisions can say what kind of question they are.** `gruntas_ask` takes
  an optional `kind`, a short slug such as `merge-order` or
  `deploy-target`, the same for questions alike; `gruntas_decisions` and
  `gruntas lists` show it. It is what Gruntas will keep your standing
  answers by, once the assistant comes in the releases ahead. The
  `reversible` flag now decides one thing: only a decision marked
  reversible will ever be answered by a standing answer of yours. Older
  machines read a decision with a kind as before.

- **The assistant starts in shadow mode.** For every open decision it keeps
  a recommendation: the option it would pick, why in a sentence, and the
  evidence. It answers nothing. When you answer with an option, Gruntas
  records whether the recommendation matched, and keeps a match score over
  the last 30 days. Answers in words, answers by an agent or under a rule,
  and withdrawn decisions don't count. Gruntas also keeps the decisions you
  answered (project, kind, options and your choice) for 30 days, which is
  what it will learn your standing answers from.

- **The assistant runs on Claude Code or pi; Codex is refused for now,
  naming why.** Gruntas starts the assistant only on a harness that proves
  each run has exactly the assistant's tools and nothing else, and never
  runs one with a weaker sandbox instead. Codex can't prove it yet: with
  every feature turned off, a Codex run still has `exec`, which runs
  JavaScript that calls Codex's other tools, and subagents.
  `gruntas assistant on` and `gruntas assistant move` refuse such an
  account up front, saying why, before they ask for a yes: a Codex account,
  or any account with `--harness codex`.

- **The assistant on pi.** `gruntas assistant on --harness pi --account
  claude:work` runs the assistant in pi on that Claude Code account, and
  the designated machine's daemon then starts pi for each run, not Claude
  Code. A run's pi loads none of your pi extensions, packages, skills,
  settings or MCP servers, only the gruntas provider for its Claude turns
  and the assistant's tools; before it answers any call, the daemon checks
  that the tools pi declared to the model are exactly the assistant's, and
  the provider stops a turn whose Claude Code reports a tool pi did not give
  it. Either way the run is refused, naming the tool. For pi's own sessions
  the provider now checks Claude Code's tools the same way.

- **Answer a decision from any of your devices, once.** `gruntas_decide`
  answers with an option or in words, and `gruntas decide <id>
  <option|text>` answers on a terminal as you. The machine that owns the
  decision checks the answer and records who gave it: your user id, the
  device it came from, and the answering session for an agent. The first
  answer wins. Sending the same answer again succeeds, and a different one
  is refused with the answer that won. A new setting, `gruntas config set
  decide children|attended|any` (default `attended`), says which agents may
  answer, judged as `steer` judges a steer of the list's holder. An answer
  in words must also pass `steer`, and the session that asked can never
  answer its own decision. Like `steer`, the setting is changed only with
  a yes on a terminal.
- **Lists: an agent declares its work's tasks, and any of your devices reads
  how far along it is.** `gruntas_list` creates a list for the session's
  project by a key it picks (the train's branch, say), with tasks, their
  dependencies and estimates; called again with the same key by a new
  session (after a restart or rollover, once the old one has ended), it
  takes the list over with everything on it. `gruntas_list_task` reports
  each task's state, pull request, note and evidence. Only the list's
  holder and the sessions it started write to it, and an unknown task, an
  unknown dependency or a dependency cycle is refused naming which.
  `gruntas_lists` and, on a terminal, `gruntas lists [project] [list] [page]` read
  every machine's lists: each one's state, counts (done, total, blocked,
  failed), holder health — `gone` once that session ended — and open
  decisions, and one list's tasks 50 at a time; a machine that doesn't
  answer is listed as unknown.
- **Agents ask decisions instead of stopping, and get the answer even
  after the session that asked is gone.** `gruntas_ask` opens a question
  with its options on a list the session holds, and the tasks it blocks
  show as blocked; `gruntas_decisions` lists the open and answered ones
  and can wait up to 10 minutes for an answer; `gruntas_resolve` marks one
  applied or withdrawn. An answer is kept on the machine that owns the
  list until it is applied: whichever session holds the list then is
  handed it at its turn's end, in the same Stop hook block as the report
  reminder (one block, never two in a row), and an idle holder gets a
  one-line nudge. A `gruntas_report` of `input-required` with no decision
  open now hints at `gruntas_ask`; the report is kept as before.
- **`gruntas_changes` reports what happens on your lists.** Besides
  sessions' transitions and reports, it now says when a decision was opened
  or answered, when a list finished or failed, and when a list's holder
  session is gone while the list isn't finished (once no session has
  claimed the list for 2 minutes), each with the list's key and title. An
  agent catching up notices a question waiting, or work left behind,
  without reading every list.
- **The gruntas skill teaches lists and decisions, so any workflow can use
  them.** The skill installed into your agents now says when to create a
  list (work with several steps or several agents), that a subagent reports
  its own task rather than the session's status, when to ask a decision
  instead of stopping, and how to apply an answer: claim, apply, resolve,
  applying an agent's answer only where the workflow's rules allow it. The
  tools' descriptions say when to use each.

### Changed

- **The end-to-end encryption lives in a crate of its own, built for the
  browser too.** `gruntas-core` holds the crypto, the device list, pairing
  and the sealed records, with no networking, filesystem or home directory,
  and builds for `wasm32-unknown-unknown`: the groundwork for making a
  browser one of your devices. It draws randomness through `getrandom`
  (the browser's `crypto.getRandomValues` there) and takes the time from
  its caller. `gruntas-client` re-exports it and keeps the home directory,
  the registry and the clock, so the CLI behaves exactly as before.

### Removed

- **v1 signing of registry calls, which the registry has retired.** gruntas
  has signed v2 since 0.15.0, so nothing changes for you. The
  `gruntas-devregistry` stand-in now refuses a signed request without
  `X-Krowk-Signature-Version: 2` as `signature_invalid`, with a message
  that says to run `gruntas upgrade`, as the registry does; its
  `GRUNTAS_DEVREGISTRY_V1_UNTIL` and `GRUNTAS_DEVREGISTRY_V2_RELEASE`
  settings are gone, and so is the client's handling of the
  `signature_version_retired` code, which no registry sends any more.

### Security

- **The bundled root certificates drop the distrusted emSign roots
  (RUSTSEC-2026-0383).** `webpki-root-certs` before 1.0.10 still trusted
  certificate paths through emSign intermediates the browsers distrust; 1.0.12
  removes them. Nothing else changes.
- **The curve25519 library is patched (RUSTSEC-2026-0620).** Its AVX-512
  backend could compute a scalar multiplication on an attacker-chosen point
  wrongly; at worst a valid signature under an attacker's key would read as
  invalid. `curve25519-dalek` 5.1.0 fixes it; nothing else changes.

## [2026.11.8] - 2026-11-26

**T3 Code runs on your gruntas accounts.** `gruntas t3` writes a launcher per
Claude Code and Codex account and says what to add in T3 Code's Providers:
each instance then runs through `gruntas run --passthrough`, registered,
guarded and with the gruntas tools, while T3 Code keeps its own approvals,
access modes, models and threads. Codex sessions in T3 Code need their
hooks approved once in a terminal, and aren't fenced off the gruntas home
yet: T3 Code's own sandbox setting overrides gruntas's.

### Added

- **`gruntas run <claude|codex> --account <name> --passthrough -- <args…>`
  runs a harness for an app that drives it.** For an app such as T3 Code,
  which runs Claude Code through the Claude Agent SDK and Codex as `codex
  app-server`: the account's launch, with the gruntas plugin and the
  sandbox that keeps the session out of the gruntas home (for Codex, its
  permissions profile after `app-server`), and the app's arguments after
  gruntas's own, a `--settings` of the app's merged into gruntas's. The
  harness's stdin, stdout, stderr and exit code pass through unchanged,
  `--version` included; gruntas writes nothing to stdout and never
  restarts the harness. An account that isn't signed in fails with one
  line on stderr naming `gruntas connect`. `--no-sandbox` works as it does
  in a terminal.
- **`gruntas t3` sets up T3 Code's instances on your accounts.** It writes
  one launcher script per connected Claude Code and Codex account into
  `~/.gruntas/t3/` (`claude-work`, `codex-personal`), each running `gruntas
  run <harness> --account <name> --passthrough`, and prints the T3 Code
  instance to add for each: its name (`Claude · work`), its binary path (the
  script) and its home path (the account's config home). `--json` gives the
  same as data. Rerunning it rewrites only what changed and removes the
  launchers of accounts that are gone.
- **A session an app runs through `--passthrough` is an ordinary gruntas
  session.** It registers with the daemon as attended under its account,
  though the app gives it no terminal, shows in `gruntas status`, and has
  the gruntas MCP tools and skill. Claude Code loads the plugin from
  `--plugin-dir` in the Agent SDK's mode too. Codex's `app-server` loads
  the plugin installed in the account, and runs its hooks once they are
  approved: install it and approve its hooks once, in a terminal, with
  `gruntas run codex --account <name>` and `/hooks`; until the plugin is
  installed, passthrough says how on stderr, once per account. The hooks
  run the gruntas that started the harness, first on its PATH, whatever
  the app's PATH holds. Permission prompts still go to the app unchanged.

### Changed

- **The MCP server's listings say what it does now.** The MCP Registry,
  npm and the Gemini CLI gallery described `@gruntas/mcp` as publishing
  only. They now say what it is: orchestration for autonomous agents, from
  any MCP client — see and steer your agents across machines, hand them work
  and collect the result — with publishing evidence of their work one part
  of it. Its README lists every tool and which platforms have it.
- **`gruntas` says what it is now: "Run your coding agents across every
  machine and account".** The help greeting, the installer, the npm
  package, and the Claude Code and Codex plugins called gruntas a coding
  agent harness. They now describe orchestration for autonomous agents,
  with publishing evidence of the work one of its features.

### Fixed

- **The gruntas MCP tools find a Codex session's daemon on Linux.** Codex
  starts the plugin's MCP server without `XDG_RUNTIME_DIR`, so the server
  looked for the daemon elsewhere and `gruntas_session_info` said the
  session was not registered. The Codex plugin now passes it, and
  `GRUNTAS_HOME`, to its server, and `gruntas_session_info` looks past the
  `node-MainThread` process `npx` starts the server in. Codex asks to
  approve the updated plugin's hooks again, in `/hooks`.

## [2026.11.7] - 2026-11-26

**pi joins gruntas.** `gruntas run pi --account work` starts pi on your work
account with gruntas in it: registered, guarded, the gruntas tools and skill,
and its Claude turns run through Claude Code on any of your accounts, with no
login inside pi. `/account` switches account, and a spent account rolls over
as your rollover setting says. Restart the gruntas daemon after upgrading
(`gruntas host stop`): an older daemon doesn't know pi sessions.

### Added

- **`gruntas run pi` starts pi with gruntas in it.** pi joins Claude Code
  and Codex under `gruntas run`, with the same flags: `gruntas run pi
  --account work` starts pi with the gruntas extension this gruntas carries,
  nothing installed in pi, and its Claude turns start on your Claude Code
  account `claude:work` (`auto` takes rollover's pick; without `--account`,
  the account pi used last). Unless you pass `--model` or `--models`, pi
  starts on `gruntas/<the account's default model>`. pi has no sandbox and
  gruntas adds none: `--no-sandbox` changes nothing, and `gruntas help run`
  points at containers and pi's sandbox extensions. A Codex account,
  `--unattended` and `--no-plugin` are refused, each saying why.
- **`gruntas hook pi <event>` takes pi's sessions.** pi joins Claude Code
  and Codex as a harness gruntas's hook reads: a pi session registers as
  harness `pi`, and its account is pi's config home, `PI_CODING_AGENT_DIR`,
  else `~/.pi/agent`. The `@gruntas/pi` extension that sends pi's events
  there is built with each release; it is not on npm yet.
- **pi sessions get the gruntas MCP tools and skill.** With `gruntas` and
  `gruntas-mcp` on the PATH, the `@gruntas/pi` extension gives each pi
  session the gruntas MCP server (`gruntas_report`, `gruntas_session_info`,
  `gruntas_delegate`, `gruntas_collect`, `gruntas_machines`, publishing and
  the rest), its tools declared to the model as `mcp__gruntas__<tool>`, and
  the gruntas skill. pi starts `gruntas-mcp` itself, so
  `gruntas_session_info` finds the pi session it runs in.
- **`@gruntas/pi` runs the pi extension the installed gruntas carries.**
  The package is a small loader with no dependencies of its own: as pi
  loads it, it asks the `gruntas` on the PATH for the extension gruntas
  carries and runs that, so pi always runs the extension of the installed
  gruntas, at its version, and upgrading gruntas upgrades it with nothing
  to do in pi. The gruntas skill comes from gruntas's copy, the same file
  the installer puts in `~/.agents/skills/gruntas`, and only where pi does
  not already find that one, so pi no longer warns of a `gruntas` skill
  collision. Without `gruntas` on the PATH it only shows the install hint;
  on Windows, and under `gruntas run pi`, it does nothing.
- **`gruntas run claude --account <name> --no-plugin` runs Claude Code on
  an account for another program.** It starts Claude Code on that account,
  its login or key kept in gruntas, without the gruntas plugin or hooks, so
  the session never registers as an agent of its own, and passes its
  arguments, stdin, stdout and exit code through untouched. A program that
  drives Claude Code, such as one built on the Claude Agent SDK, can run it
  as its Claude Code. Nothing in the account's settings or plugins changes.
- **pi's Claude turns run on your gruntas accounts.** The `@gruntas/pi`
  extension gives pi a `gruntas` provider, whose models are
  `gruntas/<model>`: each turn runs through Claude Code on the session's
  gruntas account, started by `gruntas run claude --account <name>
  --no-plugin`, with Claude Code's own system prompt and pi's tools run by
  pi. No account needs a login inside pi, and no login or API key ever
  reaches pi. A session starts on the account it used last, else on the
  ready account rollover ranks first. The provider is adapted from the
  MIT-licensed `pi-claude-subscription` (see THIRD-PARTY-NOTICES).
- **pi sessions register with gruntas.** With `@gruntas/pi` installed
  (`pi install npm:@gruntas/pi`), a pi session shows in `gruntas agents` as
  harness `pi` from its start until it ends, its tool calls count as its
  activity, and a run that did work without a `gruntas_report` is reminded
  once to report. Without `gruntas` on the PATH the extension only says how
  to install it; a missing or stopped daemon never holds pi up.
- **A pi session rolls over when its account runs out.** The usage Claude
  Code reports during pi's turns now lands in gruntas's usage record under
  that account, as a Claude Code session's does. When an account hits its
  limit, pi follows your `rollover` setting: `offer` asks whether to
  continue on the next account (the question times out, so nothing hangs;
  with no UI, as in `pi -p`, it only names the next account and when the
  limit resets), `auto` moves and says so, `off` leaves it to you. A
  prompt already queued behind the limit waits for that choice, so it runs
  where the session moved. For now pi moves only between subscription
  accounts, never onto an API key. `gruntas providers list --check --json`
  rows now carry each account's `config_dir`, as `providers list` does,
  which is where the usage is recorded.
- **`gruntas providers next [--from <account>] [--tried <a,b>] --json`**
  answers the signed-in Claude Code subscription a session moves to, by
  rollover's ranking, with your `rollover` setting and when `--from`'s limit
  resets. The pi extension asks it, also for the account a new session
  starts on.
- **pi's bash calls get the paste guard, and its heavy builds take a build
  slot.** A bash command in pi that the paste guards refuse (an upload to
  a paste site, a bare gruntas card link in a `gh` body) is blocked with
  the guard's message, as in Claude Code and Codex, and, never having run,
  is no work the session is reminded to report; any other runs as it was,
  waiting at most two seconds on gruntas. A command on the
  `builds.heavy` list, such as `cargo build`, counts toward the machine's
  build slots while it runs.
- **`/account` in pi picks the gruntas account Claude turns run on.** It
  lists every gruntas account with its kind, readiness and usage left per
  window, the current one marked; choosing one moves the session to it from
  the next request, and pi's footer shows `gruntas: <account>`. Codex
  accounts are listed as not usable from pi yet. `/account <name>` moves
  directly, which is how it works where pi has no UI.
- **gruntas fetches the Claude Agent SDK for pi once, from npm, rather
  than shipping it.** The pi extension gruntas carries runs its Claude
  turns through the Claude Agent SDK, which is Anthropic's, not MIT, so
  gruntas doesn't distribute it. The first time gruntas writes the
  extension (`gruntas pi extension`, `gruntas run pi`) it says so and
  installs the exact SDK version it pins from npm, checked against the
  pinned integrity hash, with install scripts off, into its own pi
  directory and nowhere else; after that it fetches nothing. Without npm or
  a network, pi's gruntas hooks, tools and skill still work, and pi says
  how to get the `gruntas/` models working: install npm, then run
  `gruntas pi extension`.

## [2026.11.6] - 2026-11-25

**`gruntas run claude` works with your logins.** The sandbox an attended
session runs in now only hides the gruntas home, so ssh-agent, the keyring
and every domain work as they do in your own `claude`.

### Fixed

- **`gruntas run claude` reaches your logins and the network.** An attended
  session's sandbox now only hides the gruntas home: ssh-agent, the keyring
  (`gh`, `docker` and other CLIs that keep their login there) and every
  other Unix socket work, commands can write anywhere in your home but the
  gruntas home, and the network goes through an open proxy gruntas runs
  for the session, so no domain asks first (unless your `--settings` names
  a proxy or denied domains of its own, or Claude Code's managed settings
  files set network rules, which are kept). The fence is soft: it keeps
  the session from reading the gruntas home, not one set on getting around
  it. Unattended sessions (`--unattended`) keep the full sandbox.

## [2026.11.5] - 2026-11-25

**See your account, machine and usage under the prompt.** In Claude Code,
a quiet status line now reads `elvinas-herder, thinkpad     69% weekly,
12% 5-hour`, its numbers turning amber, then red, as an account nears its
limit.

### Added

- **A status line under the prompt says which account and machine you are
  on, and what the account has used:** `elvinas-herder, thinkpad     69%
  weekly, 12% 5-hour`. It is dim, with the numbers turning amber from 80%
  (with when that window resets) and red when full; a window Claude Code
  has not reported says `unknown`. On a narrow terminal it drops the
  machine, then the reset, then the account, never the numbers. Your own
  `statusLine` command keeps every row it prints, with this line under it
  where a row is left.

## [2026.11.4] - 2026-11-25

**Switching accounts in Claude Code works as it should.** The account
picker shows what each account has used (`90% weekly, 3% 5-hour`), read
from current usage rather than days-old figures, and looks the same in
every session. A switch made before anything was said starts a new session
instead of failing, and `/exit` or Ctrl-C no longer sends a launched
session round your accounts.

### Changed

- **The account picker says what each account has used, the way Claude
  Code does: `90% weekly, 3% 5-hour`.** It said what was left, mixed in
  the plan, and could read days-old figures (below). The same picker now
  opens in every Claude Code session; in one `gruntas run claude` did not
  start, Enter says how to start one that can switch, where before you got
  a text list instead.

### Fixed

- **The picker and rollover read your accounts' current usage.** A session
  `gruntas run claude` started reported its usage under its config
  directory, which neither the picker nor rollover looked at: they went by
  readings days old, so the picker showed odd percentages and rollover
  could pick an account already at its limit.
- **`/exit` and Ctrl-C end a launched session again, rather than rotating
  through your accounts.** Rollover could hand the session from one spent
  account to the next and back, so every exit started Claude Code again on
  another account. A run now moves back to an account it left only once
  that account's usage has reset, or when you pick it; and before it
  starts Claude Code on the next account, `gruntas` waits 3 seconds, in
  which Ctrl-C ends the run there.
- **Switching accounts right after `/gruntas:account`.** When nothing had
  been said in the session yet, the switch tried to resume it and Claude
  Code answered "No conversation found"; a new session now starts on the
  next account.

## [2026.11.3] - 2026-11-25

**Switch accounts from inside Claude Code with the arrow keys.** In a session
`gruntas run claude` started, `/gruntas:account` opens a picker of every
account you have connected; Enter moves the session there and it carries on
in the same terminal. Switching from an exported `CLAUDE_CONFIG_DIR` home, or
before the first message, now works, and `gruntas` shows the Gruntas
monogram.

### Added

- **`/gruntas:account` is a picker.** In a Claude Code session `gruntas
  run claude` started, `/gruntas:account` alone opens a list of every
  account you have connected: the ones this session can move to first, by
  what their 5-hour and 7-day windows have left, then the rest, each saying
  why not (this session, not signed in, the same login, a Codex account).
  Arrow keys move, Enter switches: the session exits and resumes on that
  account in the same terminal. Esc keeps the account you are on.
  `/gruntas:account <name>` and `--cancel` work as before.

### Changed

- **`gruntas` shows the Gruntas monogram**, the pixel G of the logo, in
  place of the mark it carried over from Krowk.

### Fixed

- **Switching away from your default Claude Code account when your shell
  exports `CLAUDE_CONFIG_DIR`.** The session ran in that directory, but the
  switch looked for its conversation under `~/.claude` and gave up; it now
  carries it from where the session ran.
- **Switching before anything was said.** A session left before its first
  message has no conversation to resume, so the switch gave up; a new
  session now starts on the next account instead.

## [2026.11.2] - 2026-11-24

**Start Claude Code or Codex on any of your accounts, and keep working when
one runs out.** `gruntas run claude|codex` launches the stock harness on the
account you pick, sandboxed and with the gruntas plugin. When that account's
usage runs out, the session moves to the next account with room at the same
model tier: another subscription, then the other harness, then API keys
within a spend cap. Any agent can now ask what your swarm is doing (the god
agent), and `gruntas status` is the agent tree, as announced in 2026.11.1
(see Breaking change).

### Breaking change

- **`gruntas status` is now the agent tree**, announced in 2026.11.1:
  every agent on every machine of yours, by project, machine and parent
  session, as `gruntas agents` showed it, which still works. `gruntas status
  [project]` takes a project, and its `--json` is the tree's, not the
  readiness table's; exit 3 no longer means no account is ready. On Linux
  and macOS only, as the tree needs sync. Whether each Claude Code or Codex
  account is ready is `gruntas providers list --check`: the same table,
  JSON and exit 3.

### Added

- **A rollover ladder for sessions `gruntas run` starts.** When an account
  runs out, the next one comes from a ladder at the session's model tier:
  another subscription of the same harness, then a subscription of the
  other harness (Claude Code ↔ Codex), then API-key accounts, the same
  harness first; within each rung, the account with the most room first.
  A session never drops to a cheaper tier. `ladder` in
  `~/.gruntas/config.json` sets the tier table (`tiers`: `frontier`,
  `standard`, `fast`, each with its Claude Code and Codex model ids, `*`
  matching any run of characters) and which rungs are tried in what order
  (`rungs`: `same-harness`, `other-harness`, `api-key`).
- **A spend cap on API-key rungs.** A launched session that climbs onto
  an API-key account spends at most `ladder.keyCapUsd` (US dollars, $10
  unless set) from the moment it got there; at the cap it stops,
  input-required, with the reason on its status. The switch notice names
  the account, its rung and the cap. Attended Codex sessions, whose spend
  cannot be read, never move onto an API-key account.
- **A session can continue on the other harness without losing its
  place.** When the ladder moves a launched session from Claude Code to
  Codex or back, the new session starts in the same worktree at the
  equivalent model, its first message a handoff: what the old session last
  reported (summary, phase, plan, next step, recent reports) and, from a
  Claude Code session, a summary of its recent turns. `gruntas status`
  shows the two as one chain (`old → new`); the old session reads
  `canceled`, "continued on" the new one, and `--json` names it under
  `continuedFrom`.
- **An attended `gruntas run` session continues on the next account after
  `/exit`.** `gruntas run claude` and `gruntas run codex` now stay the
  harness's parent in your terminal, passing Ctrl-C, signals and the exit
  code through. When the account runs low, a Claude Code session shows which
  account comes next as a toast and in its status line; type `/exit` and the
  same session resumes there in the same terminal. Exiting without such a
  notice ends the run as before. A resumed session gets `--resume` and the
  model only, not the flags the first run was started with. When the next
  account is on the other harness, the work continues there in the
  background, from a handoff, and `gruntas status` shows it.
- **Unattended Claude Code workers keep going when their account runs
  out.** When the account of a session `gruntas run claude --unattended`
  started hits its usage limit and the ladder's next account is another
  Claude Code subscription, the gruntas daemon stops the background
  session, copies its conversation into that account and resumes it there
  in the background, sending the prompt the limit cut off again; when the
  next account is on Codex, it stops the session and continues it there
  from a handoff — with `gruntas config set rollover auto`. A worker
  that runs out again on the account it moved to moves on, down the
  ladder, however soon after the last move. Without `auto`, the
  session's status turns input-required and names the account it would
  move to.
- **See your accounts and move a session to one with `/gruntas:account`.**
  `gruntas providers list --check` (and `--json`) now says, for each Claude
  Code or Codex account, the login it is signed in as, its plan where the
  vendor names it, how much of each usage window is left and when it
  resets, and which accounts share one login. Inside Claude Code,
  `/gruntas:account` lists the same for the session's harness, marking the
  account it runs on, and answers locally, without a model turn. In a
  session `gruntas run claude` started, `/gruntas:account <name>` queues that
  account: type `/exit` and the same session resumes there on the same
  model; `/gruntas:account --cancel` drops it. It moves only to a ready
  account of the same harness on another login, and says why otherwise.
- **The god agent: ask any agent what your swarm is doing.** The plugin's
  MCP server offers `gruntas_status`, `gruntas_changes`, `gruntas_read` and
  `gruntas_ping` to every agent, and `gruntas_message` and
  `gruntas_interrupt` within each machine's `steer` setting, on any paired
  device. Answers from other machines take a few seconds: a machine that
  was just asked something refreshes every 2 seconds for the next 2
  minutes. A machine on an older gruntas is reported as needing an update.
- **`gruntas_read` reads a session's transcript from the machine it runs
  on**, newest first, about 12 KB a page with a cursor for the page before,
  secrets redacted and the text marked as the session's own. Interactive
  Claude Code sessions (their transcript's last 2 MB) and sessions gruntas
  runs can be read; a Codex session answers that it can't be read yet.
  Nothing is copied off the machine except the page asked for.
- **The god agent messages and interrupts gruntas-run sessions.** A message
  to an idle session is its next prompt, run in the `default` permission
  mode and framed with who sent it; to a running one it is a steer into the
  turn. Codex and headless sessions answer "can't steer this session yet"
  with the reason.
- **The god agent messages and interrupts interactive Claude Code
  sessions.** In a session with the gruntas plugin, a message arrives as a
  prompt marked with who sent it, and an interrupt stops the running turn or
  says nothing is running. The target machine's `steer` setting decides
  first. The plugin's mod checks for steers every 2 seconds without starting
  a process.

- **The god agent's status, changes and ping.** `gruntas_status` lists one
  line per session (state, health, quiet for, summary) from every machine's
  board, for one project when asked, 200 rows a page. `gruntas_changes`
  lists what each machine's sessions did since a time, from a 24-hour log
  each host now keeps, with machines that don't answer listed as unknown.
  `gruntas_ping` is `gruntas ping`.

- **`gruntas run claude|codex` starts the stock harness on one of your
  accounts** (`--account work` is `claude:work`; none is the account plain
  `claude` or `codex` in your shell uses), with the gruntas plugin and a sandbox that
  keeps the session out of the gruntas home. Claude Code gets one
  `--settings` that merges yours with the sandbox block and gruntas's
  worktree hooks; Codex gets a permissions profile that can't read the home.
  `--no-sandbox` drops the sandbox for one attended run, `--unattended
  "<task>"` starts a background session, and nothing is written into the
  account. Arguments gruntas doesn't own pass through to the harness as
  typed. Linux and macOS.
- **Unattended Claude Code workers stop themselves when done.** `gruntas
  run claude --unattended "<task>"` starts a `claude --bg` session inside
  Claude Code's full sandbox and prints its id; it refuses where that
  sandbox can't run (bubblewrap and socat on Linux). The gruntas daemon
  stops the session once its agent reports the task finished and its turn
  has ended, never mid-turn. The workspace must already be trusted on that
  account: open it once with `gruntas run claude --account <name>`.
- **`gruntas run <harness> --account auto`** starts on that harness's
  account ranked first by rollover's headroom ranking, and says
  which it picked, how much was left and when it next resets. A signed-out
  account is passed over. With no other account to spare it uses your own.
- **`gruntas run claude` hands the terminal to Claude Code** on the account
  you pick. Where Claude Code's sandbox can't run (Linux without bubblewrap
  or socat), it says so and starts only with `--no-sandbox`. Each run
  writes the gruntas plugin this gruntas carries into gruntas's own data
  directory and loads it from there, so the session registers with the
  daemon without the plugin being installed in any account. Its MCP
  server is the `gruntas-mcp` installed beside that gruntas, so the two
  match; `npx -y @gruntas/mcp` only when there is none.
- **`gruntas run codex` works attended and unattended.** Attended, gruntas
  becomes `codex` on the account's `CODEX_HOME`, in a permissions profile
  that reads everything and writes the project but can't read the gruntas
  home or reach the gruntas daemon.
  `--unattended "<task>"` starts the task as a session of the host daemon's
  Codex engine, held to the same profile on every turn, and prints its id;
  a thread Codex opens outside the profile is stopped before it runs
  anything. Such a session stays on Codex accounts, and needs the host
  daemon on the same gruntas version. Codex can't load a plugin it hasn't installed, so the first run
  on an account without the gruntas plugin says how to install it.

### Changed

- **The first `gruntas config set rollover auto` asks you to accept** that
  you are responsible for how your accounts are used under each vendor's
  terms. It needs a yes at a terminal and is refused without one; the date
  you accepted is kept in `~/.gruntas/config.json` as `rolloverAcknowledged`,
  and later sets don't ask again.

### Fixed

- **An interactive Claude Code session counts as attended.** Claude Code
  runs its hooks without a terminal, so every Claude Code session with the
  plugin was registered as unattended, and under the default `steer`
  setting (`attended`) its god agent could message or interrupt only the
  sessions it had started. The session's own terminal now decides.

## [2026.11.1] - 2026-11-23

**Every agent on every machine of yours, in one place.** Agent sessions in
Claude Code and Codex now report a standard status that your devices can
read and the registry can't. `gruntas agents` shows it as a tree across your
machines, and `gruntas ping` checks a machine or a session is alive. Next
release, `gruntas status` becomes that tree; move readiness scripts to
`gruntas providers list --check` now (see Deprecated).

### Added

- **`gruntas agents [project]`: every agent on every machine of yours, as
  one tree.** Read from each machine's sealed status board, it lists them by
  project, machine and parent session, each with its state (`working`,
  `input-required`, `completed`…), its health (`SERVING` while its harness
  runs, `NOT_SERVING` once it is gone), how long it has been quiet and its
  one-line summary. A machine is `SERVING` while its presence is live and
  `UNKNOWN` once it lapses. Name a project (`github.com/acme/app`, or any of
  its remote URLs) to see only it; `--json` is the same tree.

- **`gruntas ping <machine|session>`: is it alive?** The machine's daemon
  answers an empty request, and gruntas says "answered in N s"; that includes
  the machine's presence refresh (up to 10 seconds), so it is a liveness
  check, not a latency. A session is found on the status boards and its
  machine pinged, and the answer adds the session's health and last
  activity. A machine whose presence lapsed is `UNKNOWN`, said at once with
  nothing sent (exit 6). Machines on older gruntas answer that they do not
  know the command.

- **`gruntas providers list --check`**: the readiness check `gruntas status`
  gives today, the same table and the same `{"ready", "instances"}` JSON,
  exiting 3 (`none_ready`) when no instance is ready.

- **The status layer's contract: every agent session's status as an A2A
  v1.0 Task.** A session's state, one-line summary and when it was set are
  A2A's `TaskState` and `TaskStatus`; what gruntas knows about it (project,
  machine, harness, account, parent session, branch, HEAD, worktree, dirty
  flag, phase, plan, PR, checks, cost, last activity and health) rides in the
  Task's metadata under `https://gruntas.com/a2a/status/v1`, each field
  marked as reported by the agent or observed by the harness. Its JSON
  Schema is published beside the protocol's (`status-task`, `status-board`
  and `status-counts` in `crates/gruntas-harness/schema/`). `gruntas agents`
  and `gruntas ping` show it.

- **Each machine publishes a sealed status board of its sessions, which
  your other devices can read.** With sync set up, the host daemon seals a
  board of its registered Claude Code and Codex sessions to your devices
  and puts it on the registry when a session changes, at most once every
  5 seconds, and again with every presence refresh. Over 256 KB it drops
  finished sessions older than an hour, then reports beyond the last 3,
  then shortens summaries. With each publish the registry gets only the
  machine's health and how many sessions are in each state and health,
  under a random statistics id kept in `~/.gruntas/status-statistics-id`
  and never the device id. Any of your devices reads every machine's board,
  and a session's "quiet for" is worked out from the board's own publish
  time, so it never compares two machines' clocks.

- **Agents report their status with `gruntas_report`.** The plugin's MCP
  server has a new tool that takes a state (an A2A `TaskState` such as
  `working` or `input-required`), a one-line summary, and optionally a
  phase, what it is blocked on, its PR and what comes next. The machine's
  daemon keeps it as the session's Task, marked as the agent's, with its
  last 10 reports, and the tool answers the status as it now stands. When
  a session made tool calls since its last report, its `Stop` hook adds a
  one-line reminder to report, once per stretch of work. The plugin's
  `PostToolUse` hooks now run for every tool, not only Bash, so the daemon
  sees that work.

- **The host daemon keeps every plugin session's status from what its
  hooks see.** A permission prompt makes a Claude Code session
  input-required until its next activity (a tool call finishing, a refused
  permission), `SessionEnd` makes it completed, and a harness that exits
  without one makes it canceled; its health is `SERVING` while the harness
  runs and `NOT_SERVING` after. The daemon reads the session's branch, HEAD,
  worktree and dirty flag with git itself, at the session's start and at
  most every 5 seconds after activity, so the hooks stay fast. Kept in
  `status.json` beside `registrations.json`, and that is what the status
  board publishes. The Claude plugin adds
  `PermissionRequest` and `PermissionDenied` hooks, which never answer the
  prompt; the `activity` frame gains `permissionRequest` and `active`. Codex
  has no permission hook, so its sessions are never shown input-required
  unless their agents report it.

- **`gruntas hook <harness> <event>`, the entry point for the Claude
  Code and Codex plugin's hooks.** It reads the harness's hook payload on
  stdin and tells the host daemon about the session over its socket, in a
  new `activity` frame (`activity` answers it). The daemon keeps the
  registered sessions in `registrations.json` beside its socket, so a
  restarted daemon still knows them, and drops a session once the harness
  process its hook named has exited. `SessionStart` starts the daemon
  when none runs (without the harness session's own variables, such as
  `CLAUDE_CONFIG_DIR` or `CODEX_HOME`), and registers the session with its harness process,
  the working directory's `origin` remote, and whether a person is at it
  (the harness has a terminal). `SessionEnd` hands the deregistration to
  a detached copy of itself and returns at once. A hook that only reports
  always exits 0 with nothing on stdout. It gives
  up after 1.5 s when the daemon is missing or not answering, and notes why
  in `hook.log` beside the socket.

- **`gruntas hook` runs the paste guards and places Claude Code's
  worktrees**, for the gruntas plugin below. `gruntas hook <harness> PreToolUse` refuses a bash call
  that posts a bare gruntas card link in a `gh pr|issue create|edit|comment`
  body, or uploads a file to a paste site, with the guard's message, in
  Claude Code and Codex; any other call gets no answer, so its permission
  prompt is the person's as before. A worktree made by hand is not refused
  there. `gruntas hook claude WorktreeCreate` makes the session's worktree
  with `gruntas worktrees add` and prints its path, so `gruntas worktrees`
  lists it; `WorktreeRemove` removes it with `gruntas worktrees remove`,
  which keeps one that has work in it. A worktree gruntas did not make is
  left where it is, and the hook notes it in `hook.log`.

- **Claude Code and Codex builds will count toward this machine's busy build
  slots.** When a plugin session's `PreToolUse` and `PostToolUse` (or
  `PostToolUseFailure`) hooks see a shell command on the heavy list start and
  end, the daemon adds it to the
  build slots in use that it announces for allocation, never past the total.
  The list is `builds.heavy` in config.json (default `cargo
  build|test|check|clippy`, `npm`/`pnpm`/`bun` test or build scripts, `go
  test|build`, `make`). It is only a statistic: counting never decides on,
  delays or rewrites a tool call. A command whose end never comes stops
  counting at the turn's end (`Stop`, a new `turnEnd` activity), at the
  session's end, or after 20 minutes. These hooks never start the daemon: with
  none running they count nothing.

- **The gruntas plugin for Claude Code and Codex.** `/plugin marketplace add
  gruntas/gruntas` and `/plugin install gruntas@gruntas` in Claude Code, or
  `codex plugin marketplace add gruntas/gruntas` and `codex plugin add
  gruntas@gruntas`, install one plugin from this repository. Its hooks run
  `gruntas hook` for each session's start and end, its bash calls, the end
  of each turn and (Claude Code) its worktrees, so every session registers
  with the gruntas daemon; it also brings the gruntas MCP server and skill.
  The hooks run the `gruntas` on your PATH. Without one they do nothing and
  the session's start says how to install it, except that Claude Code's
  worktrees, which the plugin hands to gruntas, fail with that line. Codex asks you to approve the
  hooks once, in `/hooks`. The release's full build, and so `npx -y
  @gruntas/mcp`, now ships the full `gruntas-mcp`, with session info and
  delegation; the lean archive keeps the publishing-only one.

- **`gruntas doctor` checks Claude Code's sandbox settings.** For
  `~/.claude` and each Claude Code account gruntas knows, it reads
  `settings.json` and warns when the sandbox block that keeps agents out of
  the gruntas home is missing or incomplete: the sandbox enabled,
  `failIfUnavailable`, `allowUnsandboxedCommands: false`, the home in
  `filesystem.denyRead` with no `allowRead` opening it again, and a
  `Read(//<home>/**)` deny rule. It prints the
  block to add and never edits the file.

- **The Claude Code plugin reports the account's usage windows.** A small
  mod in the plugin (`hooks/usage.ts`) reads the 5-hour and 7-day windows
  Claude Code already has, at session start (a resumed one's; a new
  session's come with its first response), whenever one moves and every
  5 minutes, and runs `gruntas hook claude usage` with them and the
  account's config home. The host daemon writes them into `usage.json`, the
  record rollover ranks accounts by: under the login gruntas last saw
  signed in there, else under the config home itself. Within one window a
  reading never lowers the one kept. Without
  `gruntas` on the PATH the mod does nothing.

- **`gruntas_session_info` in `gruntas-mcp`.** A Claude Code or Codex
  session that runs `gruntas-mcp` can ask what gruntas knows about it: the
  registration its plugin's `SessionStart` hook made (session id, harness,
  account, working directory, repository, transcript, attendance), found by
  the harness process that started the server. A session nobody registered
  is told so. With it, the full build's `gruntas-mcp` offers the publishing
  tools, `gruntas_session_info`, `gruntas_delegate`, `gruntas_collect` and
  `gruntas_machines`, and nothing else.

- **Sessions record whether anyone is at them, and steering commands say
  where they came from.** A new session's start record notes whether a
  person is attending it: `gruntas -p` without a terminal on its input, a
  session another device starts on a host (`gruntas sync new --host`) and a
  delegated task are unattended; everything else is attended. Commands that
  act on an existing session (a prompt, steer, interrupt, approval, model
  switch, take) can carry an origin (person or agent, the sending session,
  the device), and a command that starts a session on a host can name the
  session that sent it. All of it is optional on the wire, so older gruntas
  still read the new frames; the `steer` setting below is enforced on it.

- **A steered session sees who steered it.** A steer that carries an origin
  now reaches the session's engine (Claude Code, Codex) framed as `steer
  from <session> on <machine>, by an agent` or `steer from a person on
  <machine>`, so the model weighs it as input from elsewhere and not as the
  person's own words. Text in the steer cannot close that frame. The
  session log keeps the steer's raw text with the origin beside it; a steer
  with no origin (from an older gruntas) is delivered as before.

### Deprecated

- **`gruntas status` becomes the agent tree in the next release.** It will
  show what `gruntas agents` shows today. Scripts that check whether an
  account is ready should move to `gruntas providers list --check`, which
  gives the same output and exit codes. Until then `gruntas status` works as
  before and says so on stderr.

### Security

- **The threat model now covers agents in other harnesses.**
  `docs/security/threat-model.md` has a new section, "Agents in other
  harnesses", for Claude Code and Codex agents that run under gruntas: an
  agent can reach what you can, gruntas limits what its own tools let it do,
  reading is open to every agent, and steering another session is limited by
  the `steer` setting. It also lists the risks that remain and the hard
  boundary to use if gruntas ever runs other people's work.
- **A new `steer` setting limits how far an agent can steer your other
  sessions, and the host enforces it.** Steering is any command that acts on
  a session other than the caller's own: a prompt to an existing session, a
  steer, an interrupt, an approval, a model switch, and moving a session to
  another machine. `children` lets an agent steer only sessions it started;
  `attended` (the default, so a god agent works with no setup) lets an
  attended session steer any session and an unattended one only its own
  children; `any` lets every agent steer every session. Your own commands
  always pass. The host checks commands that arrive from other machines
  and from `gruntas sync attach`; a process on the same machine talking to
  the daemon directly is the same-user risk the threat model accepts. A host
  that refuses names the setting and says how to change
  it. `gruntas config set steer <children|attended|any>` asks for a yes on a
  terminal and refuses without one, so no agent can widen its own reach
  through gruntas; `gruntas config get steer` prints the value and whether it
  is the default or global. `gruntas sync attach` now counts as you only when
  its input is a terminal: a script or an agent's shell piping lines into it
  is an agent with no session, which only `any` lets steer (scripts that
  pipe into it are now refused by default; set `steer` to `any` to allow
  them). A session a
  delegated task or a host command starts now records the session that sent
  it as its steering parent without becoming a subagent: it still syncs, can
  switch models, and is budgeted on its own.

## [2026.11.0] - 2026-11-23

**krowk is now gruntas.** This is the first gruntas release, and versions are
now calendar versions (`YYYY.M.N`). A krowk install can't upgrade itself
into gruntas, so install it fresh:

- **Installer:** `curl -fsSL https://gruntas.com/install | bash`
- **npm:** `npm i -g @gruntas/cli` (the MCP server is `@gruntas/mcp`; the
  `@krowk/*` packages are retired)
- **Claude Code plugin:** `/plugin marketplace add gruntas/gruntas`, then
  `/plugin install gruntas@gruntas`; GitHub workflows use
  `uses: gruntas/gruntas@v0`

**What moved:** the command, its home (`~/.gruntas`, copied once from
`~/.krowk` on the first run), its environment variables (`GRUNTAS_*`), a
repository's `.gruntas/`, the packages, the MCP registry entry
(`io.github.gruntas/gruntas`), this repository (`gruntas/gruntas`) and the
hosts, now on gruntas.com (`api.gruntas.com`, `relay.gruntas.com`,
`app.gruntas.com`).

**What didn't:** your account, workspaces, API keys (`krowk_sk_…`), devices
and artifacts. Links on krowk.com redirect to the same page on gruntas.com.

**Until 2027-01-20:** `api.krowk.com` and `relay.krowk.com` keep serving, so
krowk installs not yet switched keep working until then. After that date
they may stop. Switch before it.

The details, and every breaking change, follow.

### Breaking change

- **krowk is now gruntas.** The command, its home, its environment
  variables, a repository's config, the packages and this repository
  (`gruntas/gruntas`) are renamed, with no fallback to the old names: there
  is no `krowk` command, and `KROWK_*`, `.krowk/` and (after a one-time
  copy) `~/.krowk` are no longer read.
  Your account, API keys (`krowk_sk_…`) and links on krowk.com (which
  redirect to gruntas.com) keep working. To switch:
  - **Install gruntas fresh.** A krowk binary cannot upgrade itself into
    gruntas. Release archives are `gruntas_<version>_<os>_<arch>` and
    `gruntas-lean_…`, holding `gruntas` and `gruntas-mcp`; npm packages are
    `@gruntas/cli` and `@gruntas/mcp` (MCP registry name
    `io.github.gruntas/gruntas`); releases come from `gruntas/gruntas`, and
    `gruntas upgrade` and the installer only accept ones its release
    workflow signed. The installer replaces the `krowk` skill it installed
    before with a `gruntas` one, leaving any `krowk` skill it did not write
    alone.
  - **Your files are copied once.** The first `gruntas` run copies all of
    `~/.krowk` into `~/.gruntas` once, and says so, so your login, sync
    identity, sessions and accounts carry over without signing in again
    (`krowk.db` becomes `gruntas.db`, and accounts point at their copies).
    A large `~/.krowk` takes as much space again. After that gruntas never
    reads `~/.krowk`, and it is left as it was for the old krowk. No copy
    is made when `GRUNTAS_HOME` is set.
  - **Move the always-on service.** It is now `gruntas-host.service`
    (macOS: `com.gruntas.host`): with always-on set, run
    `gruntas machines always-on on` to install it, and turn the old
    `krowk-host` one off with krowk, so the two don't run as the same
    machine. The host's runtime directory is `$XDG_RUNTIME_DIR/gruntas`, so
    stop a host daemon the old binary started before upgrading.
  - **Rename your environment variables.** Every `KROWK_*` variable is now
    `GRUNTAS_*` (`KROWK_TOKEN` is `GRUNTAS_TOKEN`, `KROWK_HOME` is
    `GRUNTAS_HOME`, and so on, the installer's and the Action's too): rename
    them in your shell profile and CI. Worktree setup commands get
    `GRUNTAS_PORT_BASE`, `GRUNTAS_PROJECT_ROOT` and
    `GRUNTAS_WORKTREE_PATH`, so update setup scripts that use the old names.
    JSON output that names a variable (`token_source`, the API URL's source)
    names the new one.
  - **Rename a repository's `.krowk/`** (`git mv .krowk .gruntas`):
    `.gruntas/config.json`, `agents/` and `no-sync` replace their `.krowk/`
    counterparts, which are no longer read or fenced. Worktrees move to
    `~/.local/share/gruntas/worktrees`, on `gruntas/<hex>` branches;
    worktrees made before stay where they are and are no longer listed,
    applied or removed by the CLI (`git worktree remove` clears them), and
    removed ones' snapshots are kept under `refs/gruntas/snapshots/`.
  - **Reinstall the Claude Code plugin** as `gruntas@gruntas`
    (`/plugin marketplace add gruntas/gruntas`, then
    `/plugin install gruntas@gruntas`), and change GitHub workflows to
    `uses: gruntas/gruntas@v0`.
  - **Agents see gruntas.** The MCP server is `gruntas`, its tools
    `gruntas_push`, `gruntas_list_artifacts`, `gruntas_get_artifact`,
    `gruntas_claim_artifact`, `gruntas_get_run` and `gruntas_verify_key`
    (and `gruntas_delegate`, `gruntas_collect` and `gruntas_machines` in the
    agent build); inside a session the bridge's tools are `mcp__gruntas__*`,
    so allow rules naming `mcp__krowk__*` need renaming. The plugin runs
    `npx -y @gruntas/mcp`, the skill is `gruntas`, the Gemini extension is
    named gruntas, and OSC 7501 reports `app=gruntas`. The manifests now
    document `GRUNTAS_TOKEN`, the variable the CLI actually reads. New
    sessions record their harness as `gruntas`; sessions stored as `krowk`
    read as the same harness, so `sessions --harness gruntas` lists both,
    and `sessions import --from gruntas` reads gruntas's own logs.
- **gruntas no longer runs models itself, and the SuperGrok sign-in is gone.**
  Every session now runs inside Claude Code or Codex, so `gruntas -p`, the host
  and delegation need a connected Claude Code or Codex account. API keys and
  gateways keep working: `gruntas connect` turns them into Claude Code or Codex
  accounts, and the key stays in gruntas's credentials. Signing in with
  SuperGrok is not carried over; connect a Claude Code or Codex account
  instead. A key that is only in your environment (`ANTHROPIC_API_KEY`,
  `OPENAI_API_KEY`) is no longer an account by itself: connect it once with
  `gruntas connect anthropic --method api-key` (or `openai`). Gone with
  gruntas's own agent: its tools and `subagent` tool, agent definitions read
  from `.gruntas/agents`, its reading of `AGENTS.md`, `CLAUDE.md` and
  `.cursor/rules`, and its running of hooks (Claude Code and Codex read and
  run their own); placing that `subagent` tool's subagents on another of
  your machines, new in 0.18.0 (Claude Code and Codex hand a task to the
  machine with room through gruntas-mcp's `gruntas_delegate`, as before);
  `--sandbox` with a profile, which only held gruntas's own tools, is refused;
  and `--client-id`, which only SuperGrok took. It is announced and removed
  in the same release.

### Changed

- **gruntas now runs on gruntas.com.** It talks to `api.gruntas.com` and
  syncs through `relay.gruntas.com` by default, and links, the installer,
  docs and the security contact (`security@gruntas.com`) point at
  gruntas.com. Your account, keys and devices are unchanged. Pointing
  `GRUNTAS_API_URL` at the old `https://api.krowk.com/v1` still counts as
  production and syncs through `relay.krowk.com`, and krowk.com links
  redirect to gruntas.com, so the bare-link guard for agents treats a bare
  `gruntas.com/a/…` or `krowk.com/a/…` link alike.

- **Versions are calendar versions now.** The release after `0.18.0` is
  `YYYY.M.0` for the month it ships (see the top of this file), so the
  number no longer says how big a change is; this file does, and a
  breaking change is announced a release ahead with its date. The update
  notice follows: a release in a newer month (or the jump from `0.x`) is
  mentioned once, a second release in the same month is not, and a
  security fix still is, daily. `uses: gruntas/gruntas@v0` follows every
  stable release, whatever its number.

- **The help text, the greeting and every message say gruntas.** Hints
  print `gruntas <command>`, `gruntas help` and `gruntas-mcp` describe
  themselves as gruntas, and no `krowk` binary is built any more.

- **Requests and run metadata say gruntas.** The user agent is
  `gruntas-cli/<version>`, and the client recorded on runs and artifacts
  is `gruntas-cli/<version>` or `gruntas-mcp/<version>`. What stored data
  and signatures depend on keeps its name: the `krowk.*` metadata fields,
  the `X-Krowk-*` signing headers, the `krowk_sk_` and `krowk_claim_`
  prefixes and the crypto labels. `gruntas mcp remove` of a server another
  file defines now fails as `not_gruntas` (was `not_krowks`).

- **API keys and gateways now run in Claude Code or Codex.** `gruntas connect`
  turns an Anthropic API key into a Claude Code account, and an
  Anthropic-compatible gateway (`--base-url`) into one that sends to it; an
  OpenAI, xAI, OpenRouter or OpenAI-compatible key becomes a Codex account
  on a model provider of its own, with that provider's default model, on the
  Responses API (Codex no longer accepts the chat wire API, so an
  OpenAI-compatible server must offer `/responses`, as recent Ollama and
  vLLM do; one such account already written on the chat wire API is moved
  to the Responses API the first time gruntas uses it, with one line). Each
  keeps the name it had (`anthropic`, `openai:work`), gets a directory of its
  own under `~/.gruntas/accounts`, and its key stays where it was: in gruntas's
  credentials file (pasted, `$VAR` or `!command`) or the variable it names,
  handed to Claude Code or Codex when it starts, never written into that
  directory. A key or gateway your `config.json` already defines is turned
  into one the first time gruntas uses it, with one line saying so; a default
  model naming it still works. SuperGrok can no longer be
  connected: `gruntas connect` says "gruntas no longer runs models directly;
  connect a Claude Code or Codex account."

- **Every session runs on a Claude Code or Codex account.** `gruntas -p`,
  sessions the host starts (`gruntas sessions new`) and a model switch go
  only to a Claude Code or Codex account: the one named, else the default,
  else the one that is ready. With none connected, or when `--model`,
  `defaultModel` or a resumed session names a provider gruntas no longer runs
  (an API key gruntas ran itself, SuperGrok), they stop with one line: "gruntas
  no longer runs models directly; connect a Claude Code or Codex account."
  (exit 3, `none_ready` or `removed_provider`). `gruntas status`, `providers
  list` and `doctor` list only those accounts, and `gruntas connect`, `login`,
  the first run's "Connect a model" step and the help no longer offer
  SuperGrok.

- **`gruntas connect` names a Codex account on an API key as one.** When it
  refused a name already taken, or listed accounts to pick from, a Codex
  account you wrote by hand on a key read "ChatGPT subscription"; it now
  reads "Codex, API key", as `gruntas status` already says.

- **A turn waiting on Claude Code or Codex no longer wakes gruntas up.** gruntas
  checked for steering ten times a second while a turn ran; it now waits for
  the steering itself, so a long silent turn costs no CPU, and steering is
  passed on the moment you send it rather than within a tenth of a second.

- **npm packages can be published without a stored token.** The release
  workflow publishes the `@gruntas/*` packages with npm's trusted publishing
  (the workflow's own GitHub identity) when no npm token is set, with
  provenance either way, and a release with neither now fails instead of
  skipping npm.

- **The MCP registry entry follows every release.** Each stable release now
  publishes `io.github.gruntas/gruntas` to the MCP registry once npm carries
  `@gruntas/mcp`, signing in as the release workflow (no stored token), so
  MCP clients that install from the registry get the new version without a
  manual step. A prerelease leaves the entry where it was.

## [0.18.0] - 2026-11-20

### Added

- **`krowk trust` grants, revokes and lists repo trust.** `krowk trust
  [<path>]` trusts the repository `<path>` (default: the current directory)
  is in, so `krowk -p`, the host and `sync take` may run its hooks and MCP
  servers; a krowk worktree is trusted as its main repository.
  `krowk trust --revoke [<path>]` takes the entry back, with the MCP servers
  it was trusted with, and `krowk trust --list` prints every trusted
  directory. All three work without a terminal, and with `--json` print
  `{"directories": [...]}` or `{"directory": ..., "trusted": ...}`. `/` and
  your home directory are still refused. Every refusal for an untrusted
  repository now names `krowk trust` as the fix instead of telling you to
  run krowk there on a terminal.

- **`krowk config set defaultMode` and `rollover`, and `krowk config get`.**
  `krowk config set defaultMode default|unhinged` chooses the permission
  mode new sessions start in, and `krowk config set rollover auto|offer|off`
  what happens when a session's instance hits a usage limit. Both always
  write the global `~/.krowk/config.json` (`defaultMode` as
  `permissions.defaultMode`), leave every other key alone, and refuse any
  other value naming the valid ones. `krowk config get <key>` prints the
  effective value of `workspace`, `defaultMode` or `rollover` and where it
  comes from (for `rollover`: `repo` when a trusted repository sets it,
  else `global`, else `default`). Until now only the terminal UI's settings
  screen could change the first two.

- **The README is three steps, and the installer says "Run krowk".** The README
  now opens with what krowk is, then the first machine and another machine;
  the Worktrees detail, the MCP sign-in walkthroughs, Development and the
  lean build moved to the website's docs, which the README links. The
  installer's closing list is headed "Run krowk" and names only the commands
  `krowk help` shows.

- **`krowk doctor` checks everything, and `krowk` names the top problem.**
  Beyond the store, prices and providers, doctor now checks that you are signed
  in, that this machine is registered for sync, that the always-on service is
  on, that this directory's repository is trusted, that you have a recovery kit
  (only flagged with fewer than two machines), and your plan against its
  machine limit. Each is one line with what is wrong and the command that fixes
  it (`✗ Always-on service off — krowk machines always-on on`), `--json` carries
  every check under `checks`, and doctor exits non-zero when a check failed
  (warnings do not count). A machine set to use krowk locally is not asked to
  sign in. The overview bare `krowk` prints ends with the single most
  important problem, if any (for now, that this machine is signed in but not
  registered for sync), and says nothing when all is well.

- **The first machine sets up in one flow from `krowk`.** On a terminal with
  no krowk account and nothing to run a model on, bare `krowk` asks in plain
  text before its overview: `Sign in to krowk` (`[Enter]` opens the browser,
  `[l]` uses krowk locally without an account). Signing in leaves this machine
  with a workspace key and registered for sync, with no further prompt, and
  "Connect a model" follows with `krowk connect`'s own pickers (a Claude,
  ChatGPT or SuperGrok subscription, an API key, or your own Claude Code or
  Codex login). Each step can be cancelled and picked up by running `krowk`
  again; "use locally" is not offered a second time, and `krowk login` on a
  terminal runs the sign-in step, the next `krowk` going on from there. An
  account that already has machines is not given a device list of its own:
  this machine is added to them with a code (below). Nothing changes without
  a terminal, and once the machine is set up `krowk` prints only the
  overview.

- **The first machine offers to stay available, then the recovery kit.** After
  the model step, "Keep this machine available while you're away? It syncs your
  sessions and takes work from your other machines." installs the always-on host
  service on yes (what `krowk host enable` does). It defaults to yes on a desktop
  and no on a laptop, a laptop being a machine with a battery (a `BAT*` entry on
  Linux, a power source on macOS, the system power status on Windows). Then the
  recovery kit is offered once with what it is for: 12 words that stand in for a
  device of yours, the only way back in if every device is lost or stolen.
  `[Enter]` says they are saved, `[s]` puts it off. While you have fewer than two
  machines (a phone does not count) and no kit, `krowk machines` and the
  overview bare `krowk` prints say "One machine, no recovery kit: losing it
  loses your sessions. krowk machines recovery."; with two machines the reminder
  stops.

- **A new machine can ask your other machines for a pairing.** Once signed in
  to an account that already has devices, a machine that is not on the list can
  record a request with its proposed name and OS. It opens nothing and carries
  no keys. Your hosts hear of it within one presence refresh, and it lapses
  after ten minutes; a second machine asking meanwhile waits its turn.

- **Joining another machine is signing in there and typing one code.** On the
  new machine, `krowk` (signing in to an account that already has machines) or
  `krowk sync join` asks your other machines for a pairing and
  says `Type the code shown on your other machine: ____-____`. Whichever of
  your machines runs the host opens the pairing on its own (only one does) and
  shows `A new machine signed in to your account. Its code: K7QF-9M3X` in
  `krowk machines`; once the code is typed there, `krowk machines` asks `Add 'B' (Linux) to your devices? [Y/n]`, showing the new
  machine's name and OS only after the code's checks, as `krowk devices add`
  does. Nothing about who may add a machine changed: an existing machine
  opens the pairing, a wrong code ends it, and a yes needs a person at a
  terminal. With none of your machines online the new one says so and points
  to `krowk machines add`. A pairing opened by hand with `krowk devices add`
  still works.

- **`krowk sessions` works with the sessions on all your machines.** It lists
  this machine's sessions, then the ones on your other machines that you can
  open, each with the machine it runs on (as data too: `machine`,
  `this_machine`). `krowk sessions attach <id>` follows one, `krowk sessions
  take <id>` moves a live one here, and `krowk sessions new --on <machine>
  --cwd <dir> "prompt"` starts one on another machine. The `krowk sync
  sessions|attach|take|new` forms and `krowk sessions sync` work as before and
  are no longer listed in the help (`krowk help --all` still has them).

- **Manage your machines in one place: `krowk machines add`, `remove`,
  `always-on` and `recovery`.** `add` shows the code that adds a machine that
  can't sign in, `remove NAME` takes a machine off and rotates
  your key, `always-on on|off` keeps this machine running as a service so it
  syncs and takes work while you're away, and `recovery` says whether you have
  a recovery kit (`recovery new`, `check` and `discard-old` make, test and tidy
  it). Each does what `krowk devices add`, `devices remove`, `host enable|disable`
  and `sync recovery` do, and those still work; `krowk devices` is hidden from
  `krowk help` and listed by `krowk help --all`. Error messages and fixes now
  name the new commands.

- **Claude Code and Codex can hand a task to the machine with room.** With
  krowk-mcp added and sync set up, `krowk_delegate` takes a task (and an
  optional `host` and `model`), returns a task id at once and runs it on this
  machine unless it is busy, otherwise on another of yours, from your working
  tree's exact state. `krowk_collect` waits for it (five minutes at most,
  then says it is still running, and you collect again) and returns the
  summary, what was applied to the working tree the server runs in or kept,
  the approvals it was denied, its usage and the machine; the changes land
  when the task finishes.
  `krowk_machines` lists your machines as `krowk machines --json` does.
  Tasks live in the krowk-mcp process, so a restart forgets them (the child
  keeps running on its machine, and its work stays in that machine's
  worktree).

- **krowk's own agent starts a subagent on the machine with room.** With
  sync set up, a subagent stays on this machine unless it is busy (every
  build or agent slot in use, load at the core count, or under 2 GiB free);
  then it runs on another of your machines that has a clone of the
  repository and a ready account, and its changes land in your working tree
  as a local worktree subagent's do. The stream says where and why
  (`Running on desktop: this machine is busy (3 of 3 build slots in use).`).
  The `subagent` tool takes an optional `host` (a machine's name, `any`,
  `any:macos`, `any:linux` or `any:windows`) and `model` (a model or an
  account such as `claude:work`). A machine that refuses, or does not answer
  in 30 seconds, is skipped once; one that drops mid-task fails the call
  naming it. An agent with a tool allowlist always runs here.

- **A machine runs a task another of your machines hands it.** In a
  repository you have trusted there and that matches the task's origin, the
  host starts a fresh worktree at the sender's exact state and runs the task
  as one turn of a session you can follow and steer from any device. It is
  refused, with what to fix, when it does not take work from your other
  machines, has no clone, has no ready account for the model, has no free
  agent slot, or is over your machine limit. The session runs in the machine's
  own permission mode, or a stricter one when asked, and an approval it would
  ask for is denied and kept for the summary.

- **Each machine tells your others how much room it has.** A machine that
  syncs now announces its cores, load, free memory, the build and agent slots
  in use, and the repositories it offers (by origin, with no credentials),
  so a task can later be placed where there is room. A machine can opt out
  of taking tasks with `sync.accept: false`.

- **A task's changes come back as a sealed result.** When the task's one turn
  ends, the machine that ran it packs what the child changed, committed or
  not, new files included, stores it encrypted for you under that session,
  names it in the session's log with the approvals it had to deny, and
  removes the task's worktree. A child that changed nothing records an empty
  result.

- **A joined machine takes work from your other machines, and you can turn
  that off.** `krowk sync join` now ends by offering the always-on host
  service (yes by default; a laptop joined only to follow can decline) and
  saying the machine takes work in trusted repositories. `krowk machines
  accept off` stops this machine taking tasks another of your machines hands
  it, and `accept on` restores it. Sessions you start here are not affected.

- **`krowk whoami` shows the workspace's plan.** A `Plan` line reads Free,
  Pro or Business; owners and admins of a paid plan also see when it renews
  or, once cancelled, when it ends (`Pro · renews 19 Dec 2026`). `--json`
  carries `plan`, `can_manage_billing`, `plan_renews_at` and `plan_ends_at`.
  A registry that does not send the plan yet shows no line, as before.

- **`krowk billing` buys or manages the workspace's plan.** On Free it opens
  the dashboard's plan chooser; on Pro or Business it opens the subscription
  page, where an owner or admin changes plan, cancels or gets invoices. A
  member is told which owners and admins to ask, and it exits 4. With no
  browser (SSH, CI, `--no-browser`) it prints the page; `--json` gives `url`,
  or the refusal with `billing_contacts`. `krowk upgrade` still updates krowk
  itself.

- **`krowk -p` asks whether to trust a repository in plain text.** On a
  terminal, in a repository nobody trusted, it lists what would run there
  (hooks, MCP servers) and asks `Trust <repo>? [y/N]`; `y` remembers the
  repository and runs the prompt, anything else refuses as before. Without a
  terminal nothing is asked: it refuses, or `--trust` runs it once. The
  question is no longer a full-screen card answered with one key, so it needs
  Enter.

### Security

- **Trusting a repository now fingerprints every file that can run code.**
  Before, only `.mcp.json` was watched, so a `git pull` that changed a Claude
  hook, a command, an agent or Codex's config ran under the old yes. Now the
  record also covers Claude's project settings, hook scripts, commands, agents
  and skills (including those in subdirectories), krowk's agent definitions and
  `.krowk/config.json`, and everything under `.codex`; when any
  of them is added or changed, krowk asks again and names the file.
  `.claude/settings.local.json` is not in git and never asks. Repositories you
  trusted before upgrade without a question for files that have not changed
  since you trusted them, and are asked about the ones that have.

### Changed

- **`krowk help` is one short screen.** It shows a Start header (`krowk`,
  `krowk -p`, `krowk -p --resume`) and four groups: Accounts (`login`,
  `connect`, `disconnect`, `whoami`, `billing`), Work (`sessions`, `machines`,
  `worktrees`, `mcp`, `trust`), Publish (`push`) and Health (`status`, `doctor`,
  `upgrade`, `config`). The duplicates and low-level commands (`auth`, `runs`,
  `artifacts`, `claim`, `providers`, `workspaces`, `host`, `hosts`, `devices`,
  `sync`, `relay`, `pricing`, `logout`) are hidden from it, not removed: they
  run as before, so scripts and the GitHub Action are unaffected. `krowk help
  --all` lists every command, hidden ones included, and `krowk help --json`
  marks each command `hidden` or not.

- **A removed machine can start over without moving files by hand.** `krowk
  sync join` on a machine whose keys were removed from your devices now asks
  `This machine was removed from your devices. Start it over as a new
  machine? [Y/n]`; yes renames its old device and signing key files aside
  (`…removed-<time>`, never deleted) and joins with new keys.

- **`krowk machines` shows which of your machines could take a task, and what
  stops the others.** One row per machine: online, load per core, free memory,
  build and agent slots in use, and whether it accepts tasks. In a clone, a
  second list says `ready` for each other machine, or the one fix: `krowk
  machines accept on`, `run: git clone <origin>` (never with a credential in
  it), or the account to sign in. `krowk hosts` is the same command now, and
  `--json` carries `machines` where it carried `hosts`, each with `capacity`,
  `repositories`, `accepting` and `here`. Errors that pointed at `krowk hosts`
  point at `krowk machines`.

- **On Free, `krowk sessions archive` keeps the session on this machine.**
  Free's synced history expires after 7 days, so an archived session's
  encrypted copy was soon its only one, then gone. On Free, archiving now
  still writes that copy but keeps the session's log here too, takes the
  session out of `krowk sessions`, and says once: `On Free, archived sessions
  stay on this machine; the synced copy expires after 7 days.`
  `krowk sessions restore <id>`, or opening the session, brings it back from
  this machine without the registry. Paid plans archive as before.

- **A sync refused for needing a paid plan points at `krowk billing`**
  instead of the dashboard's address.

- **A machine over your plan's machine limit stays a viewer instead of
  stopping sync.** When the registry refuses this machine because the plan's
  machines are already running sessions, krowk no longer pauses all sync for
  an hour. The machine doesn't host, still follows your other sessions, and
  says once why: `Free syncs sessions from two machines, and this would be a
  third (mbp, desktop). You can still follow from here, or run krowk billing
  to upgrade.` Moving a session to such a machine with `krowk sync take`
  leaves it where it runs: `Can't move this session to <name>: …`. `--json`
  carries the `sync_machine_limit` code, and for `krowk sync host` the plan,
  the limit and the machines.

- **A synced session whose oldest history expired still opens.** Free keeps
  a session's history for 7 days. When the start of its log is gone, a
  device attaching reads from the oldest part the registry still holds,
  checked as strictly as before, and the viewer says once `Older history
  expired (Free keeps 7 days).`; a host taking the session up again writes
  on after it. Any other gap in a log is still refused as tampering.

### Fixed

- **An image pasted again in a long synced session no longer disappears
  early.** On Free a session's images are kept 7 days from when they were
  stored, and the host stored each image only the first time. Pasting the
  same image again days later now renews its 7 days (or stores it again if
  it had already expired), so other devices can show it for about as long as
  the new message that uses it.

### Removed

- **The terminal UI, the iPhone app and the FFI bindings.** Krowk is now
  the command line, the host daemon and the agent engines, for agents
  running in other harnesses; it has no interface of its own. The terminal
  UI (`krowk-tui`), the iPhone app (`apps/ios`) and its UniFFI bindings
  (`krowk-ffi`) moved, frozen and unmaintained, to the archived
  [krowkcom/krowk-apps](https://github.com/krowkcom/krowk-apps) repository,
  whose head, `bd7f891b945831c61d42550f812b9b325e4b703c`, is this
  repository's last commit before the cut and builds today's krowk with the
  TUI. Nothing a person did through them is lost: `krowk trust`,
  `krowk config set defaultMode` and `rollover`, `krowk -p` and
  `krowk sync attach` replace the trust card, the settings screen and
  following a session.

- **What went with the terminal UI.** Bare `krowk` no longer opens a
  full-screen agent: on a terminal it prints the same overview it prints
  piped, and `krowk -p` is how to run the agent. The flags that opened the
  TUI (`--model`, `--permission-mode`, `--toolset`, `--effort`, `--resume`,
  `--worktree`, `--max-usd`, `--max-tokens`), given with no command and
  without `-p`, now fail with a hint to use `-p`; `krowk sync new --model`,
  `krowk sessions --worktree` and `krowk sessions budget --max-usd` are
  unchanged. `KROWK_TUI_HOST` is gone, and `tui.*` keys in config files are
  ignored. `krowk sync attach` and `krowk --resume <synced-id>` on a
  terminal print stream-json, as they do without one, and take `/approve`,
  `/deny` and `/steer` on stdin. The `/mcp` view is `krowk mcp list`, and a server that needs sign-in says to run `krowk mcp login`.

- **The pairing QR and the other phone-only code.** `krowk devices add` no
  longer draws a QR code or prints "scan this with the krowk app on your
  iPhone"; it still prints the pairing code, and `krowk sync join` on the new
  machine takes it as before. Gone with it: the `krowk://pair` invite link,
  the registry client's push-token and session-notification calls, the sync
  host's notifications about approvals and finished turns, the phone's
  connection supervisor in `krowk-client`, and the stand-in registry's push
  and notification routes and its fleet test hooks. Nothing ever received a
  push, so nothing a person used changes.

- **The TUI's bench budgets and tmux in CI.** `make bench` no longer holds
  the six `tui.*` budgets or `session.replay_rss`, and CI no longer
  installs tmux or builds the iOS targets. The iOS and TestFlight workflows
  no longer exist, which ends their macOS minutes.

## [0.17.0] - 2026-11-10

### Added

- **`rollover` can be `off`, and is set per session, per repository and
  globally.** `rollover` decides what a turn that hits its instance's limit
  does: `auto` moves on, `offer` (the default) asks, and the new `off` fails
  the turn with no offer and no "continue on another instance" hint. krowk
  now reads it from `krowk -p --rollover <value>` first, then a trusted
  repository's `.krowk/config.json`, then `~/.krowk/config.json`. A resumed
  session keeps its value unless `--rollover` is given again. Until now
  `rollover` and `rolloverOrder` in `~/.krowk/config.json` were silently
  ignored, so every limit was offered; they are read now, and any other
  value is refused, naming the three.
  In the TUI, `/rollover` shows the value a session runs with and where it
  comes from (session, repo or global), `/rollover off` sets the session's,
  and a `/settings` row sets the global one, which the next turn uses
  without restarting krowk.

- **Rollover picks the account with the most usage left, and `auto` needs no
  `rolloverOrder`.** krowk saves each Claude login's last known usage per
  window, and each Claude Code instance's models, in `~/.krowk/usage.json`
  from every limits report a turn produces (instances on one account share a
  record). When a turn hits its limit, the session moves to the instance whose
  login has the most room in its fullest window, leaning towards the one whose
  window resets soonest when several are close. It skips an account with
  under 10% left or a limit in force, another instance on the same login,
  and an instance whose saved model list lacks the session's model; accounts
  krowk has no recent reading of come last. The model never changes. With no
  `rolloverOrder`, `auto` rolls over among every instance of the same kind;
  with one, among those it lists, in any position, the list breaking ties. A
  notice or offer now says what the target has left, as of when, and when it
  resets. An `instance/model` entry's model and an entry of another kind are
  ignored, and `krowk doctor` lists them instead of the config being refused.
  With `rollover` at `auto`, a session also moves between turns, before one
  dies at the hard limit: when a turn leaves its account with less than about
  two more such turns need (under max(2, twice the turn's use) points of its
  fullest window) and another account has at least 5 points more, the next
  turn starts there, with a notice (on stderr with `krowk -p`) and the move
  in the session log, so `--resume` continues on the new account. An account
  a session was just moved to ranks after the others for 5 minutes, so
  sessions crossing the line together do not all pile onto one account.
  With `offer`, the same moment brings the question after a turn that
  succeeded: "claude:work is running low (resets 14:00) — continue on
  claude:trip1 (41% left as of 12:10, resets 13:20)? [y/N]". `y` in the TUI
  and `/switch` in `krowk sync attach` move the session without sending the
  prompt again, since it was answered; an offer after a limit still sends it
  again. `krowk -p` shows the offer in its JSON result (`switchOffer`, with
  `early: true`) and a stderr hint with the `--resume ... --model` to
  continue on. Declining is just sending the next prompt on the same
  instance: no further early offer comes for that account in the session
  until its usage window resets. A hard-limit offer still comes.

### Changed

- **Claude Code's usage in every window shows below the limit.** Claude Code
  reports how much of each window (the five-hour and the weekly) is used on
  every turn, but krowk read only the one window the event named, and that
  without a percentage until you were limited. An instance's status line now
  shows the fuller window after any turn, and a limited turn still names the
  window that was rejected and when it resets.

### Security

- **The SQLite krowk compiles in is patched (RUSTSEC-2026-0459).** krowk's
  session store and importer bundle SQLite through `rusqlite`, and the
  bundled SQLite before 3.54.0 carries CVE-2026-119375. `rusqlite` 0.41
  bundles SQLite 3.54.1; nothing else changes.

## [0.16.2] - 2026-11-06

### Added

- **Agents can make a krowk worktree themselves: `krowk worktrees add`.**
  krowk refuses an agent's `git worktree add`, `EnterWorktree` and `Agent` with
  `isolation: "worktree"`, but on a Claude Code or Codex backend that left it
  no way to get a worktree mid-session. The new command makes one, readied as
  a `--worktree` session's is and listed by `krowk worktrees`, from your files
  as they are or at `--from <ref>`, and answers its path. A ref on neither your
  checkout nor origin's default branch skips `.worktreeinclude` and
  `worktrees.setup`, so someone else's code isn't run next to your secrets. The
  refusal now points to it. It stays until `krowk worktrees apply` or `remove`,
  and sits outside the session's working directory, so unless the session
  bypasses permissions, its commands there may ask for approval.

## [0.16.1] - 2026-11-02

### Added

- **krowk's MCP servers now work in Claude subscription sessions, through
  krowk's own tools.** On a Claude Code backend (`claude:` instances) the
  servers from `krowk mcp add`, Claude Code's files and a trusted `.mcp.json`,
  with their `krowk mcp login` sign-ins, were never reachable. The session
  now has `mcp_search` and `mcp_call` (the two tools the native engine
  uses) when it has at least one server: `Mcp(...)` rules, deny rules and
  asking apply to each call, and images in a result reach the model. Claude
  Code itself still loads only krowk's own tools. Codex sessions are
  unchanged.

## [0.16.0] - 2026-11-02

### Added

- **`krowk -p --image` and images in `krowk sync attach`.** `krowk -p
  --image a.png --image b.png "compare these"` sends each file with the
  prompt (up to 20), named `[Image #1]`, `[Image #2]` in it. Each is shrunk
  the way the TUI composer shrinks a paste (2000 px a side, JPEG if still
  over 2.75 MiB); a missing or non-image file refuses the run before any
  turn starts, naming the file. On a daemon each image goes ahead as its own
  `putImage`. In `krowk sync attach`, a typed line of dropped image paths is
  sent the same way (`Sending image 1 of 2…`), and a refused upload stops
  the prompt.
- **`/mcp` signs in and out of MCP servers.** `s` on a server that needs a
  sign-in completes the OAuth flow from the TUI: on your own machine krowk
  opens the page and finishes when the browser lands, with nothing to paste;
  against a host daemon (or over SSH) it shows the page and takes the
  address the browser lands on, which is never echoed. A sign-in left
  unanswered expires after ten minutes. `o` signs the server out, and its row
  goes back to needs sign-in. The sign-in runs on the host that holds the
  session's connections, so the tokens live where the calls are made
  (`mcpSignInStart`, `mcpSignInFinish` and `mcpSignOut` requests in protocol
  3). A server that turns out to need a sign-in is mentioned once per
  session: `<name> needs sign-in: run krowk mcp login <name> or open /mcp`.

- **The README now walks through MCP with Mobbin, and `krowk help mcp` shows
  it.** Two commands, `krowk mcp add mobbin https://api.mobbin.com/mcp` and
  `krowk mcp login mobbin`, then krowk's own agent searches Mobbin and sees the
  screens; the docs also cover `list`, `logout`, `remove` and the TUI's `/mcp`
  view. An end-to-end test now runs that whole path against Mobbin-shaped fakes.

- **Images an MCP server returns now reach the model.** A tool
  result's `image` blocks, and embedded resources with an `image/*` type and a
  blob, are kept in the session's `images/` and sent inside the `tool_result`
  beside its text (on OpenAI Responses, as `input_image` parts of the
  call's output; on Chat Completions, in a labelled `user` message right after
  the step's tool messages), so the model sees what Mobbin-style servers return. They
  keep the usual image limits (size, side, format, how many a call sends); one
  over a limit, or not a PNG, JPEG, GIF or WebP, becomes a text note saying
  why, and so does every image for a model that reads none.

- **A tool result can carry images.** The session log's tool-result item
  gains an optional `images` list of references into the session's `images/`
  directory (omitted when empty), so a resumed session replays them and a
  client that predates the field still reads the text. Nothing produces
  images yet; MCP image results build on this. The FFI mirror and the iOS
  transcript follow.

- **`/mcp` shows the session's MCP servers, live.** Each server is listed
  with where it is configured, whether it is connecting, connected, needs a
  sign-in or failed (and why), and how many tools it has; enter lists a
  server's tools with the first line of each description, and `r` starts a
  failed one again. The status refreshes while the view is open, and works
  the same on a session the host daemon runs. The client–host protocol is
  now version 3 (`mcpStatus` and `mcpReconnect` requests); against a host
  daemon on an older krowk the view says it needs a newer krowk there.

- **`krowk mcp add`, `remove` and `list` manage the MCP servers krowk's own
  agent uses.** `krowk mcp add mobbin https://api.mobbin.com/mcp` adds a
  remote server (`--header "Name: value"`, repeatable);
  `krowk mcp add files --env K=V -- npx -y some-server` adds a local one.
  Both write the `mcpServers` in krowk's `config.json`, and refuse a name
  already there unless you pass `--force`. `krowk mcp list` (`--json` too)
  shows every server krowk would load in this directory, from the repo's
  `.mcp.json`, Claude Code's files and `config.json`, with where it comes
  from, how it connects and whether it is signed in, without connecting to
  any; a `.mcp.json` server in a repo you have not trusted shows as
  untrusted. `krowk mcp remove` removes a server from `config.json` and its
  stored sign-in, and for a server configured elsewhere names the file to
  edit and changes nothing.

- **`krowk mcp login <name>` signs in to an MCP server that asks for
  OAuth.** Hosted servers such as Mobbin answer `401` and want a browser
  sign-in, which a static header cannot give. krowk follows the server's own
  metadata (on whatever host it names), registers itself as a public client,
  and signs in with PKCE; the browser answers a one-shot listener on
  `127.0.0.1`, or with `--no-browser` (the default over SSH) krowk prints the
  page and reads the address your browser lands on. Every endpoint must be
  https and the server's declared resource must match its URL. Tokens go in
  their own `mcp` section of the credentials file (`0600`), a sign-in that
  fails or is abandoned writes nothing, and `krowk mcp logout <name>` removes
  it.

- **krowk's agent now calls signed-in MCP servers with their tokens.** After
  `krowk mcp login mobbin`, `mcp_call` sends the stored bearer. A token
  within a minute of expiry, or one the server answers `401`, is refreshed
  once under the credentials file's lock (re-read first, so two krowks
  sharing a rotating refresh token both end with a valid one) and the call
  is retried. When there is no sign-in, or the refresh is refused, the
  server shows `needs sign-in` and the model gets
  ``mobbin needs sign-in: run `krowk mcp login mobbin` or open /mcp``
  instead of an opaque error; krowk never opens a browser mid-turn. Signing
  a server out closes its connection, and a sign-in removed by another krowk
  is noticed on the next call.

### Changed

- **MCP servers stay connected across a session's turns.** krowk's own
  agent used to start every stdio server and repeat every HTTP
  `initialize` on each prompt; now a session's servers are started once and
  reused by its later turns and its subagents. The configuration is still
  read every turn: a server you edit restarts alone, and one you remove,
  or whose repository is no longer trusted or whose `.mcp.json` changed
  underneath the trust check, is closed before the next model call.
  Connections close when the host drops an idle session and when it stops,
  ending HTTP sessions with `DELETE`.

- **MCP servers connect in the background, report their state and retry
  when they fail.** A session's servers start connecting when its first turn
  starts instead of at the first tool call, so a slow server no longer
  delays the model; a call to one still connecting waits for it. Each
  server is `connecting`, `connected`, `needs sign-in` (a hosted server that
  answered `401`) or `failed` with a reason, and the host can report that
  with its tool count. A failed server, or a local one whose process exited,
  fails fast and is started again by the next call that needs it after a
  minute, or at once when asked to reconnect. The `/mcp` view that shows
  this follows.

## [0.15.0] - 2026-11-01

### Added

- **`/detach` leaves a turn running in the host daemon.** Ctrl-D twice
  mid-turn still stops the turn before krowk exits, and now says so: the
  first press reads `Press Ctrl-D again to stop the turn and exit —
  /detach leaves it running`, and the way out says the turn was
  interrupted and its work so far is in the session. To leave a turn
  running on purpose, type `/detach`: krowk exits at once and prints the
  `krowk --resume` command that follows the turn again. It is refused
  while an approval or question waits, since nobody would be there to
  answer it. On a synced viewer the first Ctrl-D now says the turn keeps
  running on the host.
- **A synced session finds the direct path again when your network
  changes.** A terminal viewing a synced session now checks this
  machine's addresses every 2 seconds. When they change (another Wi-Fi,
  a VPN up or down), it races for the direct path at once instead of
  waiting out a backoff that can reach 5 minutes, as the iPhone app
  already did. Loopback and link-local addresses don't count, and it
  races at most once every 10 seconds. The check runs only while a
  session is being viewed, so an idle daemon does no extra work.

- **A moved session keeps its images.** When you move a synced session to
  another machine, that machine now fetches every image the earlier turns
  named before its first turn, so the model still sees them instead of
  being told the file is gone. If an image can't be fetched, the move
  fails with a message and nothing is moved. Images logged before krowk
  named them by hash can't be fetched and are labelled as they were.

- **Images reach remote and synced sessions, however many there are.**
  A prompt or steer with several screenshots used to carry them all in
  one message, and a remote daemon or a synced session refuses a message
  over 4 MiB, so two or three images failed the prompt. Each image now
  goes to the host ahead of the prompt as a `putImage` command of its
  own, and the prompt names it by its sha256. The status line reads
  `Sending image 2 of 3…` while they go, and an image that cannot be sent
  stops the prompt, leaves it in the composer and says why. A prompt
  naming an image the host holds nothing for is refused with `the host
  has no copy of image #N; send the prompt again`, and nothing is logged.
  Toward a host on an older protocol the images still go inline when the
  prompt fits one message, and otherwise it is refused before sending,
  saying to update krowk there or send fewer images. Protocol version 2;
  the FFI (API version 10) gains `putImage` and `ImageInput.sha256`, for
  the iPhone app.
- **The iPhone can attach images to a prompt.** Paste a screenshot into
  the message field, or tap the photo button beside it to pick up to
  20 photos (the camera is not offered). Each shows as a thumbnail above
  the field with a button to remove it. HEIC photos are converted, every
  image is scaled to at most 2000 px on its longest side, and one still
  over 2.75 MiB is saved as a JPEG; the re-encode also drops a photo's
  location data. Send puts the images to the host one after another
  (`Sending image 2 of 3…` under the field), then the prompt, whose text
  starts with `[Image #N]` for each. An image that fails to send leaves
  the message as you left it, with the reason; to a laptop that is offline
  the images wait, as they cannot be queued.

- **The iPhone shows the images in your prompts.** A prompt's bubble draws
  a thumbnail of each image the phone holds, in place of its
  `[Image #N]`, and a tap opens the image full screen. The bytes come from
  the session's own sealed copy in the registry, are kept in the app's
  caches folder and fetched again if the system clears it. Until they
  arrive the bubble keeps `[Image #N]`, with no error. The phone never
  loads an image from a URL.

- **A synced session's images reach your other devices.** When you paste
  an image into a synced session, its host now stores the image in the
  registry before the part of the log that names it. The image is sealed
  under the session key and named by a hash keyed under that key, so the
  registry learns only its size. Another of your devices can fetch it by
  the hash the log gives, and gets exactly that image or nothing. The app
  library adds `OpenedSession.image(sha256:)`, which returns an image's
  bytes or nothing yet (no version change). Local and remote-daemon
  sessions that aren't synced store nothing in the registry.

- **The iPhone app moves a session to another of your machines.** A
  session's navigation bar menu has **Move to…**, which lists your other
  online hosts and the directories each offers. Pick a host and a clone
  of the session's repository there. The bar reads `moving to <host>…` at
  once while the session carries on, then `moved to <host>`. That host
  runs `krowk sync take` itself, so its own checks (the instance by name
  and ready, a backend's repository trusted, the commit in the clone)
  refuse before anything moves. A refusal shows the host's sentence and
  the session stays where it was. Behind it is a new `take` host command,
  which any of your devices can send. The host answers `busy` while
  another take runs, and leaves the take hosting the session, its output
  in `~/.krowk/takes/<session>.log`. The app library adds
  `Account.takeSession`, `Account.cancelTake` and `TakeAnswer` (no
  version change).
- **The iPhone app connects before it draws, and says how old what it
  shows is.** At launch and each time it comes back to the foreground,
  before any screen appears, it starts reading the session list and
  reconnects the session you had open, so that session is often live by
  the time you tap it. A session with no host shows `last seen 12m ago`,
  never live, and so does every session when the phone is offline. Its
  transcript stays readable under a line saying the host is offline and
  when it was last seen, and a prompt you send is queued until the host
  is back. With no network at all, the list keeps the rows the phone
  cached and says it couldn't be read, and the bar says the relay can't
  be reached.
- **The iPhone app switches a session's model.** A session's navigation
  bar shows the model it runs on, `<instance>/<id>`. Tap it to see the
  host's ready instances and their models, each instance with its limit
  (one not ready is greyed with its fix). A pick reads `switching to
  <model>…` at once and settles once the host has switched; during a
  running turn that is when the turn ends. A refusal shows the host's
  sentence under the model, which stays as it was. With the host offline
  the picker offers nothing. A turn that hits its instance's limit shows
  `<from> is at its limit — continue on <to>?` over the composer. When
  the phone sent that turn's prompt, **Continue** switches and sends the
  prompt again there. The phone never switches the mode, toolset,
  effort or budget.
- **The iPhone app draws from its cache first.** At launch the session
  list shows the sessions the phone kept, each "last seen" and never
  live, before the registry answers; the fresh listing then replaces
  them. Opening a session draws the newest 200 events the phone kept at
  once and pages older ones in as you scroll up. The session is then read
  on from where its last read stopped, only the chunks written since, and
  followed live from the newest event the phone holds. An event the cache
  and the network both bring is drawn once. The sessions above and below
  the one you open are read ahead from the cache, so switching to them
  draws at once. No spinner shows over cached content; the connection bar
  says how the catch-up is going. The app library adds
  `Viewer.openResumed` and `encodeReadPlace` / `decodeReadPlace` (no
  version change).

- **The iPhone app starts a session on one of your machines.** Sessions'
  `+` opens "New session": your hosts as they announce themselves, online
  first (one offline is greyed with when it was last seen and can't be
  chosen), one of the directories the host offers, a model one of its
  instances has ready, with that instance's limit, and the first prompt.
  Start closes the sheet at once and a row reads `starting on <host>…` until
  the host answers; then the session's transcript opens, live. A host's
  refusal shows in the row, with **Edit and retry**. The phone offers no
  permission mode, budget, toolset or effort: the host's own settings apply.
  The app library gains `Account.listHosts`, `Account.startSession` and
  `newCommandId`.
- **The iPhone app moves a session onto a direct path.** Once on the
  relay it races the host's tailnet address, MagicDNS name and LAN
  address over Network.framework, as the terminal does, and moves onto
  the first that joins; the bar reads `live · direct over LAN` (or
  `Tailscale`), and back to `live · relay` if that path goes. The app
  asks for the local network permission the first time it tries a LAN
  address. A host's direct listener now accepts a join whose `Host`
  header has no port, as the phone's WebSocket sends it. The app
  library's viewer API is version 7 (`Race`, `race_join`, `race_lost`).

- **A synced session can be read on from where a device stopped.**
  krowk-client's `store::resume` and the app library's
  `Account.resumeSession` open a session from a kept read place
  (`OpenedSession.place()`) and read only the chunks written after it,
  rather than the whole log from its checkpoint. The chunks are held to the
  same chain. A chunk that does not follow the place, or an index older
  than it when the registry no longer holds the place's chunk, is refused
  as a rollback. The iPhone app does not keep a place
  yet.
- **`krowk sync new` starts a session on another of your machines.**
  `krowk sync new --host <name> --cwd <dir> [--model <instance>/<id>]
  "<prompt>"` asks that machine's host daemon to start the session, waits
  for its answer, then follows it as `krowk sync attach` does: the TUI on a
  terminal, else stream-json, or with `--json`. `--host` is the machine's
  name on your device list, in any case, or 8 or more characters of its
  device id. A machine that is offline, a directory it does not offer, or a
  model it has no ready instance for is refused at once, with the fix, and
  nothing is sent. With no `--model`, its first ready instance's first model
  runs. There is no `--permission-mode`: the host runs the session in its
  own default mode. The prompt seals to at most 16 KiB.
- **Another of your devices can start a session on a host.** A host's
  daemon now acts on a sealed start command delivered in its presence
  refresh: a new session in one of the repositories it announced, on a
  model it has ready, its first turn the prompt sent. A directory it does
  not offer, or a model it cannot run, is refused with the fix and starts
  nothing. The session runs in the host's own default permission mode for
  that directory, whatever the command asks, and automatic sync takes it
  up at its first turn, so your other devices list it within seconds. A
  command sent twice under one id starts one session. Nothing sends one
  yet: `krowk sync new` and the phone come next.
- **The registry can carry a sealed command to a host and its answer
  back.** One of your devices can send another a command sealed to it,
  under an id it makes up, so sending it again runs it once. The host
  receives it in its next presence refresh, within about 10 seconds, until
  it answers; only the sender reads the answer. A command lapses after 10
  minutes. The registry holds only the sealed bytes, who sent them to whom,
  and the times, and drops a device's commands when the device is revoked
  or removed. Nothing sends one yet.
- **`krowk hosts` shows every machine whose daemon is up, online or
  offline.** While sync is set up and automatic sync is on, the host daemon
  announces itself to your other devices every 10 seconds, sealed end to
  end, and takes the announcement down when it stops. `krowk hosts` now
  lists each machine that announced, even one that hosts no synced session
  or has no Tailscale: online, or when it was last seen, with its krowk
  version, its ready instances and their models, and the repositories you
  trusted there. `--json` gains `announced`, `lastSeen`, `version`,
  `instances`, `directories` and `unopened`.
- **The registry keeps each host's sealed announcement.** A host can now
  publish the announcement it seals to your devices, refresh it like a
  lease (10 to 120 seconds, 30 by default), and clear it going away; your
  devices list them, each marked online until it lapses by the registry's
  clock, and with when it was last seen. The registry holds only the
  sealed bytes and the times, and drops a device's announcement when the
  device is revoked or removed. Nothing publishes one yet.
- **krowk-client can seal a host's announcement to your devices.** The
  record a host will use to tell your other devices it is online, with its
  instances and their models, the directories it starts sessions in and the
  ids of its sessions, is sealed under your user key and bound to the device
  it is about. The registry sees only its length, padded to whole
  kilobytes. Nothing publishes one yet.
- **The iPhone app keeps your session list and recent transcripts on the
  phone.** As sessions sync, the app writes the index of every listed
  session, and the logged transcript of the 20 most recently updated, to
  an SQLite file in its container (`krowk-cache.sqlite`): readable only
  while the phone is unlocked, never in a backup, holding no key.
  Resetting a removed phone, signing out and reinstalling delete it. The
  app doesn't draw from it yet; a later change opens on it. krowk-ffi
  gains `encode_log_event`, a log event as its JSON text. Nothing changes
  for CLI users.
- **The iPhone app measures its own launch, return, tap and keystroke
  times.** Every build, the App Store's included, logs one line per
  measurement (`budget launch.cachedList 312.4 ms`) and a matching
  signpost interval: launch to the cached session list, foreground to
  caught up, Send to its bubble, and one keystroke in ten to its glyph.
  Anyone holding the phone can read them in Console.app or with
  `idevicesyslog -m "budget "`, without Xcode; `apps/ios/README.md` says
  how, and what each is held to. Nothing about your sessions is logged.
- **The iPhone app's size, memory and main-thread stalls are held in CI.**
  A pull request that grows the Release app or its executable past its
  ceiling, scrolls a 10,000-item session over its memory ceiling, or
  stalls the main thread for more than twice a stored baseline while a
  burst streams in fails the iOS workflow; the ceilings live in
  `apps/ios/budgets.json`, and raising one is a commit with a new
  measurement. Launch and latency are recorded on every run as a trend,
  not a gate. The new stall gate found one: an answer whose last words
  arrived in the same frame as its end was drawn again whole, a
  quarter-second freeze on the simulator; it now keeps the text it
  streamed. Nothing changes for CLI users.
- **An iPhone you remove from your devices says so, and can be reset.**
  After `krowk devices remove <iphone>` (or a list started over with
  `krowk sync init --start-over`), the app replaces its screens with "This
  iPhone was removed from your devices" (or "Your device list was started
  over"), stops every live session, and retries nothing. "Reset this
  iPhone" clears its push token, forgets every key it kept, including the
  Secure Enclave key that sealed them, and goes back to sign-in; pair it
  again from `krowk devices add`. Nothing is reset until you tap it. A
  phone still on your list now also picks up the newer key a removal
  rotates to, so sessions sealed after it keep opening. Right after
  pairing, the app reminds you of your recovery kit once, in the words the
  terminal uses. Nothing changes for CLI users.
- **Tapping a krowk notification on the iPhone opens what it is about.**
  "A turn finished" opens that session's transcript, followed live. "A
  session needs your approval" opens the session and, as soon as its host
  says what is waiting, puts up the approval sheet for the oldest request,
  with Face ID before a risky allow as before. If it was answered
  elsewhere or timed out meanwhile, the session says "Nothing is waiting
  for you here any more" instead; if the laptop is offline, it says so and
  when the session was last seen, and offers nothing to answer. This works
  from a cold start too. A notification never grants anything by itself:
  it only picks which of your sessions to open, and one that names
  anything else is ignored. With the app open, an alert for the session
  you are watching stays quiet. Nothing changes for CLI users.
- **The iPhone gets a session back by itself after the background and
  network changes.** When you come back to krowk, a session you had open
  checks its connection before the screen even shows: it rejoins at once
  if the link was lost, replaces it if you were away 10 seconds or more,
  and otherwise makes sure it still answers. Switching between Wi-Fi and
  cellular, or a VPN coming up, does the same check at once, and so does
  pulling down on Sessions. A link that keeps failing waits a little
  longer each time, up to 30 seconds, instead of retrying every second,
  and the bar says `reconnecting in 4s` while it waits. In the background
  a live link is kept but a lost one is not retried until you return, and
  a session that couldn't be opened because the network was down is opened
  again instead of stopping. Nothing you saw is shown twice, and nothing
  is missed. Nothing changes for CLI users.
- **The iPhone asks to send notifications once it is paired.** Right
  after the phone joins your devices, iOS asks "Allow krowk to send
  notifications?" — never at launch. Allowed, the phone registers for
  push with krowk's registry, signed by its own device key, so it can
  ring when a session needs an approval or finishes a turn even while it
  sits in your pocket. It keeps that registration current each time the
  app comes forward and when iOS changes its push token, sending nothing
  when nothing changed. Say no and the registration is dropped; turn
  notifications off later in Settings and it is dropped the next time you
  open krowk. The app keeps only a digest
  of what it registered, never the token, and never logs it. Nothing
  changes for CLI users.
- **Approve tool calls and answer questions from the iPhone.** When a
  turn asks before it runs something, the request now rises in a sheet
  over the session on your phone too: the tool, what it runs in
  monospace, why it asks, and its full input under "Show input". Allow
  once, Allow for this session (offered when the request has rules to
  remember, and listing them) or Deny; whichever device answers first
  decides, so a turn started from the phone no longer waits for you to
  get back to your laptop. Allowing anything but a read-only tool (`read`,
  `grep`, `glob`, and Claude Code's `Read`, `Grep`, `Glob`, `LS`) asks for
  Face ID (or the passcode) first, so an unlocked phone in someone else's
  hand can't run commands on your computer; Deny never asks. The phone
  never makes a rule for the whole project — that stays on the laptop.
  When the agent asks questions instead, the sheet shows each with its
  options and a box to write your own answer (hidden as you type, for a
  secret), with Answer and Decline. Several requests queue ("1 of 3");
  each takes one answer, even on a double tap or a flaky link. The call's
  line in the transcript reads `allowed — sending…` at once and `allowed`
  when your laptop takes it; if it refuses, the request comes back saying
  why. A request answered on another device goes away with a note saying
  so, and a turn's end takes its requests with it. Swipe the sheet away
  to read the transcript; a hand in the top bar brings it back. ⌘↵ allows
  once with a hardware keyboard. Nothing changes for CLI users.
- **Prompt, steer and stop from the iPhone.** An open session now has a
  message box under the transcript. When the session is idle, Send starts
  a turn; while a turn runs the button reads Steer and adds your message
  to it without stopping it, and Stop interrupts it, keeping what it
  wrote (the button reads `stopping…` at once, and the turn's line then
  says it was interrupted). What you send appears straight away as a
  bubble saying `sending…`, and is replaced by your prompt as your laptop
  logs it. If your laptop is offline, Send still works: the bubble reads
  `queued — sends when your laptop is back`, and the prompt is sent, in
  order and once, when it returns (Steer and Stop wait for it). A queued
  prompt survives leaving the session's screen, but not quitting the
  app. A prompt the laptop refuses shows why, with "Edit and resend". A
  dropped connection never runs a prompt twice. With a hardware keyboard,
  ⌘↵ sends and ⌘. stops; Return is a new line. The phone sends no model
  or mode: a prompt runs under the session's own settings. Nothing
  changes for CLI users.
- **The iPhone app follows a running turn live.** An open session now
  moves as your laptop works: a new prompt appears, the answer streams
  into its row word by word, a tool call shows `running…` as it starts
  and settles with `✓` or `✗` and its result, and the turn's closing line
  appears when it ends. While you're at the bottom the transcript keeps
  up; scroll up to read and it stays put, with a `↓ New` button that
  takes you back down (and keeps up again). If the relay drops part of
  the stream, the bar reads `catching up…` while the phone fetches what
  it missed from your laptop, and nothing is shown twice; if the laptop
  goes away mid-turn, the bar reads `host offline` and what was drawn
  stays. Updates are drawn once per screen refresh, up to 120 times a
  second on ProMotion iPhones, and an idle session costs nothing.
  Nothing changes for CLI users.
- **The iPhone app shows a session's transcript.** Tapping a session
  opens its turns, top to bottom and scrolled to the end: your prompts in
  bubbles on the right (an attached image shows as `[Image #1]`), the
  agent's answers in full, its reasoning as a "Thought" line you tap to
  read, each tool call on one line (`bash ls -la`, `read README.md`) with
  `✓` or `✗` and the first line of its result beneath, which a tap
  expands to the whole output (up to 64 KiB, then how many more bytes),
  and a thin line where each turn ended, saying so if it was interrupted
  or failed, and why. Whatever an agent wrote is treated as hostile:
  invisible control and text-direction characters are removed, no image
  is ever fetched, the app has no web view, and a link shows its real
  host beside it (`(example.com)`) and opens only after you tap it and
  confirm the whole address. Markdown isn't formatted yet. Nothing
  changes for CLI users.
- **The iPhone app follows a session live.** Opening a session now joins
  it through krowk's relay, and a bar under its title says how that
  stands: `connecting`, `live` once your laptop has welcomed the phone,
  `host offline` when no laptop is hosting it (the phone is read-only
  then, and waits for one to come back), `reconnecting` after the
  connection drops, which it rejoins a second later where it left off,
  or `can't reach the relay:` and why (`stopped:` and why, if it can't go
  on). Nothing changes for CLI users.
- **The iPhone app lists your sessions.** Once paired, the app opens on
  "Sessions": every synced session the phone can open, most recently
  written first, each with its title (or its directory's name when it has
  none) and either `● live on <laptop>`, while a host holds it, or `last
  seen 12m ago`. The list reads itself again every 20 seconds while it's
  on screen, whenever the app comes back to the front, and when you pull
  down. When it can't reach krowk, it keeps the last list and shows no
  session as live. Sessions the phone can't open are counted at the
  bottom ("2 sessions can't be opened on this iPhone.") and not shown.
  Tapping a session opens its transcript.
  Nothing changes for CLI users.
- **The iPhone app pairs with your laptop.** After signing in, the app
  says to run `krowk devices add` on your laptop, then scan its QR code
  with the phone's camera or type its code. It names the laptop it is
  pairing with, and your laptop asks whether to add the phone, now shown
  with its iOS version (for example `iOS 26.1`); answer Y there and the
  phone says "This iPhone is on your devices". From then on it opens
  without asking you to sign in or pair again. A wrong or used code ends that pairing on
  both sides and keeps nothing: run `krowk devices add` again for a new
  code. A QR code from another krowk account, or from a pairing that is no
  longer open, is refused before its code is used. Nothing changes for
  CLI users.
- **`krowk devices add` shows a QR code of the pairing code, for the
  iPhone app to scan.** It's drawn under the code, black on white so it
  reads on a dark or a light theme, and only on a terminal wide enough
  for it; piped, nothing changes. The code and the lines around it stay
  as they were, and typing the code still works.
- **Sessions sync by themselves.** On a machine with sync set up, every
  session that runs a turn in the host daemon (the TUI, `krowk -p
  --daemon`) is synced without `krowk sync host`: another machine lists it
  within seconds, and `krowk sync attach` follows it. To turn it off, set
  `"sync": {"auto": false}` in `~/.krowk/config.json`, or
  `KROWK_SYNC_AUTO=0` for the daemon. To keep one directory off sync, list
  it in `sync.exclude` or put a `.krowk/no-sync` file in it. `krowk sync
  status` now says whether auto-sync is on, whether the directory you're
  in is synced, and how many sessions the daemon is syncing. A session
  nobody has used for 10 minutes stops syncing until its next prompt on
  this machine (`sync.idleMinutes`; `0` keeps it synced while the daemon
  runs); until then other devices see it read-only. A directory opted
  out while its session syncs stops syncing at that session's next
  prompt. When the daemon restarts (`krowk upgrade`, `krowk host stop`, a
  crash), each session picks up syncing again at its next prompt, and a
  device following it carries on by itself; after a crash that can take
  up to a minute. A session you host by hand with `krowk sync host`
  stays yours: the daemon never takes it over. On a workspace without a
  paid plan the daemon stops trying for an hour. The daemon exits once
  nobody has used it for a while, so run `krowk host enable` to keep
  sessions synced on an always-on machine. A machine without sync set up
  behaves as before and makes no sync network call. `krowk sync host`
  still syncs one session by hand, including one in an opted-out
  directory.
- **A synced session tells your iPhone when it needs your approval or
  finishes a turn.** The machine hosting the session asks the registry to
  send your other devices a generic alert, once per approval and once per
  finished turn, with fixed text that carries nothing from the session. A
  turn that ended more than two minutes before it was synced rings
  nobody. If the registry can't send pushes, the host says so once and
  the session syncs as before. For now a turn you run at the host's own
  terminal, and an approval it asks there, rings your phone too.
- **The iPhone app signs in through the browser.** Its first screen says
  "Sign in to krowk" with one button, which opens krowk's approval page in
  a browser sheet that uses your existing krowk login, naming the phone by
  the name iOS gives apps ("iPhone"). Approve there and the sheet closes by itself. There is
  no password field in the app. The key it receives is kept in the
  Keychain only, never in a file or the app's settings. If you deny it or
  15 minutes pass, the screen says so and offers "Start again". A
  signed-in phone opens on "Signed in to <workspace>" until pairing
  comes. Nothing changes for CLI users.
- **The browser's approval page names the machine signing in, and the key
  it makes is named after it.** `krowk login`, and the sign-ins `krowk
  sync` and `krowk devices` ask for, used to show "Log in on this
  machine?" for every terminal. They now send the machine's name:
  `--name` where the command takes it, else `KROWK_DEVICE_NAME`, else the
  host name, as `krowk sync join` names it on your device list. Set `KROWK_DEVICE_NAME` to keep the host
  name from reaching the registry.
- **`/trust` takes back a no to the trust question.** If you answered `n`
  when krowk asked whether to trust a repository, the session used to
  stay untrusted until you restarted krowk: Claude Code and Codex
  wouldn't start, and a native session ignored the repository's hooks,
  allow rules and extra directories. Type `/trust` to trust it then and
  there. It's remembered like a yes, counts from the next prompt, and
  sends a prompt that was waiting on the question. The refusal now
  points to it.
- **Every session can start in a worktree of its own.** Set
  `"worktrees": { "default": true }` in your config, or in a trusted
  repository's `.krowk/config.json`, and each new session in a repository
  starts in a `krowk/<hex>` worktree, as `--worktree` does, on Claude, GPT,
  Grok, Claude Code or Codex alike. If the worktree can't be made, the
  session stops instead of running in your checkout. `--worktree=false`
  runs one in place. As with `--worktree`, the session runs in krowk's own
  process rather than the background host, so it ends with the terminal,
  and `/new` carries on in the same worktree.
- **Agents use krowk's worktrees and artifacts, not their own.** On every
  backend and in every mode, `git worktree add`, and Claude Code's
  `EnterWorktree` and `Agent` with `isolation: "worktree"`, are refused
  with a pointer to krowk's worktrees. `gh gist create` and uploads to a
  paste site (0x0.st, transfer.sh and the like) are refused with a
  pointer to `publish`. So an agent's work stays where `krowk worktrees`
  lists it, and its files stay in your workspace. You can still run these
  yourself.

### Changed

- **A synced session's status line says how it is connected.** Beside
  the host's name it now reads `direct over LAN`, `direct over
  Tailscale` or `relay` while the host is there, the same words the
  iPhone uses, and `dev` when krowk joined the relay's development env
  (a host in the other env is never met). On a narrow terminal the
  connection gives way first; the host's name and `dev` stay.
- **A host bridging many sessions no longer floods the relay when it
  comes back.** Each session's bridge used to retry the relay every second
  in lockstep, so a host with fifty synced sessions came back as one burst
  against the relay's caps on connections not yet joined. A retry now
  waits one to two seconds, drawn per session. The reference relay
  (`krowk relay serve`) writes one `evict` line to stderr for every
  waiting connection it lets go, naming the pool, the workspace and that
  pool's running count.
- **Catching up on a long session reads only its end.** A client that
  falls behind or reattaches during a turn used to make the daemon read
  the session's whole log for every page, and starting a turn read it
  once more just to count it. The daemon now notes where each of the
  turn's recent events starts in the log and reads from the client's
  place, so catching up costs the same whether the log is a hundred
  events or fifty thousand.

- **An image is capped at 2.75 MB, and named by its sha256.** One image
  can be at most 2.75 MiB in every session, local ones included, so that a
  session's images can later sync or move unchanged (it was about 3.75
  MB). The prompt composer shrinks a pasted or dropped image to fit, as
  before: 2000 px a side, then JPEG if a PNG is still too big. A host refuses a larger image with `image #N is <x> MB; the
  most one image may be is 2.75 MB`, and no turn starts. New images are
  saved in the session's `images/` folder as `<sha256>.<ext>`, and the
  same bytes are one file. The log's image reference gains a `sha256`
  field; sessions logged before keep their old file names and still
  resume with their images.

- **The host says which tailnet user the same-user check holds to.** With
  `KROWK_TAILSCALE_SAME_USER=1`, hosting prints
  `krowk: the same-user check admits only nodes of <login> (tailnet user <id>)`.
  One login can carry two tailnet user ids, and a device signed in under
  the other one is refused; the id on this line is how to tell. Nothing
  changes with the check off.
- **Closing the fullscreen TUI leaves the shell's screen as it was.** The
  conversation is no longer printed onto it on the way out, where it came
  out without the layout the TUI drew it in. The session is saved, and the
  one line krowk leaves says how to open it again:
  `resume this session with: krowk --resume <id>`. Inline mode is
  unchanged: its conversation is in the terminal's scrollback already.
- **The TUI's header sits a row below the top.** A new session's Krowk
  mark no longer starts on the first row: one blank row above it matches
  the padding on its left.
- **A synced session's viewer moves its place only once a batch is shown.**
  `krowk sync attach`, and the iPhone app, ack the relay only for batches
  whose lines have been handed to the screen, and a batch that arrives but
  does not parse now counts as a gap: its events are caught up from the
  host instead of being dropped. A duplicate event no longer moves the
  newest event held. krowk-client's viewer ends each frame that moved its
  place with a new `Saved` update. The app library exports it as
  `ViewerUpdate.saved` (FFI API version 6), with `encodeCursor` and
  `decodeCursor`. The iPhone app writes that place to its cache in the same
  write as the events it names. While a gap's catch-up is still out, the
  saved place reaches back to the event before the gap.

- **A synced session's model can be switched from another machine.** A
  prompt from another device now runs on the model it names, and
  `/model INSTANCE/ID` on `krowk sync attach --json`'s stdin switches the
  session's model. The
  host checks the model against its own instances and credentials, as it
  does a switch made at its terminal; one it can't run is refused with its
  fix line, and the session stays on its model. Mode, effort, toolset and
  budget are still the host's.
- **A rate-limit switch offer can be taken from another machine.** When a
  turn hits its instance's limit, `krowk sync attach --json` says on
  stderr which instance the host offers, and `/switch` takes it: the
  session switches there, then your prompt runs again if the limited
  turn was yours. The TUI attached to a synced session now takes the
  offer with `y`, as it does locally; before, its yes was refused.
- **The iPhone app can join a pairing that `krowk devices add` shows.**
  The phone runs the same joining steps as `krowk sync join`, by the code
  typed or scanned from the QR code, and the new device appears on the
  computer's prompt as an iOS device. Nothing changes for the CLI.
- **A closed terminal no longer leaves a synced session waiting on a
  question.** If you close krowk while it asks to approve a tool call, and
  nobody is attached from another device, the question is declined once
  it has been waiting five minutes and nobody has been attached for as
  long, instead of waiting for good. That includes a question a
  background agent asks after its turn ended. While krowk is still open,
  or someone is attached, the question waits for an answer as before.
- **krowk can now ask the registry to notify your other devices, and a
  device can register for push notifications.** Nothing calls this yet.
  Notifications from a host come in a later release. Nothing changes for
  CLI users.
- **The iPhone app's core can follow a session live.** The app's viewer
  screens come next. The phone joins the session through the relay with
  the same viewer the terminal runs: the handshake, the host's welcome,
  batches applied in order, gaps caught up, commands queued while no host
  is there and sent once one welcomes it. The app only opens the socket
  and keeps the time. Nothing changes for CLI users.
- **The iPhone app's core can list your synced sessions and open one.**
  The app's screens for them come next. Each session's record is checked
  against the device list the phone holds before its title is shown, and
  an opened session is read from its latest checkpoint, then whatever was
  written since. Sessions the phone can't open yet are counted, not shown.
  The session's keys and the phone's signing key never leave the core.
  Nothing changes for CLI users.
- **The terminal follows a synced session with the same code the iPhone
  app will.** `krowk sync attach`, `krowk sync take` and the TUI on a
  synced session now run krowk-client's viewer, the one the phone will
  link,
  with only the sockets, the registry calls and the race for a direct
  path left in the CLI. Nothing changes for you; the end-to-end sync
  tests now cover the phone's viewer too.
- **The protocol's types reach Swift.** The iPhone app will read the
  daemon's lines (log events, live deltas, approval requests, results)
  and build its commands as Swift enums and structs that UniFFI generates
  from krowk-client's own protocol types, with JSON only at the edges. A
  protocol change no longer builds until the app's copy of the types
  follows it. Nothing changes for CLI users.
- **krowk-client runs the new device's side of pairing.** Nothing
  changes for you: `krowk sync join` sends the same steps, waits as long
  and fails with the same messages. The sequence and its rules (a code is
  tried once, nothing is retried, keys kept by a join that didn't finish
  are forgotten) moved from the CLI into krowk-client, so the iPhone app
  will join the same way and supply only the network.
- **The iPhone app keeps its keys in the Keychain, sealed by the Secure
  Enclave.** Each key krowk keeps on the phone, and its krowk API key, is
  a Keychain item that opens only while the phone is unlocked, never syncs
  to iCloud and never moves to another device. It is sealed to a key that
  can't leave this iPhone's Secure Enclave. Nothing is written to a file in
  the app. Reinstalling the app starts with no keys. An iPhone with no
  Secure Enclave keeps no keys, and the app says so. Nothing changes for
  CLI users.
- **The iPhone app's project is in `apps/ios`.** It is a UIKit shell that
  shows the protocol version it reads from the Rust core. On a Mac,
  XcodeGen generates its Xcode project; on Linux, xtool builds the same
  sources. Nothing changes for CLI users.
- **krowk-client declares what a synced session's devices send each
  other.** Nothing changes for you: the frames, answers, welcome and
  batches a host and its viewers exchange, and the sealed index and chunks
  kept at rest, are the same JSON byte for byte. Their types moved from
  the harness into krowk-client, so the iPhone app will read them without
  a copy of its own.
- **krowk-client reads a synced session back.** Nothing changes for you:
  attaching to a session, catching up with it, and opening its key and
  index read the same chunks, check them the same way and fetch them
  just as fast. That reader moved from the harness into krowk-client, so
  the iPhone app will list and open a session without decrypting it in
  code of its own. Writing the log stays in the harness.
- **krowk-client decides what a viewer of a synced session shows.**
  Nothing changes for you: `krowk sync attach` and the TUI show the same
  lines, each logged event and each waiting approval once, ack the relay
  as often and try a direct path on the same schedule. How a stream batch
  is applied, how events are deduped, the ack, the catch-ups a gap asks
  for and the direct-path timings moved from the harness into
  krowk-client, so the iPhone app will show a session the same way. The
  live connection stays in the harness.
- **krowk-client joins the relay.** Nothing changes for you: `krowk sync`
  dials the same URL, signs the relay's challenge over the same origin
  and sends the same join, and a refusal reads as before. The handshake
  moved from the harness into krowk-client as a state machine with no
  socket of its own, so the iPhone app will join the relay with the same
  code. The connection, TLS and the 10-second waits stay in the harness.
- **krowk-client can follow a synced session on its own rules.** Nothing
  changes for you yet: `krowk sync attach` still runs its own loop. The
  rules for following a session live (joining the relay, holding batches
  until the host's welcome, reading the log up to the head it names,
  acking, catching up on gaps, sending queued prompts at the welcome, the
  heartbeat and one screen update a frame) now also exist in
  krowk-client as a state machine you feed the bytes that arrived and the
  time. It has no socket, thread or clock of its own, so the iPhone app
  will follow a session with the same rules, using its own connection.
- **The iPhone app's Rust core builds with `make ios-core`.** It makes a
  static, arm64-only XCFramework of krowk-ffi for device and simulator,
  with the release build's size settings, and a local Swift package,
  `apps/ios/KrowkCore`, around it. It runs on a Mac with Xcode, or on
  Linux with the [omarchy-apple-dev](https://github.com/joshuaswarren/omarchy-apple-dev)
  toolchain and an iOS SDK. `make check` doesn't build it, and the CLI is
  unaffected.
- **The iPhone app can sign in to krowk and keep its keys in the
  Keychain.** krowk-ffi now exports a browser sign-in that polls by the
  terminal's rules and names the phone on the approval page, an account
  that makes the device's keys on first use and signs registry calls as
  that device, and a storage interface the app implements over the
  Keychain under krowk's file names. No export hands a private key to
  Swift. The CLI links none of it.
- **krowk-client checks what a new device receives when it pairs.**
  Nothing changes for you: `krowk sync join` refuses the same replies as
  before. The check that the device list adds exactly the new machine,
  signed by the device that paired it, moved from the CLI into
  krowk-client, so the iPhone app will run the same check instead of
  writing its own.
- **krowk-client's key errors name a key, not always a file.** The
  terminal's messages are unchanged and still give each key file's full
  path to move aside. A keystore with no files, like the iPhone's
  Keychain later, names the key instead of a path that doesn't exist.
- **krowk-client can keep a device's keys somewhere other than files.**
  Nothing moves for you: the terminal keeps them in the same files in
  krowk's home, `0600`, with the same contents. The rules that keep them
  safe stay in Rust, behind a storage seam, so the iPhone app can keep the
  keys in its Keychain later without writing those rules again.
- **krowk-ffi's API is frozen in a file.** What the iPhone app compiles
  against is written down in `crates/krowk-ffi/public-api.txt`, rendered
  from the Rust source, and a test fails when the two differ, so a
  renamed or removed export shows in the Rust change's own diff. Removing
  or changing an existing export needs a bump of `FFI_API_VERSION`, which
  the app can read at run time through `ffi_api_version()`; adding one
  does not.
- **krowk-client has Swift bindings.** A new crate, krowk-ffi, exports it
  through UniFFI for the iPhone app, starting with the protocol version
  and pairing-code parsing; a test generates the Swift from the Rust on
  every `make check`. The CLI links none of it and its builds are
  unchanged.
- **The threat model and crypto design are public.** They are in
  [`docs/security/`](docs/security/), and `SECURITY.md` links them. Until
  now they lived in krowk's private design repository, so a reader could
  not check what the encryption claims to protect, from whom, or which
  risks krowk accepts.
- **The published threat model and crypto design are current again.**
  [`docs/security/`](docs/security/) is republished from the design
  repository. It now covers push notifications, host announcements and
  the `take` host command, the pairing invite and what reaches the device
  list when a pairing ends unconfirmed, the key-storage seam, and on the
  iPhone the Keychain, Face ID before an allow, how agent output is drawn
  and the zeroization gaps the FFI adds. `scripts/publish_security_docs.sh`
  now makes the copy, so the next one is made the same way.

### Fixed

- **A first prompt survives a dropped connection to the host daemon
  (ticket 162).** If the connection went after the daemon took a prompt
  that starts a new session but before its first line came back, krowk
  used to report `host_gone` while the turn ran on unseen. The client now
  tags such a prompt with an id of its own, and on the next connection
  asks the daemon for the session that prompt started, then follows it
  from the start to its result. The prompt is never sent twice. A daemon
  from before this change still answers `host_gone`, as before. The
  protocol gains an optional `clientRef` on `execute` and `attach`; the
  protocol version is unchanged.

- **`/connect` no longer stalls the host daemon's other sessions on a
  slow disk (ticket 154).** The daemon's `reload`, which re-reads
  config.json and the credentials after `/connect`, used to do that
  read on the thread that streams every session. It now reads off that
  thread, one read at a time, and answers once what it read is applied.
  Reloads sent while one is read share the next read, each still
  applying its own sign-out or rename, so the last one sent always wins
  and a flood of them cannot hold anything up for long. A command sent
  right after a reload, before it is answered (as the TUI sends a
  prompt), still runs on what the reload read: the daemon holds it
  until the reload has settled. Tests now also check
  that a resumed turn sends its prompt to the provider only once, and
  the four-session load test measures the daemon's lateness until all
  four sessions end, not only the first.
- **`/sessions` follows a session another client started after the TUI
  opened.** With sessions in the host daemon, picking one that another
  terminal began while this TUI was open used to only replay it, as though
  it had ended. The TUI now asks the daemon whether it is running and
  follows the turn live to its end. A session that has ended is still only
  replayed.
- **A slow certificate check no longer stalls the host daemon.** Each
  turn opens a new connection to the provider, and checking its TLS
  certificate is a blocking call (on macOS, the system trust service). The
  daemon made it on the one thread every session streams on, so a slow
  check held up every other session's output and heartbeats. The daemon
  now makes connections on a separate thread. `krowk -p` is unchanged.

- **The iPhone app closes three gaps left by earlier tickets (ticket
  145).** An approval request answered on another device while the
  phone was disconnected now leaves the approval sheet when the phone
  reconnects. It used to stay there until you answered it and were
  refused. The host's welcome on rejoining lists the requests still
  waiting, and the viewer core now reports each one it showed that is
  missing (`ApprovalGone` in krowk-ffi, FFI_API_VERSION 8). `krowk sync
  attach` prints it as a `sync.approvalGone` line, and the TUI drops the
  request too. `catching up…` now clears as soon as the host answers,
  not after a 5 s timer. The core used to report a catch-up only when
  it brought new events, and now reports every catch-up it asked for.
  An expanded "Thought" that finishes while it streams keeps the text
  already on screen instead of drawing it all again. A finished answer
  whose text a later catch-up changes is redrawn; before, it kept
  showing the old text.
- **`make bench` measures on a machine with Claude Code or Codex
  installed.** The measured krowk inherited your `PATH`, so it found
  `claude` and `codex` there, had three instances able to run a model,
  and `krowk -p` refused to pick one: the engine, turn, token and redraw
  rows failed with nothing measured. Each directory holding them is now
  stood in for by one with everything else it holds, so the bench's own
  API stand-in is the only instance, and `git` and the rest are still
  found.
- **`make bench`'s `session.replay_rss` row no longer fails now and
  then.** It looked for the turn's answer in the bytes the TUI wrote,
  but the TUI redraws only the cells that changed, so the answer could
  arrive in two pieces with a cursor move between them. It failed with
  "the next turn never answered" although the answer was on screen. The
  row now reads the screen.
- **The daemon's `status` says a session is running whenever a prompt to
  it would be refused as busy.** `sessions[].running` was true only from
  `turn.started` to `turn.completed`. It was false while a turn set up,
  and after it completed until it let go of the session, though a prompt
  then got `session_busy`. It now holds from the moment a prompt is
  accepted until its turn lets go, and while a backend runs the session
  as an agent. Its readers now count those windows too: `krowk host
  status`, the TUI's "still running here" note and a handover's wait. The
  schema's description of the field says so.
- **The daemon test `r_lag_4_a_done_held_while_behind…` no longer fails
  now and then.** It wasn't the catching up: under load the test sent
  its second prompt before the first turn had started, because the
  daemon's `status` reports a session running only from `turn.started`
  to `turn.completed`, not for the whole command. That prompt was
  refused as busy, so there was no second turn to wait for. The test
  now waits for an attach to say the first turn's command is over.
  krowk itself is unchanged.
- **The iPhone app says when krowk's registry can't be reached.** With
  the network down, the session list's footer read "Your sessions
  couldn't be listed." It now reads "krowk's registry couldn't be
  reached.", as the app's other screens do. A session whose log can't be
  read for the same reason now says the relay can't be reached and tries
  again, rather than stopping. The app library's `Account.listSessions`,
  `openSession`, `resumeSession` and `OpenedSession.catchUp` now fail
  with `Network` when the registry can't be reached, rate-limits or
  fails, or its storage can't be reached, rather than `Internal` (no
  version change). `krowk sync sessions` and `krowk hosts` now report a
  registry failure in the registry's own words and exit with its exit
  code (6 when it can't be reached), rather than as `sync_failed` with
  exit code 1.
- **A model switch made from another terminal or device is kept.** When
  a second terminal's `/model`, or a phone or other device synced to the
  session, moved it to another model between your turns, the TUI that
  started the session ran its next prompt on the old model, undoing the
  switch without saying so. Its next prompt now runs on the model the
  session is on, unless you picked one in that TUI since its last turn.
- **Narrowing the terminal while an answer streams no longer leaves a
  piece of it behind.** In the inline screen (`tui.screen: inline`), a
  window made narrower just as a frame was on its way to the terminal
  could leave a half-written line of the answer in your scrollback and
  blank the finished line under it. The lines that frame printed are now
  printed again in place after the resize. A line still streaming that is
  itself wider than the new window can still leave part of it behind.
- **A prompt from your phone or another device reaches a session the
  host had stopped syncing.** A session synced automatically used to stop
  syncing after `sync.idleMinutes` with no turn run on the host itself,
  even while another device had it open. After that it was read-only
  elsewhere, and a prompt sent from there waited for the next turn typed
  on the host, which might never come. Now a session stays synced while
  another device has it open, for up to an hour with nothing run, and the
  idle window starts again when the last one closes it. Turning automatic
  sync off, or opting the directory out, still stops it within about a
  minute. Once it has stopped, opening it on another device
  syncs it again within a moment, and a prompt sent from there runs on the
  host and is answered there. This needs the host daemon still running: a
  krowk window open on the host, or `krowk host enable` on an always-on
  machine (otherwise the daemon exits after `host.idleMinutes`, as
  before). It also needs the host's connection to the relay to have
  stayed up since the session stopped: after the host sleeps or changes
  network, or past 64 such sessions, a prompt waits for the next turn on
  the host, as before. A session in a directory opted out with
  `sync.exclude` or `.krowk/no-sync`, or on a machine with automatic sync
  turned off, is never synced this way. While a session waits for a
  device to open it, the host keeps one quiet connection to the relay for
  it, sends a heartbeat every 10 seconds, and rereads its own sync settings
  about once a minute; it asks the registry nothing. With no session waiting, it
  does none of this.
- **A registry hiccup no longer drops a device off a synced session.**
  When a device following a session joins it, it first reads the
  session's log from the registry. If that read failed, even once, the
  device stopped following and you had to open the session again. Now
  it says why, rejoins where it left off, and nothing is lost or shown
  twice. If the registry stays unreachable it waits longer between
  tries, up to 30 seconds (on the iPhone, on its usual reconnect
  backoff). It still stops if the session was deleted, if this device's
  keys can no longer open it, or if the registry serves an older copy of the
  log than the host wrote. This applies to `krowk sync attach`, a
  synced session open in the TUI, and the iPhone.
- **A subagent with a worktree shows up as soon as it starts.** A
  subagent run with `isolation: worktree` used to appear in the status
  bar and the Agents overlay only once its worktree was fully prepared,
  which can take minutes when it is seeded or runs a setup command. It
  now appears as soon as the worktree is made.
- **herdr shows krowk working while its agents are.** An agent still at
  work after its turn ended, such as a Claude Code agent run in the
  background, left herdr and the window title saying idle. They now say
  working until every agent the status bar counts has finished.
- **A device that fails to move onto a direct path picks up where it
  was.** When a device following a synced session tried a direct path
  and the host never welcomed it there, it went back to the relay at
  the live edge, so text streamed during the attempt could be missing
  until the host logged it. It now rejoins the relay from the last batch it
  showed, and the relay fills the gap.
- **Commands an attached device sends again after a reconnect go in the
  order you typed them.** A device following a synced session sends every
  command the host hasn't answered yet again once it reconnects. Once it
  had sent ten or more in a run, those could go out of order (the tenth
  before the ninth), so two prompts could run swapped. They now go in the
  order you typed them.
- **A prompt sent from `krowk sync attach` that the host refuses now says
  why.** If the host's daemon turned the prompt down before its turn
  started, for example because the repository was trusted only for one
  `krowk -p --trust` run, the viewer was told the prompt was taken and then
  heard nothing more. Now its `sync.acked` line carries the refusal, and
  the TUI shows it as an error. Fix the cause on the host and send the
  prompt again: nothing needs restarting.
- **A session followed from another machine no longer silently misses
  events when the relay drops a batch.** If the relay dropped a batch just
  as `krowk sync attach` joined, while it moved the session onto a direct
  path, or while it was already catching up on an earlier gap, the events
  in that batch could never reach the screen, and no gap was shown. Now
  every gap shows, and the viewer asks the host for what it missed, once
  any catch-up already under way has finished.

### Security

- **A flood of connections to the direct listener no longer piles up
  tailnet lookups (ticket 155).** With the same-user check on
  (`KROWK_TAILSCALE_SAME_USER=1`), the host's direct listener asks
  tailscaled who is at the far end of each connection. It now asks at
  most four at a time and one at a time per address, with that
  address's waiting connections sharing the answer, and keeps up to 1024
  addresses' answers, refusals too, for a minute. A connection is refused as `not_same_tailnet_user` if it waits
  past its join deadline, if too many are already waiting (1024 in all,
  32 from one address), or if the lookup fails.
- **Signed registry calls now name the device and the registry.** Every
  call that acts as this machine's device is signed over v2 lines, sent
  with `X-Krowk-Signature-Version: 2`, which add the device's id and the
  API origin (`https://api.krowk.com` by default). A signature can no
  longer be passed off as another device's or checked by a registry it
  wasn't made for. Nothing changes for you. The `krowk-devregistry`
  stand-in checks v2 the same way and still takes v1 without the header.
- **Ready for the registry retiring v1 signing.** Once it does, a krowk
  from before v2 is refused with `signature_version_retired` and a message
  naming the release to upgrade to. This release signs v2, so nothing
  changes for you; should it meet that refusal, it shows the registry's
  message once, whole, as the fix, and the iOS app asks to be updated.
  The `krowk-devregistry` stand-in retires v1 the same way with
  `KROWK_DEVREGISTRY_V1_UNTIL` (an ISO date; v1 is still taken on that UTC
  day) and names the release from `KROWK_DEVREGISTRY_V2_RELEASE`.
- **Two dependency advisories fixed.** ruzstd 0.9.1 fixes a decompression
  bomb (RUSTSEC-2026-0344), where a tiny zstd input could exhaust memory.
  krowk decompresses with it when it restores a vintage and when it reads
  a compressed WebSocket message. rustls 0.23.46 stops its `Debug` output
  from printing TLS session secrets (RUSTSEC-2026-0346). krowk never
  prints those values, so it wasn't exposed.

## [0.14.0] - 2026-10-12

### Added

- **An agent definition can name the MCP servers its subagent may use.**
  In its `tools:` list, `mcp__github` gives the subagent the whole
  `github` server and `mcp__linear__create_issue` that one tool, as in
  Claude Code; `Mcp(github)` and `Mcp(linear:create_issue)` work too, and
  `mcp__*` gives it every server. A name krowk can't read, such as the
  pattern `mcp__github__get_*`, is left out with a notice. Such
  a subagent gets `mcp_search` and `mcp_call` for those alone: its
  searches find nothing elsewhere, a call to any other server or tool is
  refused before it runs, and a server it can't use isn't started for it.
  Your permission rules and hooks still apply on top. These names used to
  be dropped, so a definition with a `tools:` line got no MCP at all; one
  without a `tools:` line still reaches every server.
- **A synced session goes direct on your LAN without Tailscale.** With
  `KROWK_DIRECT_LAN=1`, a host whose Tailscale isn't running now listens
  on its own LAN addresses instead of leaving everything to the relay,
  and advertises that listener over mDNS. A viewer on the same network
  moves onto it, shown as "direct over LAN". When the host's LAN address
  changes, say after a DHCP renewal or switching Wi-Fi, it listens on the
  new address within a few seconds, and a viewer whose welcome named the
  old one finds the new one over mDNS. Getting in still takes the
  registry's ticket and your device's key, exactly as on the relay. The
  mDNS name is a hash of the session id, so the network learns that a
  krowk session is hosted at an address, never which one. A viewer only
  queries mDNS when its host offered a LAN address, and only dials what it
  finds there once the host's own addresses have failed, so a device
  answering on someone else's behalf can't pull it off a working path.
  Container and VM bridges (Docker, libvirt and the like) are not offered. Two machines behind
  different NATs without Tailscale still go by the relay.
- **krowk tells your terminal whether it is working or waiting on you.**
  Beside the window title, the TUI now sends an OSC 7501 report (the
  Program Status Protocol) each time its state changes: working while a
  turn runs, blocked while an approval or the agent's questions wait on
  you, idle otherwise. While working or blocked, its message is the prompt
  as the title shows it (its first line, cut short).
  Terminals and agent inboxes that read it, such as Rex, can list krowk
  with its status without guessing from the title's glyphs. Leaving krowk,
  stopping it with Ctrl-Z, or handing the terminal to a provider's own
  sign-in under `/connect` clears what it reported, and krowk reports it
  again once it has the terminal back. A terminal that doesn't know the
  sequence ignores it.
- **`/connect` tells your terminal it is waiting on your sign-in.** While
  its overlay is up, krowk reports blocked on auth (OSC 7501), with the
  message "Sign in to" the provider you named or picked, and the window
  title shows the same (inside herdr, krowk shows as blocked). An approval
  that comes up meanwhile is reported instead until you answer it. Closing
  or hiding the overlay, whatever came of it, reports what krowk is doing
  otherwise; a provider's own sign-in that takes the terminal still clears
  the record until krowk has it back.
- **The TUI leaves a turn's end on your terminal until you are back.** A
  terminal or agent inbox that reads OSC 7501 now shows a turn that
  completed as done, with the prompt's first line, and one that failed as
  failed, with the first line of what went wrong, rather than idle, so a
  finished answer you haven't read stands apart from krowk at rest. Your
  next key press puts it back to idle. An interrupted turn goes straight to
  idle. The window title and herdr say idle as before.
- **Each subagent shows on your terminal as its own record.** When a turn
  fans out to subagents, the TUI reports each one beside krowk itself over
  OSC 7501, titled by its description: working, waiting on an approval or
  a question, done or failed. So a terminal that lists records can show
  the one subagent that waits on you while the others work. A subagent you
  stop is removed at once, and every subagent's record is removed when the
  turn ends, before krowk reports it done or failed.
- **`krowk -p` leaves a record of how it ended on your terminal.** A
  terminal that reads OSC 7501, the Program Status Protocol (Ghostty, Rex),
  now shows a `krowk -p` you started in another tab as working while its
  turn runs, then done, failed (with the first line of what went wrong) or,
  after Ctrl-C, idle, and keeps done or failed once krowk has exited. The
  report goes to stderr, and only when stderr is a terminal: a stderr sent
  to a file or a pipe gets nothing, and stdout is the same as before in
  every `--output-format`. Other terminals ignore the sequence.
- **Background commands.** The agent can run a command in the background
  (`bash` with `run_in_background`) and keep working: a dev server, a long
  test run, a build. It reads the output later with `bash_output` and stops
  the command with `kill_bash`. When one ends, the agent is told at its next
  step. A command runs the way it would in the foreground, in the sandbox
  when there is one. Up to 8 run at once per session, and they stop when
  krowk's host does: `krowk -p`, and a TUI not on the host daemon, name
  the ones they stop on the way out. On the daemon they outlive the krowk
  that started them, and the daemon stays up until they end. The status line shows `[N background]`
  while any run, and a second krowk following the session in the daemon
  gets the count at once, not at the next change. A command's end, as the
  agent is told it, is stored as krowk's in your session history, never as
  a message of yours (and so is the todo reminder).
- **Background subagents.** The agent can start a subagent in the
  background (`subagent` with `run_in_background`) and go on working while
  it runs. Its summary reaches the agent at its next step. The turn doesn't
  finish while a background subagent still runs: the agent waits for it,
  reads what it found, and answers. Interrupting the turn stops them too.
  They count in `[N background]`.
- **Each subagent reports what it is doing as it goes.** While a subagent
  runs, krowk sends a `subagent.status` line each time its state changes:
  the tool it is in and since when, whether it waits on your approval or
  answer, the tokens it has used, and how it ended. While it waits on you
  it names no tool, and a tool you allow counts from your answer, not from
  when it asked. Programs reading
  `--output-format stream-json`, and anything attached to krowk's host,
  get it without working it out from the raw lines; the TUI will show it
  next. A subagent's start in the session log now also says who ran it
  (`ranBy`); older logs read as krowk's own.
- **Groundwork for reading a subagent's transcript in the TUI.** The view
  that opens a subagent will keep its transcript's lines and scroll through
  them itself: arrows, PgUp/PgDn, Home/End, following new lines until you
  scroll up and again once you're back at the bottom. It keeps the last
  20,000 lines and says when earlier ones are not shown. Nothing you see
  changes yet: the main conversation is printed exactly as before.
- **A device attached to a synced session can stop one of its
  subagents.** A device following the session with `krowk sync attach`
  (and the apps, later) may now interrupt a subagent of that session by
  the subagent's id, and only that subagent stops: the rest of the turn
  goes on. It reaches only the subagents the session's own log started:
  another session, an id the device made up, or steering a subagent is
  refused as before. It works whichever directory the subagent's session
  was started from.
- **The subagent view can take the whole screen and give it back.** In the
  inline screen it fills the terminal without switching to the alternate
  screen, so tmux, SSH and phone terminals still get only plain output.
  Nothing is printed into your scrollback while it is open, and when it
  closes, or you quit krowk or suspend it with Ctrl-Z while it is open, the
  conversation and the prompt are where they were. Lines that arrive in
  the meantime are printed then. While an approval waits on you, the view
  says so: in the inline screen Esc closes it to show the approval, and in
  the fullscreen screen you answer it below as usual. In the fullscreen
  screen it takes the conversation's area and leaves the prompt and status
  line where they are, and the conversation comes back scrolled where you
  left it. Resizing the window while it is open redraws it at the new size. One
  limit in the inline screen: making the window narrower than the view's
  lines pushes some of its rows into scrollback on terminals that reflow
  (tmux among them). Enter on a subagent in the Ctrl-G overlay opens it.
- **Ctrl-G lists every subagent of the session, finished ones too.** The
  Agents overlay used to show only the subagents still running, so one that
  had finished could not be found again. It now lists them all: the running
  ones first, oldest first, then the finished ones, newest first, each
  saying how it ended and how long it took (`done in 42s`,
  `interrupted after 3.1s`, `failed after 1m5s`). A session you resume
  lists its earlier subagents the same way; one its log left without an
  answer is listed as interrupted, not as still running. The selection
  stays on the subagent you picked as others start and finish, and `x` on
  a finished one says there is nothing to interrupt. The area above the prompt still shows
  only the subagents running now, and a subagent line in the conversation
  now says how long an interrupted or failed one ran, also in a resumed
  session, where it used to say `running 0.0s`.
- **A running subagent's line says whether it is busy, quiet or waiting on
  you.** Above the prompt and in the Ctrl-G overlay, a running subagent's
  line now adds the tool it is in once that has run 10 seconds
  (`bash 2m10s`), `quiet 45s` once nothing has come from it for 30 seconds
  (text it is still writing counts),
  and `⚠ waiting on you` while it waits on your approval or answer. The
  status line's count says how many wait (`[3 subagents · 1 waiting]`).
  The times go on counting every second, also between turns while a
  background subagent runs. Nothing changes colour: a long build and a hung
  command read the same until you look.
- **Read a subagent's whole transcript from Ctrl-G.** Enter on a subagent
  in the Agents overlay now opens its transcript, in the inline screen and
  the fullscreen screen alike: the prompt its parent gave it first, then
  every tool call and answer, read from its session log. While it runs,
  what it does next appears as it happens, its text as it streams, and the
  view stays at the bottom until you scroll up. Only that subagent's lines
  are shown, never a sibling's. A finished subagent opens the same way,
  also in a session you resumed. Esc goes back to the overlay with the same
  subagent selected, and the conversation behind it has kept up with
  everything that happened meanwhile.
- **See whether a subagent is stuck, move between subagents and stop one,
  from inside its transcript.** The top line of a subagent's transcript
  now shows its description, its agent, what ran it (krowk, Claude Code or
  Codex) and where it stands, kept up to date: running for how long, the
  tool it has been in for over 10 s, `quiet` once nothing has come from it
  for 30 s, and `⚠ waiting on you` while it waits on your approval or
  answer. ← and → open the subagent before or after it in the Ctrl-G
  list, and Esc goes back to the list with that one selected. `x` stops
  this subagent alone: the top line says `stopping…`, then `interrupted`,
  while the others and the turn carry on. When it can't be stopped — it
  has already finished, or what runs it refuses — the bottom line says
  why, as `x` in the Ctrl-G list now does too, instead of nothing
  happening.
- **Read a subagent's transcript from a device attached to a synced
  session.** In the TUI that `krowk sync attach` (or `krowk --resume` of a
  synced session) opens, Enter on a subagent in Ctrl-G now shows its
  transcript as it does on the host: its prompt first, then its calls and
  answers, read from what the session synced, then what it does next as
  it happens. It used to open empty, saying its history could not be read
  there, since that device has no log of the subagent. `x` in it stops the
  subagent on the host. Text the subagent was in the middle of writing
  when you attached shows once that answer is finished.
- **`krowk sessions vintage` lists the vintages the registry keeps.**
  Each week's current vintage, and the ones a newer vintage replaced,
  which the registry keeps for a while. Give it an archived session's id
  to see its week, with the vintage it was archived into marked, or an
  ISO week like `2026-W40`. `krowk sessions restore <id> --from
  <vintage>` restores the session from the one you name.

### Changed

- **`krowk upgrade` checks the release's signature, not only its
  checksum.** Before it trusts `checksums.txt`, it now verifies the
  release's Sigstore signature the way SECURITY.md's `cosign verify-blob`
  does: signed by krowk's release workflow at the tag being installed,
  with a certificate from Sigstore's Fulcio and an entry in the Rekor
  transparency log. Someone who could swap the files on a GitHub release
  can no longer swap both the archive and its checksum. A release that
  fails is not installed (exit code 4, `unverified_release`). The install
  script does the same with `cosign` when you have it installed, and
  without it prints the command to check by hand; with
  `KROWK_REQUIRE_SIGNATURE=1` it refuses to install without cosign.
- **Inside the sandbox, a failed `git add` or `git commit` now says why.**
  The sandbox keeps `.git` read-only by design, so git can't stage, commit
  or switch branches from inside it. Until now the agent saw only "Read-only
  file system" and often tried again another way. It is now told this is on
  purpose: leave the changes in the working tree and ask you to commit them.
- **Releases are built with one exact Rust compiler, 1.97.1.** CI, the
  release and `mise.toml` all pin it, since two builds of one tag only match
  byte for byte on the same compiler.
- **The running turn's label is in your terminal's text colour.**
  "Thinking…", "Responding…", "Running …" and the rest now show in the
  normal foreground (white on a dark theme). Only the spinner keeps the
  accent colour.
- **A loaded skill looks like a tool call.** "Loaded the X skill" in grey
  italics is now `◆ Skill X`, as when the agent loads one, with a blank
  line above it.
- **Enter in the Agents overlay opens the subagent's transcript instead of
  expanding its last line.** Ctrl-G's Enter used to add one line under the
  selected subagent saying what it did last. The transcript shows that and
  everything before it, so the one-line expansion is gone.
- **A synced session keeps playing when a newer host sends something
  unknown.** A device following a session skips a line it does not
  understand and shows the rest, where it used to drop the whole batch.
- **A message you send while a command or subagents run reaches the agent
  within seconds.** A long build or test run, or a batch of subagents, used
  to hold your message until the slowest finished, sometimes for minutes.
  Now, once it has run two seconds with your message waiting, krowk moves
  it to the background without stopping it. The agent reads your message
  at once, with what the command printed so far or what the subagents
  already finished. It can check on the command later with `bash_output`,
  and each subagent still running reports back when it's done. Anything
  that finishes within two seconds just finishes. The two seconds count
  from when the agent asked, so a build that waited for a build slot moves
  as soon as it starts, and once one command has moved, the next ones the
  agent asked for in the same step move after a moment rather than two
  seconds.
- **Steering reaches a Claude Code turn while it runs.** A message you send
  while Claude Code works used to wait until its whole turn ended, then come
  back into your prompt. Now it goes to Claude Code at once, and the model
  reads it at its next step, usually as soon as the running tool call
  returns. It appears in the conversation where the model read it. One sent
  as the model writes its last answer is read right after, in the same
  turn. Interrupting still gives back what Claude Code never read. If
  Claude Code hasn't picked a message up ten seconds after it finished,
  krowk cancels it and gives it back, so it is never both read and
  returned to your prompt.
- **Groundwork for watching and stopping each Claude Code agent from the
  TUI.** Seeing what each agent Claude Code starts is doing, and stopping
  one while the others go on, is on its way. It is built against a
  recording of a real Claude Code run: each agent's prompt and messages,
  its progress, the approvals it asks for, and one agent stopped alone.
  How krowk runs Claude Code today is unchanged.
- **krowk now follows what each Claude Code agent says and does.** Claude
  Code is asked to pass on each agent's own words as well as its tool
  calls, and krowk sorts them into one transcript per agent: what it was
  asked first, then its messages, tool calls and results in order, then how
  it ended. A sub-agent an agent starts lands in that agent's transcript.
  Nothing shows these transcripts yet: the next change writes them to each
  agent's own session. Usage and cost are counted exactly as before, each
  call once.
- **Claude Code's agents are subagents of the session, like krowk's own.**
  Each agent Claude Code starts during a turn gets its own session log,
  linked to yours: what it was asked first, then its messages, tool calls
  and results, then how it ended. It shows as a subagent row in the TUI,
  Ctrl-G lists it, and Enter opens its transcript, live. `[N subagents]`
  counts each agent once. Its log goes wherever the session goes: synced,
  moved to another machine, and back after `krowk sessions rebuild`. Its
  spend stays on the session, counted once. Stopping one agent alone, and
  agents that keep running between turns, come next.
- **Claude Code's background agents are followed after their turn ends.**
  An agent Claude Code runs in the background keeps working once its turn
  is over, and krowk now writes what it does meanwhile to its session log
  as it happens. Its row stays running in the TUI, `[N subagents]` counts
  it, and its transcript fills in live with no turn running, also in
  another krowk that resumes the session meanwhile, on a device following
  it, and in what sync uploads. It ends when the agent does, so the turn
  Claude Code then begins to answer it finds it finished. It used to show
  as done the moment it was launched. If Claude Code is let go of while the
  agent runs (the session moved to another account, or krowk quit), the
  agent's log ends as interrupted and says why. One whose process went
  without a word (killed, or the machine restarted) shows as interrupted
  when you resume the session, rather than running for ever.
- **A Claude Code agent's row says what it is doing, and when it waits on
  you.** Like krowk's own subagents, its row now shows the tool it has been
  in for a while (`bash 12s`) and `⚠ waiting on you` when it asks for an
  approval, and its tokens rise as Claude Code counts them instead of
  staying at 0. An approval an agent asks for now says which subagent
  asks, instead of passing for the conversation's own; answering it clears
  the wait and the agent goes on. A device following a synced session can
  answer a subagent's approval too, as it answers the session's own; it
  used to be told the approval is answered on the host. If nobody answers
  one from a turn started on that device, it is denied after five minutes,
  as the session's own are.
- **Stop one Claude Code agent and let the rest carry on.** `x` on a Claude
  Code agent, in its transcript or in the Ctrl-G list, now stops that agent
  alone. It used to say krowk couldn't. Claude Code is asked to stop it: its
  row reads `stopping…`, then `interrupted`, and the other agents and the
  turn carry on. It still reads `interrupted` when the session is resumed
  later or opened on a device that attaches to it, rather than `failed`.
  This also works for an agent waiting on your approval (its question is
  taken back), for an agent still running in the background after its turn
  ended, and from a device following a synced session. If Claude Code
  refuses, or the stop can't reach it, the bottom line says why and the
  agent keeps running.
- **Codex's agents are subagents of the session too.** Each agent Codex
  spawns during a turn gets its own session log, linked to yours: what it
  was asked first, then its messages, tool calls and results, then how it
  ended. It shows as a subagent row in the TUI with the tool it is in and
  its tokens, `[N subagents]` counts it, Ctrl-G lists it and Enter opens its
  transcript, live. An agent it starts in turn lands in that agent's
  transcript, not as a row of its own. Its spend stays on the session,
  counted once, as before. Resuming the session shows each agent as it
  ended. krowk only reads Codex during a turn, so it stops following an
  agent still running when the turn ends: its row and log say so (marked
  interrupted), though Codex may still be running it. What it does after
  that isn't shown, even if a later turn talks to it again, but its spend
  is still counted. This is built from Codex's published protocol, not
  checked against a live Codex yet, so tell us if a Codex agent shows up
  wrong.
- **Answer a Codex agent's approvals as its own, and stop one Codex agent
  alone.** When an agent Codex runs asks to run a command or change files,
  or asks you a question, the request now shows as that agent's: its row
  and transcript read `⚠ waiting on you`, and your answer goes back to that
  agent. It used to show as the session's own. `x` on a Codex agent, in its
  transcript or in the Ctrl-G list, now stops that agent alone, as it does
  for Claude Code's: Codex is asked to interrupt that agent's turn, its row
  reads `stopping…`, then `interrupted`, and the other agents and the turn
  carry on. From another client or a device following the session, it
  also works while an agent's approval waits on you, that agent's own
  included (its question is taken back); in the TUI the approval prompt
  takes your keys until you answer it. If Codex
  refuses, or hasn't said yet which turn the agent runs, the bottom line
  says why and the agent keeps running. Like the rest of krowk's Codex
  agents, this is checked against Codex's published protocol, not against
  a live Codex.

- **The TUI is fullscreen, and the prompt stays at the bottom.** krowk now
  takes the terminal's alternate screen. The prompt and status line stay on
  the bottom rows while you scroll the conversation with the mouse wheel or
  PgUp/PgDn, so you can read back without losing the prompt. Sending a
  prompt jumps back to the bottom, and a resize rewraps the conversation.
  Dragging over the conversation selects it and copies it when you let go,
  a wrapped line as one line. When you leave, the conversation is printed
  into your normal scrollback as before. Inside Zellij krowk stays inline.
  To keep the old inline mode everywhere, which draws at the bottom of the
  normal screen and streams into scrollback, choose Screen: inline in
  `/settings`, or set `"tui": {"screen": "inline"}` in
  `~/.krowk/config.json` (`"fullscreen"` forces fullscreen, and `"auto"` is
  the default). The choice applies the next time krowk starts.
- **The prompt grows to half the terminal, then scrolls.** It used to stop
  at eight rows whatever the terminal's size. Now its box takes up to half
  the terminal's height, as Grok Build's does, and scrolls
  within itself past that, moving only when the caret would leave the rows
  shown. ↑ and ↓ move through the rows as shown, so a long paragraph the
  terminal wraps is walked row by row; from the first or last row they
  still bring back earlier prompts.
- **An upgrade reaches the host daemon by itself.** The daemon that runs
  your sessions used to stay on the old version until you ran `krowk host
  stop`. Now a newer `krowk` replaces an older daemon when it starts, or
  before your next prompt, once nothing runs there: no turn, no background
  agent, and no turn a backend started by itself.
  Other open `krowk`s reconnect to the new one. A newer daemon is never
  replaced by an older `krowk`, and a daemon run as a service (`krowk host
  enable`) is left for you to restart.

### Fixed

- **An archived session is restored even after its week's vintage lost
  it.** If another machine replaced a week's vintage with one that dropped
  sessions, restoring one of them used to fail, saying the vintage did
  not hold it. krowk now reads the vintage the session was archived into
  first, then the week's current one, then the replaced ones the registry
  still keeps. A copy older than the stub on this machine records (fewer
  turns, or last active earlier) is never restored on its own, so a lost
  or rolled-back vintage can't quietly undo what you said since; name it
  with `krowk sessions restore <id> --from <vintage>` to restore it
  anyway. When the session comes from any vintage but the one it was
  archived into, krowk warns and says why it skipped each of the others,
  including one whose digest didn't match.
- **`krowk sessions show` shows an archived session on a machine without
  sync.** It used to fail, because the session can't be restored there.
  It now shows what this machine keeps of it (title, first prompt, models,
  turns and cost) and says the full session needs sync set up. The same
  goes when the registry can't be reached. Any other failure to restore,
  such as a vintage that doesn't check out, still fails.
- **Both session pickers list and restore archived sessions.** `/sessions`
  in the TUI now lists the archived sessions started in the directory,
  marked "archived", and `krowk --resume` marks them too. Picking one
  restores it from its vintage first, as `krowk --resume <id>` does. In
  the TUI the restore runs in the background, so typing and scrolling keep
  working. Esc, Ctrl-C on an empty prompt, `/new` or picking another
  session stops waiting for it: it finishes in the background, and the
  TUI says when it's back without switching to it. If it can't be
  restored, the TUI says why and keeps the session you were in. Two
  restores of the same session, from the TUI or `krowk sessions restore`
  in another terminal, take turns rather than writing over each other;
  the second says it is waiting. Quitting mid-restore never leaves a
  session half back: the next `krowk sessions show` or resume of it
  finishes the job.
- **krowk no longer outlives a closed terminal.** Closing the window or
  losing the SSH link while a turn ran could leave krowk running with
  nothing to show it on, ignoring `kill` and using a whole CPU core,
  until `kill -9`. The library krowk reads keys with loops for good on a
  terminal that has gone, and once krowk waited on it, it stopped
  noticing anything. krowk now watches the terminal itself and leaves
  as soon as it goes. A turn running in the host daemon runs on there,
  for `krowk --resume` to pick up; one running in krowk itself is left as
  a second Ctrl-C leaves it, and the session is still saved. On SIGHUP or
  SIGTERM, a turn in krowk itself that hasn't ended 20 seconds after it
  was interrupted is let go the same way. And should
  krowk ever get stuck again, a SIGHUP or SIGTERM it doesn't act on
  within five seconds ends it, with the terminal put back as far as it
  still can be. A krowk that does act on it stops exactly as before.
- **The host daemon no longer keeps the terminal that started it open.**
  The daemon `krowk` starts in the background could inherit a terminal,
  pipe or file its starter had open without close-on-exec, and kept it
  for its whole life: a terminal tab that wouldn't finish closing, or a
  script waiting on a pipe that never ended. It now starts with nothing
  open but its log and `/dev/null`.
- **krowk's own agent reads your MCP setup as Claude Code does.** A
  repository's `.mcp.json` servers now follow Claude Code's
  `enabledMcpjsonServers`, `disabledMcpjsonServers` and
  `enableAllProjectMcpServers`, from Claude Code's settings, the project's
  `.claude/settings.json` and `.claude/settings.local.json`, and its entry
  in `~/.claude.json`: a disabled server stays off, and once an enabled
  list is set only the servers it names start. Trust is still asked first.
  The servers you added for a project with `claude mcp add` in a
  subdirectory of a repository are found again, since krowk now looks the
  project up in `~/.claude.json` by the directory you started in before
  the repository's root.
- **An MCP server that writes junk can no longer hold a call for ten
  minutes.** A stdio server that writes line after line that isn't
  JSON-RPC while krowk waits for its answer is stopped after 1,000 lines
  or 1 MiB of it, and the call fails naming the server. A banner, a few
  log lines and its notifications still pass.
- **A server that krowk leaves out is named.** An MCP server whose name a
  rule couldn't name one way (`a__b`) or whose config doesn't parse is
  skipped with a notice saying which and why, instead of silently. And
  `krowk -p` in a repository you haven't trusted now says that its
  `.mcp.json` servers won't start, and how to trust it, as the TUI does.
- **A `.claude/settings.json` that is a FIFO no longer hangs krowk.** It
  is now named as not a plain file, as a `.mcp.json` already was, and a
  settings file over 4 MiB is refused the same way.
- **`krowk worktrees remove` no longer needs `--force` once a worktree's
  branch is merged.** A commit already on `origin`'s default branch, or
  with the same change there (a rebased or rebase-merged PR), no longer
  counts as ahead, so `krowk worktrees list` and a kept worktree's report
  stop showing merged work as unsaved. Squash-merged branches still read
  as ahead. Nothing is fetched: run `git fetch` first if origin moved.
- **A synced session no longer fails to start syncing now and then with
  "signature_replayed".** Two reads of the same session signed as this
  machine in the same millisecond carry the same signature, so the
  registry refused the second as a replay. That happens with two krowk
  commands on one machine at once, or two parts of one. The sync host
  then stopped with "the registry did not say whether it holds session
  …". Within one krowk process each request now has a millisecond of its
  own, and a read refused this way retries after a short random pause,
  so two processes don't collide again.
- **"Copied 2 lines" goes away by itself** after a few seconds, instead
  of staying in the status bar until the next key.
- **What you said is on a band across the width again**, instead of a
  background behind each row's text.
- **A prompt with images is no longer sent to an older host daemon that
  drops them.** A daemon from before 0.13.0 sent the model `[Image #N]`
  and no image. Now the prompt comes back to the editor, images and all,
  to send again once the daemon is replaced.
- **"copied … (N lines)" shows as soon as you copy.** After Ctrl-Y picked
  something to copy, the confirmation only appeared after the next key.
- **A command in the sandbox can no longer leave a git repository behind.**
  A sandboxed command could keep a repository it made by locking its
  parent directory (`chmod 000`), making it read-only, or creating a bare
  repository with no `.git`, and its config would then run the next time
  git ran there. krowk now finds and removes all of these after the call,
  restoring access to what the call itself locked. Directories you locked
  yourself are left alone. If something still can't be removed, krowk
  says so.
- **Archiving sessions works on machines set up with `krowk sync init` or
  `join`.** `krowk sessions archive` and `restore` needed the old account
  key, which nothing creates any more, so they said "not set up" and
  pointed at commands that no longer exist. Vintages are now sealed under
  your user key, like synced sessions, and keep opening after a device is
  removed and the key rotates. A vintage sealed the old way is refused by
  name.
- **A resumed or attached session shows each finished subagent as it
  ended.** When you resumed a session (`krowk --resume`) or opened it on a
  device that attaches to it (`krowk sync attach`), its subagents' rows
  were worked out from the session's own log alone. Subagents that ran
  side by side all read the time the last of them took, so one you stopped
  after a minute read `interrupted after 1m40s`, and no row showed its
  tokens. Each row now reads what it read live: how the subagent ended,
  how long it took and its tokens, from the end of that subagent's own
  log. A resume reads only the end of each (the newest 256, and the newest
  256 still unfinished in the session's log), never a whole log. Claude
  Code and Codex agents' tokens are kept on that line from now on, so
  sessions recorded before this still show none for them.
- **A registry that stops answering costs 30 seconds, not five minutes.**
  A call to the registry or to storage that receives nothing for 30
  seconds is now given up. Before, it hung for five minutes, so
  `krowk sync attach` or a host taking a session up looked stuck. A call
  that is safe to repeat is tried again; `sync attach` then carries on.
  One that isn't, like taking a session's lease, fails with "the registry
  stopped answering". A large upload or download that keeps moving is not
  cut for being slow; only the five-minute limit on a whole call still
  applies.

## [0.13.0] - 2026-10-07

### Added

- **Move a live session to another machine: `krowk sync take SESSION`.**
  Run it from a clone of the session's repository on the machine you want
  to continue on. krowk first checks the session can run there: its
  instance connected under the same name and signed in, and for Claude
  Code the repository trusted. If anything is missing it says how to fix
  it, and the session stays where it is. Otherwise the host saves a
  checkpoint, sends the commit it was on, its uncommitted changes and the
  untracked files the session made, end-to-end encrypted, and hands over
  its lease. The work lands in a fresh worktree on the new machine, which
  hosts the session from there. A Claude Code session resumes its own
  conversation. Anyone attached stays attached and sees the new host take
  over. Dependencies and build output are not copied; they are rebuilt
  where the session now runs. Moving a session needs a paid workspace, and
  waits for a running turn to end.

- **A subagent can work in a git worktree of its own.** Give the
  `subagent` tool `isolation: "worktree"`, or put `isolation: worktree` in
  an agent definition's frontmatter as in Claude Code's agent files (the
  call's value wins), and the subagent runs in a new worktree of your
  repository, on a branch `krowk/<8 hex>`, under
  `~/.local/share/krowk/worktrees` (or `$XDG_DATA_HOME/krowk/worktrees`).
  Subagents started together no longer overwrite each other's files. The
  worktree starts from your files as they are, uncommitted changes
  included: modified, new and deleted files, and what you staged (ignored
  files only if you force-added them, nested repositories never), are put
  in one commit, `krowk: working state for <hex>`, on top of your `HEAD`, and
  the branch starts there; with nothing uncommitted it starts at `HEAD`.
  Your index, `HEAD` and files are not touched. When
  it finishes having changed nothing, the worktree and its branch are
  removed. When it changed something, its changes are applied to your
  working tree (see below). Outside a git repository the call fails
  with `isolation: worktree needs a git repository`. Without the field, or
  with `"none"`, a subagent runs in your directory as before. Your
  repository's git hooks do not run when the worktree is made.

- **A subagent's work in its worktree comes back to your working tree.**
  When a subagent with `isolation: "worktree"` finishes having changed
  something, krowk applies its commits and uncommitted changes, new,
  deleted and binary files included, to the working tree the parent
  agent works in, as uncommitted changes: your index and `HEAD` are not
  touched. The worktree and its branch are then removed, its final state
  kept as `refs/krowk/snapshots/<hex>` for 30 days, and the summary the
  parent gets ends with `Changes applied to your working tree: <files>`.
  Subagents finishing at once apply one after another. When a file
  doesn't apply cleanly (you, or a sibling, changed the same lines),
  nothing of it is applied, the worktree and branch are kept, and the
  summary ends with `Changes not applied (conflicts in <files>).
  Worktree: <path>, branch krowk/<hex>`. A subagent that changed a
  submodule is kept the same way, as krowk doesn't apply submodule
  changes. So is one that changed files inside a `.git`, `.claude`,
  `.codex` or `.krowk` directory, which the file tools only change with
  your say: its summary ends with `Changes not applied (they touch
  protected files: <files>)`, the worktree and branch, and the
  `krowk worktrees apply <hex>` you run to apply them.
  `krowk worktrees apply <hex|path> [--to <dir>]` does the same for any
  kept worktree, protected files included, into your repository's main
  checkout by default: it is how you bring a `--worktree` session's work
  home. It refuses (exit 4) while that session is still running, or when
  a file conflicts, and refuses (exit 1) a `--to` that is a checkout of
  another repository.

- **A subagent's worktree has your submodules checked out.** Before the
  subagent starts, krowk initialises every submodule of its worktree,
  submodules inside submodules too, at the commits the worktree records.
  One you have initialised in your main checkout is copied from there,
  with no download; its `origin` stays its own URL. One you haven't is
  cloned from its URL, with no terminal to prompt on and a 2-minute limit.
  A submodule that can't be initialised stays empty, and the subagent's
  first prompt says which and what git said. URLs from `.gitmodules` that
  would run a command (`ext::`) or copy a repository from a local path are
  refused. Your repository's config is not changed, so a submodule you
  deinitialised stays that way in your checkout. The agent can edit files
  in a submodule but not commit in it. An edit or a new file in any
  submodule, at any depth, keeps the worktree; an unchanged one is removed
  with its submodules' git data.

- **A subagent's worktree starts with your build output.** On a file
  system that can clone files without copying their blocks (btrfs, XFS
  with reflink, APFS on macOS), krowk clones your main checkout's `target`
  and `node_modules` into a new worktree before the subagent starts, so its
  first `cargo build` finds nothing to compile and the clone takes almost
  no disk. `target` is skipped while a build is running in it, and
  `node_modules` unless the worktree's lockfile (`package-lock.json`,
  `pnpm-lock.yaml`, `yarn.lock`, `bun.lock` or `bun.lockb`) is the same as
  your checkout's. Anywhere else, and on Windows, nothing is copied. Choose
  the directories with `worktrees.seed` in `config.json`, for example
  `{"worktrees": {"seed": ["target", ".venv"]}}`; `[]` turns it off.
  What was skipped and why is in `seed.log`, beside the repository's
  worktrees.

- **Worktrees appear almost instantly on btrfs.** When krowk's worktrees
  directory is on btrfs, on the same file system as your repository, and
  the `btrfs` program is installed, a new worktree for a subagent or a
  `krowk --worktree` session is a snapshot of a copy of your source tree
  that krowk keeps up to date, with your build output already in it:
  about a tenth of a second whatever the repository's size, and its first
  `cargo build` compiles only what differs from your last build. Twenty
  agents starting at once in one repository each get theirs in under half
  a second, rather than waiting on each other. Anywhere else, or if a
  snapshot fails, the worktree is checked out as before.

- **A subagent's worktree gets the ignored files you list in
  `.worktreeinclude`.** As in Claude Code, put a `.worktreeinclude` at the
  top of your main checkout, in `.gitignore` syntax (`.env*`,
  `config/local.yml`), and every file it matches that git ignores is
  copied into a new worktree before the subagent starts, with its mode.
  They are copies, never links, so the agent can't change your real
  `.env`; on a file system that clones files they cost no disk. Tracked
  files are never copied over the worktree's, nothing is read through a
  symlink or written over a file the worktree has, and the
  `worktrees.seed` directories are left to seeding. A file that can't be
  copied is skipped and noted in `seed.log`. Without a
  `.worktreeinclude`, nothing is copied.

- **A subagent's worktree can run your project's setup command first.**
  Set `worktrees.setup` to a shell command (`npm ci`, a code generator,
  a database script) and krowk runs it in each new worktree before the
  subagent starts, so the agent doesn't burn turns finding out the
  project isn't installed. Put it in `~/.krowk/config.json` for yourself,
  or in a repository's `.krowk/config.json`, where it runs only once you
  have trusted the repository (the same question that turns its hooks
  on); a trusted repository's command is the one that runs. It runs in
  the sandbox: network on, the worktree writable, your main checkout and
  your home not, so a cloned repository's install can't touch anything
  else. On a machine with no sandbox it runs only for a trusted
  repository. It gets `KROWK_PROJECT_ROOT` (your main checkout),
  `KROWK_WORKTREE_PATH` and `KROWK_PORT_BASE`: each live worktree holds
  its own ten ports from 20000 up (20000, 20010, …), and the subagent's
  own commands see `KROWK_PORT_BASE` too, so dev servers in two worktrees
  don't collide. A build or install command waits for a build slot as the
  agent's would. Its output is in `krowk-setup.log` in the worktree's git
  directory. When it fails, or runs past `worktrees.setupTimeout` (600
  seconds by default), the subagent starts anyway and its first prompt
  says so, with the exit code or "timed out" and the last 50 lines of
  output.

- **`krowk worktrees` lists, removes and prunes the worktrees krowk
  kept.** `krowk worktrees` shows every one, across repositories: its
  path, repository, branch, base commit, commits ahead of the base,
  whether it has uncommitted changes, the session that made it, its age,
  and whether that session is still running (`--json` for scripts).
  `krowk worktrees remove <hex|path>` removes one, and keeps its branch.
  It refuses while a running session uses it, and refuses one with
  uncommitted changes or commits ahead of its base unless you add
  `--force`. A forced removal first saves the uncommitted changes, new
  files included, as `refs/krowk/snapshots/<hex>`, and a `HEAD` its
  branch doesn't hold (the agent detached it, or switched branch, and
  committed) as `refs/krowk/snapshots/<hex>-head`, and prints the commands
  that bring the worktree back. Ignored files, such as build output and
  the copies `.worktreeinclude` made, don't count as changes and are
  deleted with it. `krowk worktrees prune` clears git's record of krowk's
  worktrees whose directory you deleted (only krowk's: your own
  worktrees' records are left alone, even when their drive isn't
  mounted), deletes worktree directories git no longer knows when their
  files match their branch (one with changes is left in place and
  named), and deletes snapshots older than 30 days. A repository that has
  moved, or whose drive isn't mounted, is skipped and named. Prune also
  runs by itself in the background, at most once a day, when a session
  starts. Worktrees made by an earlier krowk are
  listed too, with their base shown as unknown, so removing one of them
  needs `--force`.

- **`krowk --worktree` and `krowk -p --worktree` start a session in a git
  worktree of its own.** Sessions you start in separate terminals no
  longer share one checkout. krowk makes the worktree from the repository
  you are in, your uncommitted changes included, on a branch
  `krowk/<8 hex>`, readies it as it does a subagent's (submodules, build
  output, `.worktreeinclude`, `worktrees.setup`), and starts the session
  there; the TUI's header shows the branch, and the agent's commands get
  `KROWK_PORT_BASE`. When the session ends having changed nothing, the
  worktree and its branch are removed. When it changed something, both
  are kept and krowk says `Worktree kept: <path> (branch krowk/<hex>)` on
  stderr, with the `krowk worktrees apply <hex>` that brings its changes
  into your checkout; `-p --output-format json` or `stream-json` names it in the
  result instead, as `worktree: {path, branch, commits,
  uncommittedChanges}`. Resuming such a session runs it in its worktree
  again; if that directory is gone, krowk says so (exit 2) and points to
  `krowk worktrees`. Outside a git repository `--worktree` is refused
  (exit 1). It can't be combined with `--resume`, or with `-p --daemon`:
  the session runs in krowk's own process, which holds the worktree and
  finishes it on the way out, and the TUI does the same rather than using
  the host daemon. A worktree is trusted as the repository it was made
  from. `krowk sessions --worktree <path>` filters the listing as before.

- **An agent can commit inside a worktree krowk made for it.** When a
  sandboxed session runs in a worktree under
  `~/.local/share/krowk/worktrees` (or `$XDG_DATA_HOME/krowk/worktrees`) on
  a `krowk/…` branch, `git add` and `git commit` now work there, and the
  commit shows up in your main checkout under your own name and email:
  krowk reads `user.name` and `user.email` for that worktree and passes
  them in, without exposing your `.gitconfig`. The agent can move only
  its own `krowk/…` branches. Your other branches, tags, replace refs and
  `packed-refs` stay read-only, and so do the repository's config, hooks
  and `HEAD`, and your other worktrees. So `git tag` fails in there. A
  symlink the agent leaves among those branches, their reflogs or the
  worktree's git files is removed after the command, and the command
  fails and says so.
  Every other repository, your own linked worktrees included, keeps
  `.git` read-only as before.

- **Builds and test runs take turns across every krowk on the machine.**
  Agents spend most of their time waiting on the model, so one machine
  can run many of them, until several start `cargo test` or
  `npm install` at once and it runs out of memory. Now, when the agent's
  bash command runs a build or test program (`cargo`, `make`, `npm`,
  `pnpm`, `yarn`, `go`, `pytest`, `gradle`, `mvn`, `dotnet`, `swift` and
  the like, wherever the command line itself runs one, but not inside a
  script it calls or a `bash -c "…"`), it first waits for one of a fixed
  number of build slots that every krowk session and subagent on the
  machine shares, and holds it until the command ends. Other commands run
  straight away. While it waits, the command shows
  `waiting for a build slot (N in use)`, and its result says how long it
  waited when that was over a second. Interrupting the turn stops the
  wait. A krowk that is killed or crashes frees its slot at once. A build
  the command starts in the background (`cargo build &`) is not held to a
  slot once the command returns. There are a quarter as many slots as
  cores by default (at least one); set `"builds": {"slots": 2}` in
  `~/.krowk/config.json` to change that. A build also gets
  `CARGO_BUILD_JOBS` set to the cores divided by the slots, so even a
  build running alone gets only that share; set `CARGO_BUILD_JOBS`
  yourself, or raise `builds.slots`, to change it. Your own value is
  passed on in the sandbox too. This applies to krowk's own agent;
  Claude Code and Codex run their own shells.

- **Agents take turns across every krowk on the machine, and worktrees
  wait for disk.** `subagents.maxParallel` limits one turn, so ten
  sessions each starting four subagents started forty at once. Now every
  subagent, and every `--worktree` session, holds one of a fixed number of
  agent slots that every krowk on the machine shares, for as long as it
  runs. When all are held, a subagent shows
  `waiting for an agent slot (N in use)` and starts when one frees up;
  interrupting the turn stops the wait. A `--worktree` session prints the
  same line before it starts, and Ctrl-C stops it. A krowk that is killed
  or crashes frees its slot at once. Sessions without `--worktree` never
  wait, and a `--worktree` session's subagents run on its slot rather
  than taking more, so a session holding the last slot never waits on
  its own subagents. The default is twice your cores or twice your memory in GiB,
  whichever is fewer, between 4 and 64; set
  `"subagents": {"maxHost": 8}` in `~/.krowk/config.json` to change it (0 is
  refused). Before making a worktree, krowk also checks that its disk will
  have 4 GiB free beyond twice the size the worktree is expected to be
  (the last one krowk made of that repository, else your tracked files).
  When it would not, nothing is made, and the session or subagent fails
  with `not enough disk for a worktree: <free> free, <needed> needed`,
  pointing at `krowk worktrees prune` and `krowk worktrees remove`.
- **The README covers worktrees, and `scripts/bench-worktrees` measures
  them.** The README's new Worktrees section sums up `isolation`, applying
  back, `--worktree`, `.worktreeinclude`, `worktrees.setup`, `builds.slots`,
  `subagents.maxHost` and `krowk worktrees`. In a checkout of krowk,
  `scripts/bench-worktrees` makes 20 worktrees of a scratch clone at once,
  runs `cargo check` in all of them behind the build slots, applies three
  subagents' changes back (one a conflict), removes everything and prints
  creation p50/p95, check time, peak memory, slot wait and leftovers. It
  calls no model.
- **A host says why a viewer stays on the relay.** When a viewer offered
  the direct path never reaches it — a firewall on the host, or a tailnet
  access policy that doesn't allow the port, drops the connection before
  krowk sees it — `krowk sync host` now says so once per device, 30 seconds
  after the viewer joined:
  `krowk: session …: device 0123abcd stays on the relay — nothing it sent
  reached this machine's direct addresses (100.64.0.1:51915, …); if it is on
  this tailnet, a firewall here or the tailnet's access policy may be
  refusing the port`. A viewer that reached the direct path once and fell
  back is never named. The session goes on by the relay, as before.
- **A bare krowk link no longer lands in a pull request or an issue.** On
  GitHub a bare `krowk.com/a/…` link doesn't unfurl. It shows up as a blue
  link that says nothing about the file. When an agent running in krowk
  calls `gh pr create|edit|comment` or `gh issue create|edit|comment` with
  one in the body, krowk refuses that one call and tells the agent to paste
  the krowk block instead, and where to get it (`paste.markdown` from
  `krowk uploads show <link> --json`). The agent rewrites the body and posts
  again without you stepping in. The body is checked whether it is given
  inline, through a heredoc, or with `--body-file` when the file can be
  read. A card link inside a krowk block is fine, and nothing else is
  touched: other `gh` commands, bodies without a card link, and posts to
  Slack or Basecamp, where a bare link unfurls. This isn't a permission
  rule, so it holds in every mode, `bypassPermissions` and `unhinged`
  included, on krowk's own models, Claude Code and Codex alike. On Codex,
  krowk passes the check as a hook, and the first time, has Codex record it
  as trusted in its `config.toml` (a `hooks.state` entry for that one
  command), because Codex runs only trusted hooks. krowk's Codex accounts
  share your `~/.codex/config.toml`, so that is where the entry lands. On
  Windows, Codex sessions don't have the check yet. A code span or fenced
  block that quotes a card link is left alone.
- **The agent can ask you which way to go.** When a choice is yours, the
  agent asks up to four questions with options to pick from, and you answer
  over the prompt: a number or Enter picks, Space toggles where several may
  be picked, Tab moves between questions, and typing gives your own answer
  instead. Esc declines and the agent carries on with its best judgment.
  The native agent gets an `ask_user` tool for this. Claude Code's
  `AskUserQuestion` and Codex's questions, which krowk used to refuse, now
  reach you the same way, in plan mode too. Questions are only asked where
  someone can answer: `krowk -p` doesn't offer the tool, and a backend that
  asks anyway is told to decide and say what it assumed. For protocol
  clients, an `approval.requested` frame can carry `questions`, and
  `approve` answers them with `answers`.
- **Paste a screenshot into the prompt.** Ctrl-V (or Alt-V, where the
  terminal keeps Ctrl-V for itself) puts the clipboard's image in the prompt
  as `[Image #1]`, and the model sees it with the text. Dragging an image
  file onto the terminal, or pasting its path, does the same, several at
  once included. A file is read the moment it's dropped, so a macOS
  screenshot dragged from its thumbnail still works. `[Image #N]` is one
  unit to the caret: Backspace takes it whole. Typing goes on while a large
  screenshot is read, and the image lands where you pasted it. PNG, JPEG,
  GIF and WebP are taken, scaled down to 2,000 pixels a side and under the
  providers' size limits as they're pasted, and kept beside the session's
  log in `~/.krowk/sessions/<id>/images/`. Every provider and backend gets them
  (Anthropic, OpenAI, xAI and other Chat Completions servers, Claude Code
  and Codex), and a model the catalog says can't read images is refused
  with the prompt handed back. The clipboard is read with `wl-paste` or
  `xclip` on Linux (krowk names the one to install if neither is there),
  `osascript` on macOS, and PowerShell on Windows and under WSL. Ctrl-V with
  only text on the clipboard pastes the text.
- **On Linux, `krowk -p` now makes edits without asking, inside a sandbox.**
  A `-p` run with no `--permission-mode` and no `defaultMode` used to refuse
  every edit; where bubblewrap works it now runs in `acceptEdits`, with its
  commands inside the `workspace` sandbox below, and inside a container in
  `acceptEdits` with the file tools held to the same fences. Pass
  `--permission-mode default` to keep the old behaviour. `--sandbox
  workspace|read-only|strict|off` puts the `bash` tool inside bubblewrap.
  The sandbox allows rather than lists what it hides: your home is replaced
  by an empty one, and only the workspace and the Rust toolchain's homes
  come back, so nothing else in it — `~/.ssh`, `.git-credentials`, `.netrc`,
  agents' logins, `~/Documents` — is in reach, and programs installed under
  the home (mise's shims, `~/.local/bin`) are not on the sandbox's `PATH`. `workspace` writes
  the working directory and its added directories and keeps the network;
  `read-only` writes nothing and has no network, not even DNS; `strict`
  writes the workspace and has no network. Every `.git` in
  the workspace, nested repositories and gitdir files included, and every
  hooks directory a repository's `core.hooksPath` names there — found by
  searching the workspace once a turn and re-checking only what changed —
  stays
  read-only, as do `.claude`, `.codex` and `.krowk`; a `.git` a command
  creates is removed after the call. The file tools hold the same lines
  under every permission mode, and open exactly the path they checked, so a
  symlink swapped in meanwhile fails the call. A sandboxed command gets
  only `PATH`, `TERM`, the locale, `USER`, a private `HOME` and `TMPDIR` —
  no provider key, token or agent socket — no inherited file descriptor, and
  a session of its own. `RUSTUP_HOME` and `CARGO_HOME` are bound read-only
  with cargo's `credentials.toml` hidden, so `cargo build` of what is
  already fetched works and fetching a new dependency does not. `PreToolUse`
  hooks are your own and run outside the sandbox. A sandbox that cannot be
  enforced refuses the run with a fix instead of running unsandboxed:
  bubblewrap missing or blocked, a workspace too large to search for
  repositories, a Claude Code or Codex backend, `--daemon`, macOS (Seatbelt
  is not built yet) and Windows.

- **krowk's own agent uses your MCP servers.** It reads the `mcpServers`
  you set up for Claude Code (`~/.claude.json`, its `settings.json`), those
  in `~/.krowk/config.json`, and a repository's `.mcp.json` once you trust
  the repository, since a `.mcp.json` names programs to run. Stdio and
  streamable-HTTP servers work. The model gets two tools, `mcp_search` and
  `mcp_call`, instead of every server's tools, so fifty MCP tools cost each
  turn about 140 tokens. No server starts until the model searches.
  `Mcp(server:tool)` permission rules allow, ask about or deny each call,
  and search leaves out tools a deny rule covers. A repository's servers
  are asked about again when its `.mcp.json` changes after you trusted it,
  and no server inherits your provider keys unless its config sets them.

- **Idle sessions move off the machine as weekly vintages.** `krowk sessions
  archive` takes every native session idle for more than 14 days
  (`--older-than DAYS`, or `KROWK_ARCHIVE_AFTER_DAYS`) and stores each ISO
  week's sessions in the registry as one vintage: zstd-compressed JSONL,
  sealed under the account key, so the registry only ever holds ciphertext.
  An existing vintage for the week is merged, never overwritten. `--weekly`
  runs only when a week has passed since the last run, so it can be put on
  a schedule. An archived session keeps its title, summary, directory,
  dates, models and cost on the machine, so `krowk sessions` still lists
  it, and `krowk sessions show` or `krowk -p --resume` fetches its week and
  restores it into krowk.db first. `krowk sessions restore <id>` does that
  on its own. `krowk sessions pin <id>` keeps a session from ever being
  archived, and `unpin` undoes it. It needs `krowk sync` set up on the
  machine.

- **The Claude Code plugin brings the MCP server.** Installing `krowk@krowk`
  in Claude Code now adds the krowk MCP server (`npx -y @krowk/mcp`) beside
  the skill, so publishing works without a separate `claude mcp add`; if you
  added `krowk-mcp` that way, run `claude mcp remove krowk` in the project
  where you added it, or the model sees every krowk tool twice there. When
  krowk drives Claude Code as a backend the plugin's server is not started,
  and krowk's own MCP server is the only one. The plugin's version now
  moves with every release: 0.12.0 and 0.12.1 shipped without moving it, so
  Claude Code offered no update.

### Changed

- **krowk's own git calls now run with repository hooks, fsmonitor and
  commit signing turned off.** The git krowk runs itself — the branch on
  the status line, the commit a synced session is at, the files a search
  lists — looks for hooks in an empty directory in krowk's home
  (`~/.krowk/no-hooks`), runs no `core.fsmonitor` command and signs
  nothing. Filters such as git-lfs still run, as a checkout needs them.
  Git the agent runs through its bash tool is unchanged.
- **Uploads are now `krowk artifacts`, matching the API and the JSON.**
  `krowk artifacts create | list | show | attach | delete | claim` is the
  full set, named as `/v1/artifacts` and `data.artifacts` already were.
  `krowk push` is the short form of `artifacts create`, and `krowk claim`
  of `artifacts claim`; both stay and work as before. `krowk uploads …`
  still runs every command it did, and `krowk help uploads` shows the
  artifacts help, but help no longer lists it. Breadcrumbs and error fixes
  now name `krowk artifacts …`, so an agent that copies them gets the new
  spelling.
- **krowk's messages read like sentences, and failures say what to try.**
  An error leads with what went wrong in bold, puts the command that fixes
  it on a `Try:` line of its own, and ends with its code. It no longer drops
  the alternative a fix offers ("…, or upload anonymously"). A mistyped
  command, subcommand, flag or help topic gets a "did you mean". Flag errors
  are plain English (`unknown flag --nope`, `--limit takes a whole number`)
  rather than Go's `flag provided but not defined: -nope`, and point at the
  command's own help. Bare `krowk runs` names the subcommands it takes
  instead of calling `runs` unknown. Successes, warnings (a yellow `!`),
  labels and empty lists are capitalised, and `krowk doctor` shows a
  checklist instead of raw JSON. Colour follows `NO_COLOR` and `TERM=dumb`,
  and an error is coloured only when stderr is a terminal. The JSON
  envelopes are unchanged except for the `fix` wording.
- **`krowk --help` is the readable page even when piped.** An agent running
  `krowk --help` used to get the whole command catalog as about 50 KB of JSON.
  It now gets the overview, which has an Examples section and points to the
  new `krowk help agents` page. That page explains the JSON envelope,
  breadcrumbs, exit codes and which command answers which task.
  `krowk help --json`, or `--jq`, still prints the catalog. Help headings
  are in title case and bold on a terminal.
- **`krowk hosts` lists your machines that host, with no Tailscale tag.**
  It used to list only tailnet machines tagged `tag:krowk-host`, which took
  an edit to the tailnet policy in the Tailscale admin console. Now it lists
  every machine on your device list that hosts a synced session — from the
  registry's sessions, so it needs this machine's sync keys — with whether
  it hosts one now and whether this machine's Tailscale reaches it
  directly. A host names its own tailnet node, sealed, in each session it
  hosts, so a session hosted by an older krowk shows its host as reachable
  only once a newer one hosts it again. Machines that aren't yours, and
  yours that host nothing, aren't listed. `tag:krowk-host` is no longer
  read. In `krowk hosts --json`, `name` is now the machine's name on your
  device list rather than Tailscale's (`dnsName` is still Tailscale's), and
  rows also carry `device`, `os`, `thisMachine`, `hosting`, `direct` and
  `sessions`; `online` still means online on the tailnet.
- **The same-user check refuses to run on a tagged machine.** Tailscale
  names every tagged machine of a tailnet as one shared user,
  `tagged-devices`, so on a tagged host `KROWK_TAILSCALE_SAME_USER=1` would
  have let in any tagged machine and turned away your own. It now says so
  and offers no direct path; untag the machine, or leave the check off.
- **A synced session goes direct over Tailscale with no setup.** With
  Tailscale running on both machines, `krowk sync host` offers the direct
  path by itself: it fetches the registry's relay ticket public keys
  (`GET /v1/relay/ticket_keys`) at every hosting, so a viewer's session
  moves off the relay with no `KROWK_RELAY_TICKET_KEYS` file to write, and
  a key the registry rotates in reaches the next session without a
  reinstall. It keeps them in `~/.krowk/cache/` for a day, used only when
  the registry can't be reached. Admission is unchanged: only the
  registry's ticket and the device's signed challenge get in, and being on
  the tailnet admits nobody. When there is no direct path, the host says
  why in one line on stderr, such as `krowk: no direct path (Tailscale
  isn't running: it is Stopped); the session goes by the relay`, and the
  session goes by the relay. `KROWK_RELAY_TICKET_KEYS` still names the keys
  by hand, and wins over the fetched ones, for a stand-in registry.
- **The Gemini extension, the MCP registry entry and `@krowk/mcp` describe
  Krowk as a coding agent harness.** They used to describe a permalink
  uploader. Each now says that it's Krowk's publishing, for Gemini CLI or
  for any MCP client, and what it turns into links. With
  the Claude Code plugin's, they no longer say links unfurl in GitHub and
  Linear, which don't unfurl links. Those links unfurl in Slack and Basecamp;
  in GitHub and Linear, images show inline. The `server.json` here was over the
  MCP registry's 100-character description limit and didn't validate against
  its schema; it's within it now. `make release-check` and the release
  workflow now hold it to that limit, and the other descriptions to one line.
- **What you say in a session is shown in markdown, as answers are.**
  `` `code` `` is in the code colour, `**bold**` is bold, and links, lists,
  quotes and fenced blocks look as they do in an answer, all on the band of
  your prompt. Ctrl-Y still copies the prompt as you typed it.
- **Reading your synced sessions is signed by this machine's device key.**
  `krowk sync sessions`, attaching, `--resume` and the host now sign the
  calls that list a session, show it and list its chunks, as they already
  signed every write. Once the registry requires it, a copy of your API key
  without the device's key reads none of your sessions, not even their
  sizes and times. Two reads signed in the same millisecond on one machine
  are told apart by signing the second again.
- **The new-release notice speaks up only when the release is worth it.**
  A major release (before 1.0, a new middle number, like 0.12 → 0.13) is
  mentioned once and once more a week later, a minor release once, and a
  patch release never — unless a release you skipped has a security fix,
  which is mentioned once a day until you upgrade. In the agent it's one dim
  `Update:` row under the session header, never a banner, and Ctrl-O's
  session details always say whether a newer release is out. The agent
  never waits on the check: it uses the last answer and asks for the next
  one in the background. After other commands the line on stderr follows
  the same rules. `KROWK_NO_UPDATE_CHECK=1` still turns it all off.

### Fixed

- **A Mac with the Tailscale app can host over the direct path.** The app
  has no `tailscaled` socket: its LocalAPI is on 127.0.0.1 behind a token.
  On macOS, `krowk sync host` and `krowk hosts` now try the open-source
  `tailscaled`'s sockets, then the App Store app's `sameuserproof` file in
  its group container, then the standalone app's in `/Library/Tailscale`.
  `KROWK_TAILSCALE_LOCALAPI` names the app's LocalAPI by hand
  (`http://127.0.0.1:<port>` with `KROWK_TAILSCALE_LOCALAPI_TOKEN`, or the
  `sameuserproof` file's path); only loopback is taken.
  `KROWK_TAILSCALE_SOCKET` still names a socket, and wins over it.
- **A synced host no longer hangs on a relay link that stopped working
  without saying so.** If the relay kept answering heartbeats but acked none
  of what the host sent, viewers stopped receiving updates while the host
  kept writing into the void. The host now drops such a link once eight
  batches have gone unacked for ten seconds, joins the relay again, and
  resends what was missed.
- **`krowk devices add` no longer says "nothing was added" when the new
  device may have your key.** If the answer to the step that sends the key
  was lost and checking on it failed too, the pairing used to end as if
  nothing had happened, although the new device might hold your key
  without being on your list. Now the laptop goes on: it waits for the new
  device to confirm and adds it, or, if it never confirms, still lists it so
  `krowk devices remove` can take it off.
- **`krowk sync host` notices a device removed while it runs.** It used to
  check your device list only when it started, so a long-running host went
  on as before after you removed a device. It now reads the list again every
  minute. If another device was removed, it hosts the session again from
  the top, under the new list; if this device was removed, or the list was
  started over, it stops.
- **The installer says when another krowk would run instead.** If a krowk
  earlier on your `PATH` (an older install, or a build from source) would
  answer before the one just installed, the installer now names it, says
  its version, and how to fix it. Before, `krowk --version` quietly showed the
  old one.
- **Pairing refuses a malformed key exchange outright.** If the other side
  of `krowk devices add` / `krowk sync join` sends a degenerate SPAKE2 point
  (one of small order, or one spelled non-canonically), the pairing ends at
  once instead of carrying on. An honest device never sends one; this only
  closes the door on a misbehaving peer.
- **Running `krowk sync init --start-over` again says what it did.** While
  the old keys from a start-over are kept, running it again carries on that
  start-over (sealing any sessions left under the new list) and never begins
  a new one. It now says so, and that a new start-over needs
  `krowk sync recovery discard-old` first.
- **A new device can't take a name that only looks like one already on your
  list.** Adding or pairing a device is refused when its name reads like
  another device's: a Cyrillic `а` for a Latin `a`, full-width letters, or
  `1` or `I` for `l`. Each name in a removal or recovery review now names
  exactly one device.
- **A synced session moves to a new key when you host it again after
  removing a device.** A session published before you removed a device used
  to go on under the session key that device held, however often it was
  hosted again. Now the host first moves it to a new key, sealed under your
  current user key, which the removed device never had; a start-over does
  the same for the sessions it brings along. Everything written before
  still reads on all your devices. A host already running when you remove
  the device keeps its key until the session is next hosted. A session that
  was never moved is stored exactly as before and still opens on older
  krowk versions; one that was needs this version, and a viewer that
  opened it before the move has to open it again.

- **Copying from the TUI no longer drags the layout along.** Text in the
  transcript starts at the first column: a mouse selection of your prompt,
  an answer, a list or a code block comes without the two-column margin,
  the `▎` bar before your prompts, the padding inside code blocks or the
  spaces that filled a band to the edge. Code blocks are left for the
  terminal to wrap, so a long line of code copies as one line, the block's
  language sits on the row above the code, and tabs in code are four
  spaces rather than one. Prose still wraps between words, so a selection
  across a wrapped paragraph has a line break where each row ended:
  Ctrl-Y now offers the last answer, each code block in it and your last
  prompt, and copies the one you choose exactly as written, tabs included.
  In Ghostty, and in herdr, which is built on it, text from the first
  screen of a session used to copy with a break at every row the terminal
  had wrapped, because the prompt was kept at the bottom by moving the
  rows above it; the prompt now sits at the bottom from the start, the
  conversation filling the screen down to it, and nothing printed is ever
  moved.

- **Two quick Ctrl-Cs right after a prompt still print the resume line.**
  Leaving that fast could beat the session's start to the TUI, so krowk
  exited 130 without `krowk --resume <id>` although the host had already
  started the session. The TUI now reads what the host already sent before it leaves.

- **The prompt stays on the bottom row when the window grows taller**, in
  Ghostty and other terminals that add the new rows at the bottom.
- **What you said survives a narrower window.** Each row is banded only as
  wide as its text, so the band no longer wraps onto rows of its own; a row
  wider than the new window still wraps, as any text does.

## [0.12.1] - 2026-10-04

### Changed

- **krowk says what it is: a coding agent harness.** `krowk help`, the
  installer and the package descriptions lead with one session on any
  machine, model or agent; publishing to a permalink is one of the things it
  does. `sync` and `devices` move up to the `AGENT` heading in `krowk help`.
  The lean build, which only publishes, still calls itself that.
- **The installer writes the agent skill for every agent that reads one.**
  Besides Claude Code's `~/.claude/skills`, it writes `~/.agents/skills`,
  which krowk and Codex read, when that directory exists, and names every
  place it wrote on one line. Its next steps lead with `krowk`, `krowk login`
  and `krowk sync init`, then `krowk push`.

## [0.12.0] - 2026-10-04

### Added

- **`krowk sync attach` opens the TUI.** On a terminal, a session another
  machine runs is drawn as your own are: its history, then live. Prompts go
  from the prompt box, approvals are answered in the usual dialog, and Esc
  interrupts. The status line says whether the host is there (prompts wait
  for it when it is not) and whether the session comes by the relay or
  directly. `krowk --resume <id>` of a synced session opens it the same way.
  The host runs prompts from a viewer in the session's default mode, so
  `/mode`, `/model`, `/new` and `/sessions` say they are the host's, and a
  viewer allows a call once or for the session, never for the host's
  project. With `--json`, or stdout not a terminal, it prints stream-json as
  before.
- **`krowk sync init` sets up your device list, with a 12-word recovery
  kit.** It asks you to sign in again in the browser, then makes the list's
  first entry: this device and the recovery device the kit derives, with your
  user key wrapped to both. The kit's words are shown once on stderr ([Enter]
  when written down, [s] to skip) or written to `--save FILE`, 0600, and are
  never typed back. `--start-over` makes a new list; every other device on
  the old one stops syncing and asks to be paired again. Run from a device
  that holds your key, it keeps the old keys aside and seals the sessions it
  can open again under the new list; running it again (under another
  workspace's key, for that workspace's) goes through what is left, and
  `krowk sync recovery discard-old` drops the old keys when you say so. The 24-word recovery phrase is gone, and so is
  `krowk sync register`: a device is registered by being on the list.
- **`krowk devices remove NAME`** takes a device off your list and rotates
  your key away from it. It names every device the new key goes to before it
  asks, needs a fresh sign-in, and removes any device revoked on the dashboard
  in the same post, so no new key reaches one. `krowk sync status` offers to
  finish a dashboard Revoke. Your other devices take the new key at their next
  sync.
- **`krowk sync recover`** gets back in on a new machine from the kit's
  words, typed at a prompt that doesn't echo them or piped in. It verifies
  the list from its first entry, goes through every device on it with you to
  keep or remove, and only then wraps your key, to what you kept.
- **`krowk sync recovery new`** replaces the kit at once, with the old kit's
  words, or from any device when you have none. **`krowk sync recovery
  check`** tests the words against the list, locally. **`krowk sync status`**
  verifies the list against the head this device pinned, and says when there
  is no kit; so does the TUI's status line.

- **Pairing a device by a short code, in the library.** `krowk_client::pairing`
  holds both sides of `krowk devices add` as sans-IO state machines: an
  eight-character code (Crockford base32 less `0` and `1`, shown `XXXX-XXXX`,
  typed in any case with spaces and dashes ignored), SPAKE2 in asymmetric mode
  bound to the peer kind, the person and both device ids, and key confirmation
  both ways before the new device's name is shown or anything is posted. One
  failed step ends the pairing, and the new device's code is consumed by the
  attempt, so a hostile registry gets one guess against each side. The SPAKE2 crate is held to magic-wormhole's vectors. Nothing
  calls it yet.
- **The client crypto for devices you own**, not yet wired to any command:
  a user key per person with generations, each wrapping the one before; a
  12-word recovery kit that derives a recovery device; and a signed,
  chained device list that every client verifies against the head it last
  saw, refusing an older or forked list and any removal of the recovery
  device. Only the current kit can replace the kit, or any device when there
  is none.
- **`krowk devices add` and `krowk sync join` pair a machine by a short
  code.** `add` shows `XXXX-XXXX`, valid ten minutes and once; `join` on the
  new machine takes it at a prompt, never as an argument. Both machines check
  the code, the paired one asks `Add '<name>' (<os>) to your devices? [Y/n]`,
  and the new machine keeps the user key only once the chain it was sent
  adds exactly its keys. A wrong code, or any failure on the new machine, a
  dropped connection included, ends the pairing and asks for a new code. A
  machine that was sent the key but never confirmed it is still listed, so
  `krowk devices remove` can take it off; ^C on `add` ends the pairing.
- **`krowk sync host` seals under the device list as the registry has it
  now,** extended from this machine's pin, and refuses when the registry
  cannot be asked, rather than sealing under a list a removal left behind.
- **The stand-in registry holds devices you own.** `krowk-devregistry` serves
  a person's signed device list (verified on every post by krowk-client's own
  verifier), the user key wrapped to each device, keys bound to one device,
  a fresh sign-in stamp, and the pairing mailbox: one live pairing per
  person, ten minutes, ended by the first step out of turn. The device
  approval endpoints answer `410 sync_reset`.
- **Releases are signed, come with an SBOM, and are proven reproducible.**
  Each release carries `checksums.txt.sigstore.json`, a keyless Sigstore
  signature over the checksums of every archive, bound to the release
  workflow at that tag, and a CycloneDX SBOM of the full and lean builds,
  each signed the same way. Before anything is published, the release builds
  Linux x86-64 a second time on another runner from another path and stops
  unless every binary matches byte for byte. The npm packages carry npm
  provenance. `SECURITY.md` says how to verify a download and rebuild one.

- **`SECURITY.md`**: where to report a vulnerability (security@krowk.com),
  what happens then, what is in scope, and every network call krowk makes
  without being asked. krowk has no telemetry and no crash reporting.

- **`cargo deny` on every pull request and at every tag.** A dependency
  with a RustSec advisory, a licence outside `deny.toml`'s list, or a
  source other than crates.io fails CI and stops a release.

- **`krowk sync attach` answers approvals and steers the turn.** Besides
  prompts, a line typed on its stdin can be `/approve REQUEST_ID`,
  `/allow-session REQUEST_ID` or `/deny REQUEST_ID`, answering the tool call
  an `approval.requested` line names, `/interrupt`, which stops the running
  turn, or `/steer TEXT`, which adds to it. Each `approval.requested` line
  carries its `requestId`, and stderr says which command answers it. Any
  other line starting with `/` goes as a prompt, so skills and paths still
  work, and `//TEXT` sends `/TEXT`. `krowk help sync attach` lists them.

- **A synced session goes direct over Tailscale when it can.** `krowk sync
  host` reads this machine's tailnet address, MagicDNS name and LAN address
  from the local `tailscaled`, listens there, and names the addresses to
  each viewer inside the sealed channel. A viewer tries them all beside the
  relay and moves onto the first that passes the same ticket, challenge and
  handshake the relay does, mid-session and without losing a frame; if the
  direct path goes, or its welcome is more than three seconds late, it
  falls back to the relay by itself and tries again later, less often each
  time nothing is found (10 seconds, doubling to 5 minutes). `krowk sync attach` prints the path in use (`sync.path`: `relay`,
  `direct over Tailscale` or `direct over LAN`). Being on the tailnet lets
  nobody in: direct paths are on only with the registry's ticket keys in
  `KROWK_RELAY_TICKET_KEYS`, and `KROWK_TAILSCALE_SAME_USER=1` also turns
  away a connection from another tailnet user. The LAN address is offered
  only with `KROWK_DIRECT_LAN=1`, and never with the same-user check.
  `krowk hosts` lists the
  tailnet's machines tagged `tag:krowk-host`.
- **A file a session publishes now says what made it.** Besides the session
  (`krowk.session`), each artifact `publish` pushes records the engine that
  ran the turn (`krowk.engine`: `krowk`, `claude-code` or
  `codex-app-server`), the model (`gen_ai.request.model`) and its provider
  (`gen_ai.system`), so its card on krowk.com can link back to the session
  with a `krowk --resume` command. A subagent's file names the subagent's
  model. Nothing from the session's log is sent; the session id, engine,
  model and provider are, in the clear, even for a synced session.
- **A session running on one machine can be watched and steered from
  another.** The host keeps the session's lease, renewing it every 20
  seconds, streams it over the relay sealed end to end, and writes its log
  to the registry as sealed chunks with a checkpoint to attach from.
  Another of your machines attaches from the latest checkpoint in well
  under half a second, follows the session live, and can prompt it, steer
  or stop it, and answer its approvals. When the host is away the other
  machine is read-only, and a prompt typed there waits and runs when the
  host is back. A dropped connection resumes by itself with nothing lost.
  Neither the relay nor the registry ever sees the session's content.
  `krowk sync host <session>` syncs a session of this machine, `krowk sync
  sessions` lists what another machine can open, and `krowk sync attach
  <session>` — or `krowk --resume <session>` on a machine without the
  session's log — follows it there. The relay is `KROWK_RELAY_URL`, or
  `krowk relay serve` on this machine.

- **Sync calls that act as this machine are signed by its own key.**
  Registering or approving a device, a lease call, writing a session or
  its log, and asking for a relay ticket now carry `X-Krowk-Device`,
  `X-Krowk-Timestamp` and `X-Krowk-Signature`, an Ed25519 signature by
  this machine's signing key. The registry refuses them unsigned, signed by
  another key, more than five minutes off its clock, or sent twice, so a
  workspace API key alone can no longer act as one of its devices. A
  clock more than five minutes out makes these calls fail with
  `signature_stale`.
- **A file a session publishes now says what made it.** Besides the session
  (`krowk.session`), each artifact `publish` pushes records the engine that
  ran the turn (`krowk.engine`: `krowk`, `claude-code` or
  `codex-app-server`), the model (`gen_ai.request.model`) and its provider
  (`gen_ai.system`), so its card on krowk.com can link back to the session
  with a `krowk --resume` command. A subagent's file names the subagent's
  model. Nothing from the session's log is sent; the session id, engine,
  model and provider are, in the clear, even for a synced session.
- **Setting up sync now registers this machine's relay signing key.**
  `krowk sync init`, `recover` and `register`, and `krowk devices approve`,
  send the public half of the signing key beside the device key, and `krowk
  sync join` sends it with the approval request, so the approval registers
  it. krowk's hosted relay uses it to tell this machine's connections from
  anyone else's. The key is set once: a different one for the same device
  is refused (`signing_key_mismatch`).
- **The code `krowk sync join` shows to approve a machine changed.** It
  now covers both of the new machine's keys, so a request that copied its
  device key with someone else's signing key shows a different code, and
  `krowk devices approve` approves only the one request whose code is
  exactly the one you typed. Only one approval request per machine may
  wait at a time.
- **Relays admit devices on tickets the registry signs.** A device joins
  a relay with a short-lived ticket, which comes with the session's lease
  for the host and on request for a viewer. `krowk relay serve` now takes
  `--ticket-keys FILE`, the registry's ticket-signing public keys, instead
  of `--roster`. The ticket travels in the `X-Krowk-Ticket` header of the
  WebSocket upgrade, and a connection without a good one is turned away
  before it takes any room on the channel, so a flood of connections
  cannot keep a session's devices off it.
- **`krowk relay serve --state DIR` keeps each channel's fence across
  restarts.** It is required when `--addr` is reachable from the network,
  like `--origin`, so a restart never lets a machine that lost the lease
  host again. On loopback the relay may keep it in memory.
- **A relay keeps development sessions apart from production ones.**
  A relay join now says which it is, `env` "production" or "development",
  and `krowk relay serve` gives each its own channel of a session, so a
  developer's session never shares a relay buffer or a viewer with a
  user's. krowk says "development" for a debug build, for
  `KROWK_ENV=development`, or for any registry but `api.krowk.com`.
- **`krowk relay serve` runs a relay of your own.** It carries a synced
  session between the machine running it and the devices watching it, and
  only ever sealed bytes: it refuses anything not encrypted, and never
  stores it. A device joins by signing the relay's challenge with a new
  per-device signing key (`signing.json` in krowk's home, made the first
  time it is needed); only the machine holding the session's lease may
  host it. A device that reconnects picks up where it left off from the
  relay's short buffer, and the relay answers heartbeats itself, so a busy
  or quiet host never looks gone. It listens on 127.0.0.1:7790 unless
  `--addr` says otherwise; an address reachable from the network also
  needs `--origin`, the URL devices dial it by, and the banner says it is
  open. Nothing connects to it on its own yet; the host daemon and the
  terminal will once syncing sessions lands. `krowk help --all` lists it.
- **A synced session's log can now be stored, encrypted, in the registry.**
  The machine holding a session's lease seals each piece of the log on its
  own side and uploads it straight to storage. Each piece is numbered,
  names the lease it was written under, and is chained to the piece before
  it, and the last one is marked. A device reading the log back refuses a
  piece that is repeated, out of order, missing, or spliced in from another
  machine's copy of the log, and can tell a finished log. A piece is
  refused unless it comes with the lease's current token, and one a
  previous lease holder left half-uploaded is replaced rather than blocking
  the log. Pieces are at most 64 MiB. The registry and storage only ever hold the sealed bytes.
  The pieces count on your workspace's storage meter, and never show up in
  `krowk uploads list`, on a card, or anywhere else a push's artifacts do.
  Nothing writes them yet on its own; the host daemon will once syncing
  sessions lands.
- **A device the workspace's owner revoked by resetting sync can come back.**
  Run `krowk sync register` on it after the reset. The fix line on a
  `device_revoked` refusal now says so, where it used to point at
  `krowk sync recover`, which could not help.

- **Add a machine to sync by approving it from one that already syncs,
  with no recovery phrase.** On the new machine, `krowk sync join` shows a
  32-character code and waits. On a machine that already syncs, `krowk
  devices approve` asks for that code, shows which machine it belongs to,
  and hands the account key over, encrypted to the new machine's key, once
  you say yes. The new machine then asks for the account key id `approve`
  printed (or takes it as `krowk sync join <id>`), asks you to confirm, and
  keeps nothing unless the ids match. Read that id off your other machine,
  never from an error message or a web page. Both commands need a person at
  a terminal: an agent told to run them is refused. `krowk devices list`
  shows the workspace's machines and the account key id this one holds.
  All of it needs a key to a Pro workspace; on a free one the commands
  refuse with a fix line. `krowk sync init` and `recover` still work with
  no account, on a free plan, or with the registry unreachable: the keys
  stay on this machine, and `krowk sync register` registers it later. With
  a Pro key they register this machine themselves, and `recover` then
  refuses a phrase that restored a different account key from the
  workspace's, which is how a mistyped word that happens to pass the
  checksum is caught. `--name` (or `KROWK_DEVICE_NAME`) sets what the device
  list calls this machine instead of its host name.
- **`krowk sync init` sets up the end-to-end encryption keys sync will
  use, and shows your recovery phrase.** It makes a key for this machine
  and an account key, prints the account key as 24 words, and keeps it
  only once you type the words back (they are not echoed). Write them
  down, with the key id shown beside them: krowk never stores the phrase
  and cannot show it again, and it is the only way back to your sessions
  if every device is lost. On another machine, `krowk sync recover` takes
  the 24 words — typed at its prompt, or piped from a file (`< phrase.txt`),
  never with `echo`, which keeps them in your shell history — restores the
  same account key there and shows its key id; if the id differs, a word
  was wrong, and running `recover` again with the right words replaces it. The keys
  stay in krowk's home, `device.json` and `account-key.json`, both
  `0600`, and the wrapped account key opens only with that machine's own
  device key.
- **The host daemon can serve its sessions over a WebSocket on this
  machine**, the transport other devices will reach it through once the
  relay lands. It is off unless `KROWK_HOST_WS` or `host.websocket` in
  `config.json` names a loopback address (`127.0.0.1:7788`; port `0` picks
  one, and `krowk host status` shows it); anything but loopback is
  refused. A client proves it is you with the token in `host.token` beside
  the daemon's socket, which is new each time the daemon starts. The
  frames are the unix socket's, sent in compressed batches.
- **The TUI's sessions now run in the host daemon, so closing the
  terminal no longer ends them.** Bare `krowk` starts the daemon if none is
  running and runs every turn there. When the window closes mid-reply, the
  turn keeps going. Reopen `krowk` in the same directory and it tells you
  which session is still running; `krowk --resume <id>` (or
  `/sessions <id>`) then shows what happened while you were away and
  follows the rest live. Several TUIs can follow one session and see the
  same reply. `/connect` updates the daemon's providers too. Set
  `KROWK_TUI_HOST=local` to keep the TUI's sessions in its own process, as
  before. `krowk host stop` stops the daemon once no turn is running.
- **A session can outlive its terminal: `krowk -p --daemon` runs the turn
  in a per-user host daemon.** The first `krowk` that needs the daemon
  starts it in the background; it listens on a private unix socket
  (`$XDG_RUNTIME_DIR/krowk/host.sock`, or under `$TMPDIR` on macOS) and
  exits after ten idle minutes with no session running — `host.idleMinutes`
  in `config.json`, or `KROWK_HOST_IDLE` in seconds, changes that. Kill the
  process or close the terminal mid-turn and the turn goes on; `krowk host
  attach <session>` shows it — what it has done so far, the reply being
  typed, then the rest live — and any number of clients can follow one
  session and see the same events. `krowk host status` says whether the
  daemon runs and what it holds. The daemon asks nobody whether to trust a
  repository, so a backend runs there only once it is trusted. The TUI
  still runs its sessions in its own process for now.
- **`krowk host enable` keeps the daemon running on an always-on machine**,
  as a systemd user service on Linux or a launchd agent on macOS, with no
  idle exit; `krowk host disable` stops and removes it. A service has no
  shell variables, so give it keys with `krowk connect` rather than an
  exported `ANTHROPIC_API_KEY`.

### Changed

- **A synced session opens on one line, not the splash.** `krowk sync
  attach` draws the session's history, then `⇄ Attached to "<title>" on
  <host>` (or `Attached to <host>` for an untitled session) — or that the
  host is away and prompts wait — with the host named as the device list
  names it. The status line says the host in
  a glyph and its name: `● <host>` there, `○ <host>` away, `◌ <host>`
  connecting.
- **`krowk sync attach --json` ends when its stdin does,** once every
  command sent has been answered. Before, it ran until interrupted.

- **Nothing asks you to sign in again in the browser any more.** Starting
  over, `krowk sync recovery new`, `krowk devices remove` and `krowk sync
  recover` use the key you're signed in with; a browser login opens only
  when there is none, and still says what it is for.
- **Sync's device and pairing calls are under `/v1/users/:user_id`.** The
  device list, its append and start-over (`…/devices`, `…/devices/reset`),
  a device's wrapped user key (`…/devices/:id/key`) and the person's one
  pairing (`…/pairing`), for the user the key names. The payloads are the
  same; the stand-in registry answers the new routes.

- **Synced sessions are sealed under your user key.** `krowk sync host`
  seals a new session's key under the newest user key generation this machine
  holds, and records the generation in the wrapped key, which stays 74 bytes.
  `sync attach`, `sync sessions` and `--resume` open any older generation down
  the chain of wraps. A machine holding only an older generation, such as one
  removed before a rotation, can't open a newer session, and is told which
  generation it would need. The user keys a machine holds live in
  `user-keys.json` (`0600`, wrapped to its device key, replaced by rename),
  and a save never drops an older generation's wrap it already holds.
  Each session's record is signed by the machine that published it. Every
  machine that opens a session — `sync host`, `attach`, `sessions` and
  `--resume` — checks that signature against your verified device list
  (`device-list.json`), so any machine of yours can take a session up again,
  and a record no device of yours signed opens nowhere. A session published
  by a machine since removed from your devices still opens to read, but no
  machine hosts it again: start a new one.
  Sessions sealed under the account key no longer open: clean break. No
  command puts a user key or a device list on a machine yet, so these
  commands say it holds none until adding a device does.
- **The client protocol's types live in `krowk-client`.** The commands,
  events and log lines, and the daemon's 28-byte frame header, are
  declared in the crate the desktop app and the phones will link, which
  pulls in no engine, tokio or reqwest; `krowk_harness::protocol`
  still names the same types. The generated JSON Schema is unchanged.
- Leaving the TUI takes two presses, as in Claude Code, so one stray key no longer ends a session. On an empty prompt, Ctrl-C or Ctrl-D shows "Press Ctrl-C again to exit" (or Ctrl-D) under the prompt, and the same key again within 1.5 seconds quits.
- The TUI's prompt sits on the same band as your messages in the chat, edge to edge across the terminal with an empty row either side, instead of between two rules. The arrow and text stay where they were. The status line lines up with the arrow, with an empty row under it, and the working line reads "12s · esc to interrupt".
- Keys the TUI suggests stand out: in hints, the help menu, the status line, approvals and questions, each key (`esc`, `enter`, `y`, `ctrl-g`, `?`) is white instead of grey like the words around it.

### Removed

- **`krowk devices approve` and the 32-hex device code.** Pairing by a short
  code replaces them; `krowk sync join` takes no argument.

### Fixed

- **A krowk session has one id.** `krowk sessions` listed a krowk session
  under an id of krowk.db's own, which `krowk sync host` refused as no
  session. A session is now stored under its log's id, the one `sync host`
  and `--resume` take; `sync host` also takes the id an older store listed
  it under (`krowk sessions rebuild` relists those under their log's id).
- **`krowk sync init` warns about a skipped recovery kit once**, where you
  press [s], rather than again in the line after it.
- **Sync reaches the hosted relay.** `krowk sync host` and `krowk sync
  attach` could not dial a `wss://` relay, so with `KROWK_RELAY_URL` set to
  `wss://relay.krowk.com` the host was never on it: a viewer replayed the
  history but saw nothing live, and its prompts stayed queued. They now dial
  it over TLS with the same trust as every other connection krowk makes, and
  say on stderr why, once, when the relay cannot be joined.
- **`KROWK_RELAY_URL` is no longer needed for krowk.com.** Signed in to the
  production registry, `krowk sync host` and `krowk sync attach` dial
  `wss://relay.krowk.com` by default; a stand-in or custom `KROWK_API_URL`
  keeps the local relay, and `KROWK_RELAY_URL` still overrides both.
- **A host the relay let go joins again.** When the relay dropped `krowk
  sync host`'s link without the close reaching it, or the host was stopped
  or asleep longer than the relay keeps a silent link, the host stayed off
  the relay with no error while viewers showed it gone. It now joins again
  at once, and says why on stderr.
- **A prompt sent as the host went away runs when it is back.** A viewer
  that sent a command the host never received, because its link was lost
  just then, now sends it again when the host returns. The host runs it
  once.
- **`/name` loads the skill on every agent, not only krowk's own.** A skill
  picked from the TUI's slash menu reached Claude Code or Codex as a bare
  `/implement`, and a vendor that did not have that skill answered that there
  was no such skill. krowk now loads the skill's instructions itself and sends
  them ahead of your words, whichever agent runs the session.
- **Skills installed with `npx skills` are found.** krowk reads
  `~/.agents/skills` and `.agents/skills` from the repository's root down to
  the working directory, beside the `.claude/skills` it already read, so a
  skill in the shared directory is listed and can be used with `/name`.
- **A viewer that moves to the direct path mid-session keeps receiving
  the session.** The direct listener replays from where the viewer was when
  it started looking for the direct path. The viewer had already opened
  those batches through the relay, so it never acked them, and once the
  listener's window filled, no further event reached the viewer, though
  its own prompts and their acks still went through. An approval request
  waiting while the viewer moved is now shown once, not once per path. A
  command still running when the viewer moved is answered on the path the
  viewer is on now. A host that reconnects to the relay no longer drops the
  viewers on its direct path.
- **`krowk sync host` no longer hangs on a session this machine does not
  have.** It used to take the session's lease and then wait, silent, until
  interrupted; it now fails at once with `no_session` and how to start one,
  before writing anything to the registry. A bridge that stops by itself
  for any other reason also ends the command then, saying why.
- **A turn sent the moment the host daemon starts no longer stalls every
  other session.** The daemon waited on its thread for the TLS setup a
  turn's first request needs, and read a new directory's configuration
  there too; both now happen off it, so streams and heartbeats keep going.
  A TLS setup that fails once is tried again, rather than failing every
  turn until the daemon restarts.
- **A turn caught up after its client fell behind no longer loses its
  answer.** A terminal or phone that stopped reading, and was caught up
  from where it stood just as the turn ended, could get the typing and the
  end of the turn but not the finished answer. It now always gets it.
- **A terminal whose connection to the host daemon drops mid-turn picks the
  turn up where it left off.** It reconnects and follows on from the last
  thing it had, with nothing shown twice and nothing skipped, instead of
  reporting the turn lost. A model switch caught up by another terminal
  also no longer shows up twice.
- **`krowk host stop` straight after a turn keeps that turn on disk.** The
  daemon waits for the turn's log to be flushed before it exits, for up to
  ten seconds. Stopped by SIGTERM or Ctrl-C, it first interrupts the
  running turns, a turn still starting included, so each is logged as
  interrupted and flushed too. The waits add up: up to ten seconds for the
  turns to end, ten for each backend to close, and ten for the flush. A
  second SIGTERM or Ctrl-C exits at once. A prompt sent while it exits is
  refused rather than lost, an idle exit's included.

- **A terminal suspended while it follows a long session no longer grows
  the host daemon's memory.** The daemon keeps a few megabytes for each
  client that stops reading, then drops what it held and, once the client
  reads again, sends what it missed from where it stopped — nothing twice,
  nothing lost. `krowk host status --json` counts the bytes waiting for
  clients and how often one was caught up.
- **A slow disk no longer stalls every session in the host daemon.** Each
  event a turn logs, and its context record, is written off the thread all
  sessions and heartbeats share, and still before any client sees it.
- Quitting the TUI is instant. On a Claude Code model it took most of a second, waiting on Claude Code to flush its telemetry as it exited; krowk now starts Claude Code with telemetry off (an instance can turn it back on by setting `DISABLE_TELEMETRY` in its `env`). The screen is also handed back before anything else is tidied up, and the session is saved into `krowk sessions` after each turn instead of on the way out, so leaving has nothing left to wait on. A quit now takes about 30 ms, down from 0.9 s.
- A session resumed in the TUI shows what it has cost so far. On a model models.dev has no price for yet, such as a new Claude through Claude Code, the status bar showed `$—` until the next turn ran; it now counts what the backend reported for each past turn, the way the live figure does.

## [0.11.2] - 2026-09-29

Code in the TUI is in colour, and the chat is calmer: your messages stand
on a band of their own, and running calls no longer make it jump.

### Added

- Code in the TUI is in colour. A fenced block in an answer is highlighted by its language, on a faint band across the width with a row of it above and below; its ```` ``` ```` fences are no longer shown, and its language is named at the right of the band's top row. Long lines break at the width and keep their spacing. A file a call writes shows its first lines, highlighted, under the call, and, in a terminal with 24-bit colour, an edit's removed and added lines are highlighted on muted red and green bands (GitHub's dark-mode tints) that keep the code readable. The colours are the terminal's own, so they follow its theme.

### Changed

- What you say in the TUI is shown on a faint grey band across the width, with a thin blue bar down its left edge and an empty row of it above and below, in normal weight rather than bold after a `❯`. Your messages are easy to find when scrolling back, and long ones read as text rather than as a heading.
- A prompt sent in the TUI is shown the moment you press Enter. Before, it appeared only after krowk had chosen the model, read its key and started the backend, which could take a noticeable moment.
- In the TUI, a read, search or command that runs while earlier ones are counted on one line (`◆ Ran 3 commands, searched for 2 patterns`) stands under that line as a branch, with the bullet orange until it is back. The chat no longer jumps as each call finishes and is taken into the count.

## [0.11.1] - 2026-09-29

Answers in the TUI are easier to read: markdown tables are drawn as tables,
and lists hang under their text.

### Added

- The TUI draws markdown tables in an answer the way psql does: indented, with a blank line either side, a bold header, and dim lines between the columns and under the header, but no box. Each cell is in the answer's markdown and wraps inside its column, aligned as the delimiter row says; once a row wraps, rows get a rule between them. On a screen too narrow for the columns, each row is shown as a record of `Header │ value` lines. A table is held while it streams and drawn once it ends.
- Lists in an answer are easier to read in the TUI: a wrapped item's rows line up under its text rather than under its bullet, a list is indented two columns from the text around it, and a nested list is indented by its depth with its own bullet (`•`, `◦`, `▪`). Markers are washed so the text leads: numbered lists (`1.`, `1)`) keep their number, a task list's `[ ]` and `[x]` show as `☐` and `☒`, and a line that goes on under an item lines up with it. A quote's `│` runs down every row it wraps onto.

### Changed

- `@krowk/cli` on npm describes krowk as the coding agent it carries, with publishing as one of the things it does; `@krowk/mcp` says it publishes from any agent. The build-it-yourself line (npm launcher, `prompt.md`) installs the full build (`--features harness`) rather than `sessions`, which left the agent out. The Claude plugin's manifest version, stuck at 0.8.2, is 0.11.0.

### Fixed

- A blank line in an answer no longer goes missing in the TUI when the text streams in with a chunk ending right after it, which ran a heading or a label into the list or paragraph under it.
- A finished todo is `☒`, not `☑`: `☑` has an emoji form, so many terminals drew it larger than the `☐` beside it.

## [0.11.0] - 2026-09-28

krowk is a coding agent now. Bare `krowk` opens its TUI, `krowk -p` runs it
headless, and it runs on an API key or on the Claude and ChatGPT
subscriptions you already have.

### Upgrading

- **Everything krowk keeps moves to `~/.krowk/`**, on the first run after
  upgrading. Config, keys, logins, named accounts, sessions and the price
  cache were spread over `~/.config/krowk`, `~/.local/share/krowk` and
  `~/.cache/krowk`. krowk moves your config and keys in one step, says so
  on stderr, and then deletes the old key files so no secret is left where
  a dotfiles repository may track it. Only krowk's own files are deleted,
  by name. Anything it does not move (the old `krowk.db`, a dev build's
  accounts) is named once with what to do. `XDG_*` variables no longer
  move anything; set `KROWK_HOME` (an absolute path) to keep it all
  elsewhere.
- **Run `krowk sessions rebuild` once.** Costs are now priced per turn by
  the model each turn ran on, and Claude usage is no longer counted once
  per content block (it overstated tokens and cost by about 1.8×).
  `sync` does not re-read sessions already imported.
- **JSON changes for anyone reading costs**: `sessions show` turns drop
  `cost_unknown` and gain `cost_usd` (null when unknown), `cost_source`,
  `model`, `provider` and reasoning and cache token counts. A session's
  `priced_cost_usd` is now `cost_usd`. `sessions` rows gain `unpriced`,
  and the import report gains `unpriced_models`.
- **The release ships two builds, and the installer picks.** The full
  build (agent, TUI, session store) keeps the archive name every release
  has used, so npm and `krowk upgrade` get it. The lean build,
  `krowk-lean_<version>_…`, is installed in CI and containers, and by the
  GitHub Action. `--full` / `--lean` (or `KROWK_LEAN=1` / `0`) choose;
  toolbox and distrobox count as containers, so pass `--full` there.
- **`krowk --help` fits on one screen.** Everything it used to carry is in
  `krowk help <command>`, `krowk help topics` and `krowk help --all`.
  `krowk help --json` keeps its shape.
- With `HOME` unset, krowk no longer uses a `.krowk` beside you as its
  home; commands that need one refuse with `no_home`. On Windows the home
  is `%USERPROFILE%\.krowk`.

### Added

- **The TUI.** Bare `krowk` on a terminal opens an inline prompt with the
  conversation in your terminal's own scrollback, so it scrolls, copies
  and searches like any output, over SSH and in tmux. Answers stream in
  light markdown with clickable links; tool calls are one quiet line each,
  with an edit's lines added and removed and a command's last line of
  output. Typing while a turn runs steers it; Esc or Ctrl-C interrupts.
  Shift+Enter (or Alt+Enter, Ctrl-J) adds a line, Ctrl-Y copies the last
  answer, Ctrl-Z suspends.
  - Commands: `/model`, `/mode`, `/settings`, `/connect`, `/disconnect`,
    `/sessions` (or `/resume`), `/new` (or `/clear`), and your skills.
  - A two-row status line: model, device, task and subagent counts, then
    the branch, its pull request as a link, and the cost. The branch
    follows the agent into the worktree it works in.
  - `tui.contentWidth` sets the column the conversation reads in:
    `prose` (80, the default), `prose-wide` (120) or `full-width`.
  - The window title and herdr show whether it is waiting, working or
    needs your yes.
- **`krowk -p "…"` runs the agent headless**, with `--output-format
  text|json|stream-json`, `--resume <id>`, `--model <instance>/<model>`,
  `--effort` and `--permission-mode`. It never waits on a question: a call
  its rules do not allow is refused, and the model is told why.
- **Every major model, on a key or a subscription.** Native engines for
  Anthropic, OpenAI (Responses API), xAI, OpenRouter and any Chat
  Completions server, plus a SuperGrok subscription. `--model claude/…`
  drives your own Claude Code on your Claude subscription, and
  `--model codex/…` drives OpenAI's `codex app-server` on your ChatGPT
  subscription. krowk never reads either vendor's login; their own CLIs
  sign in. A bare `--model sonnet` runs on whichever instance is ready
  here, and when a key and a subscription could both run it, krowk asks
  you to pick (`ambiguous_model`) rather than guessing.
- **`krowk connect` and `krowk disconnect`** sign providers in and out by
  vendor and method, with as many accounts as you like (`--name work`),
  and the TUI does the same with `/connect`. The first connection becomes
  the default model. An API key can be stored in
  `~/.krowk/credentials.json`, or as a `$VAR` or `!command` reference.
  `krowk providers rename` renames an instance and everything that names
  it.
- **`krowk status`** says which providers can run a turn here and the one
  command that fixes each of the rest. `providers list` and `doctor` use
  the same check.
- **Switch model, instance or engine mid-session without losing the
  thread**, with `/model` or `-p --resume … --model …`. Between accounts
  of the same vendor, krowk moves the vendor's own transcript across.
- **Rate limits are detected on every engine**, and a limited turn ends
  with an offer to continue on another instance. `"rollover": "auto"`
  with a `rolloverOrder` does it by itself; it is off by default.
- **Claude Code's setup works as it is.** Permission rules
  (`permissions.allow`, `ask`, `deny` in Claude Code's syntax), `AGENTS.md`,
  `CLAUDE.md` and Cursor rules, `SKILL.md` skills, command hooks, and agent
  definitions in `.claude/agents/` are all read. A deny rule wins in every
  mode. A repository's own allow rules, hooks and agents count only once
  you trust it, and krowk asks before Claude Code or Codex runs in a
  repository you have not trusted.
- **Permission modes**: `default`, `acceptEdits`, `plan`,
  `bypassPermissions`, and `unhinged`, which runs everything with no
  approval. The TUI asks before a call its rules do not allow: once, for
  the session, or for the project.
- **Tools in the model's own edit format**: `read`, `write`, `grep`,
  `glob`, `bash`, and `str_replace`, `apply_patch` or `search_replace` by
  model family. The file tools stay inside the working directory and out
  of `.git`, `.claude`, `.codex` and `~/.krowk` unless you allow it.
- **Subagents**, several at once on a cheaper model by default, each a
  session of its own under its parent. Ctrl-G lists them and `x`
  interrupts one. Claude Code's background agents are followed too.
- **`todo_write`**, a todo list the agent keeps, counted in the status
  line and shown with Ctrl-T.
- **`publish`**: the agent can push screenshots, diffs and logs as krowk
  artifacts, attached to a krowk run for the session.
- **Budgets**: `--max-usd` and `--max-tokens` stop a session before the
  call that would pass the limit, subagents included (exit 4,
  `budget_exceeded`). `krowk sessions budget` checks any imported session
  the same way, for use in a hook.
- **Native sessions are logs you own**, JSONL under `~/.krowk/sessions/`,
  listed in `krowk sessions` beside imported ones.
- **Provider usage ledgers**: drop a provider's per-request usage export
  in `~/.krowk/ledger/` and imports reconcile it against your transcripts,
  so a request your agent gave up on but was still billed for shows up.
- `krowk login`, `logout` and `whoami`, short for your krowk account.
- `krowk doctor` reports how old the model prices are.

### Changed

- A missing price reads `—`, never $0, and every listing says where the
  rates came from. Costs under a cent print to three significant digits.
- Claude turns keep thinking tokens apart from output, and opencode
  subagents are linked to their parent session.
- `sessions` lists in about 25 ms with a full price cache (was about
  80 ms).

## [0.10.0] - 2026-09-24

krowk is written in Rust now, and it can read your agents' sessions back.

### Changed

- **krowk is written in Rust.** The commands, flags, JSON, error codes and
  exit codes are the ones 0.9.0 had: every recorded case of the Go build
  passed against the Rust one before the Go build was removed. What you
  notice is the size and the speed. `krowk` is 4–5 MB depending on the
  platform (was ~14 MB) and `krowk-mcp` about 2 MB (was ~7 MB). On 707 real
  sessions, `sessions import` takes ~10 s where the Go build took ~14 s, and
  `sessions` lists in 12 ms where it took 23 ms.
- Linux builds are static (musl), so they run in a container with any libc
  or none. macOS and Windows builds are native, as before.
- **The repository is `krowkcom/krowk`** (was `krowkcom/cli`). The old URLs
  redirect, so an installed krowk keeps upgrading, `install.sh` keeps working
  from its old address, and `uses: krowkcom/cli@v0` still resolves. Point new
  workflows at `uses: krowkcom/krowk@v0`.
- From source it is `cargo install --locked --git https://github.com/krowkcom/krowk --features sessions krowk`
  rather than `go install`.
- The GitHub Action installs the release of the repository it was taken
  from, so a fork's action installs the fork's releases.
- Where the two builds differ, it is wording rather than contract:
  human-readable text, key order and escaping in JSON (`<` is written as
  `<`, not `\u003c`), and `doctor`'s `runtime` reads `rust <os>/<arch>`.

### Added

- **`krowk sessions`**: your agents' transcripts, on this machine, in one
  local store at `~/.local/share/krowk/krowk.db`. The files are private to
  you (0700/0600), and nothing leaves the machine.
  - `krowk sessions import --from <claude|cursor|opencode|all>` reads Claude
    Code, Cursor and opencode transcripts into the store. Running it again
    inserts nothing new, so re-running is how you keep the store current.
    `--dry-run` counts without writing, and `--limit N` caps how many
    transcripts each source reads.
  - `krowk sessions sync` is the version for a schedule. It reads only the
    transcripts that changed since the last run, and refreshes the model
    prices once a day (`--no-network` skips that).
  - `krowk sessions` lists every session newest-first, with title, agent,
    model, turns, cost and recency; `--harness`, `--worktree`, `--limit`
    and `--all` narrow it. On a terminal it opens a picker.
  - `krowk sessions show <id>` reads one session back — turns, messages,
    tool calls with their results — from a full id, an 8-character prefix,
    or the agent's own session id. `--thinking` shows thinking in full.
  - `krowk sessions rebuild` deletes the store and re-imports everything:
    the fix when a store is from a version krowk no longer reads. It asks
    first on a terminal, and needs `--yes` anywhere else.
  - One import runs at a time per store; a second one says so at once
    (exit 6) rather than waiting or colliding.
  - Costs are priced from an embedded models.dev snapshot, and
    `krowk pricing refresh` fetches the current prices. A model krowk has
    no price for shows `—`, never 0.
  - `sessions` is not supported on Windows yet, and says so.
- `krowk doctor` reports the session store's health: its path, schema
  version and journal mode, with the command to run when it is not
  healthy.
- The installer no longer overwrites a Claude Code skill directory it did
  not write. It marks the directory it installs (`.managed-by-krowk-cli`,
  `.installed-version`) and refreshes only a directory carrying its mark,
  or an empty one; anything else it leaves alone and says why. A skill
  directory from an earlier installer, holding only its `SKILL.md`, is
  adopted on the next run. If you keep your own `~/.claude/skills/krowk/`,
  move it aside and re-run to have krowk manage it.

### Fixed

- **A git remote with credentials in it no longer reaches the run
  metadata.** A CI checkout clones from
  `https://x-access-token:<token>@github.com/...`, and that URL went into
  `vcs.repository.url.full` verbatim — and run metadata is public on every
  card. The user and password are now dropped. A token already pushed this
  way is on the cards it was pushed with: rotate it.
- The content type a push declares no longer depends on the machine. It came
  from the host's `mime.types`, so the same file could be declared
  differently from macOS and from Linux. krowk now carries its own table of
  the extensions agents produce. `.md` and `.markdown` are `text/markdown`,
  and a `.webm` without a video track is `audio/webm`; an extension outside
  the table is `application/octet-stream` everywhere.
- The installer's log names the repository it downloads from.

## [0.9.0] - 2026-09-06

### Added

- `krowk push --private` uploads where only your workspace can read it, and
  `krowk_push` takes `private: true` for the same thing. The image still embeds
  anywhere: a private artifact's bytes sit on the CDN under a key whose secret
  segment is the whole of the authorization, which is what lets GitHub, Jira or
  Slack — fetching an embed server-side and anonymously, carrying nobody's
  session — render it at all. What changes is the card. `krowk.com/a/{slug}`
  opens only for a signed-in workspace member and answers everyone else exactly
  as it answers a slug that was never minted, and the API read is gated the same
  way, so nothing unfurls a private link.

  It needs an API key and is refused rather than published without one: a
  keyless upload lands in the shared anonymous workspace, which nobody is a
  member of, so there is nothing for it to be private to. The refusal comes
  before anything is sent — an agent told afterwards that its `--private` was
  dropped would have already published the file.

- Every artifact now reports its own `visibility`, on every read, as a name
  rather than a flag. A visibility this build has not heard of is described by
  name and promised nothing, rather than being described as private:
  understating who can read an artifact is the dangerous way to be wrong about
  a privacy feature. `shared` is the visibility whose card a keyless holder
  of the link *does* see, via `share_url`; this build knows it, links it, and
  labels what it unfurls.

- A push that asks for a visibility now checks it was applied before it sends
  the bytes. A registry predating the field accepts the declare and answers
  without it, which is a silent downgrade to public — and once the bytes are on
  a CDN there is nothing left to refuse. Nothing is uploaded, and the artifact
  the declare made is a pending row that expires on its own.

### Changed

- Claiming is plan-aware everywhere krowk explains it. The registry now keeps a
  claimed artifact only when the workspace is on a paid plan; claiming into a
  free workspace moves the artifact and restamps a fresh 24-hour expiry, and a
  keyed upload into a free workspace expires in 24 hours just as an anonymous
  one does. The `expired` fix line, the claim breadcrumb, `krowk help`, the MCP
  tool description and the README no longer promise that a key alone keeps an
  upload. The stand-in registry behind `--dev` follows the same rules: a key
  with `free` in it is a free workspace, every other key is a paid one.

- A `.webm` or `.mkv` file carrying a video track is declared as video, never
  audio. Go's extension table answers `audio/webm` for `.webm`, so a screen
  recording uploaded on the extension alone landed as audio and previewed as
  audio. The uploader now sniffs the Matroska head for a video track and
  declares `video/webm` (or the `.mkv` video kind) when one is there; audio-only
  files keep the extension answer.

- The paste labels stop promising what a private card cannot do. `Paste into
  Slack, Basecamp — they unfurl the link themselves` is true of a public
  artifact and false of a private one, so a private push is labelled for the
  audience that can actually open it, and the breadcrumb that used to say "hand
  this link on — it is public and needs no key to read" says who it opens for
  instead. The markdown label still promises the image, because the image still
  renders. Human output names the visibility beside the size when it is not the
  public default, and `krowk uploads list` names it per row.

- `--format url`, and any `--destination` the registry's table says wants the
  bare link, warn on stderr when what they printed is a private card. That form
  exists to be unfurled and a private card unfurls nowhere, so
  printing one silently would be the same broken promise in a different place.
  The warning is on stderr rather than in the output, because the output is
  about to be pasted.

- The bundled stand-in registry (`go run ./internal/devregistry`) enforces the
  same contract, so a client developed against it behaves the same in
  production: visibility is declared, validated and served; a private artifact's
  metadata answers its own workspace and answers everyone else `404`; its card
  page is indistinguishable from a slug that never existed; its byte URL names
  neither the workspace nor the artifact; and `PUT /v1/artifacts/{slug}/visibility`
  moves an artifact between public, private and shared, re-keying the bytes and killing
  the old URL in every direction. A shared artifact carries `share_url`
  (`{origin}/a/{slug}?share=krowk_share_{24 base36}`) on every artifact
  response, null otherwise; entering shared mints a fresh token and leaving
  clears it; a keyless declare or visibility change naming shared is refused as
  `shared_needs_key`; and `GET /v1/artifacts/{slug}?share={token}` answers 200
  for the matching token and 404 for anything else.

  One behaviour it had wrong is fixed with it: a **public** artifact's metadata
  read is now scoped to no workspace, keyed or not — matching the registry,
  where a scope a reader escapes by dropping the `Authorization` header would
  protect nothing.

  Its `Idempotency-Key` digest is also now taken over the declared artifact as
  an object — the permitted parameters, canonicalized with keys sorted at every
  level — rather than over a list of fields somebody had to remember to extend,
  which is how `metadata` had fallen out of it. Two things follow that a field
  list could not express: a parameter left out stays distinct from one sent
  empty, and a client that re-serialized its own body between attempts gets its
  first answer back rather than a second artifact.

## [0.8.2] - 2026-08-29

### Added

- A spinner on the one thing krowk does that takes long enough to look hung. An
  upload of a few hundred kilobytes over a slow link is four seconds of a
  terminal that has printed nothing, which is indistinguishable from one that has
  stopped, so a single line on stderr says what is being sent and keeps moving —
  naming each file in turn when there are several. It is not progress and does
  not pretend to be: krowk hands the file to object storage in one request and is
  never told how much of it has landed, so a percentage would be a number krowk
  invented. It erases itself before the durable line is printed, so nothing about
  it reaches the scrollback and a transcript reads as though the wait never
  happened. Shown only when stderr is a terminal and the answer is prose:
  `--json`, `--quiet`, `--destination`, the paste formats and any piped stream
  are read rather than watched, and escape codes in a captured file help nobody.

### Changed

- Human output now reads as a person would say it, while the JSON envelope keeps
  every code and every fix string exactly as it was — agents parse the envelope,
  and none of this reaches them.
  - A failure leads with the fix as a sentence rather than with the wire code:
    `✗ Re-encode below 100 MB or push frames separately.` where it used to open
    on `artifact_too_large`. The code is still there, dimmed, one line down and
    in the envelope; a command the fix names is pulled onto its own line so it
    can be copied rather than picked out of prose, and a fix that names two
    things to do says both, one per line.
  - A success reads as a confirmation rather than as the record read back at
    somebody who already knows what they pushed:
    `✓ Uploaded shot.png → https://krowk.com/a/art_2e1d`, with the size, the run
    and the expiry dimmed on the line under it. `claim`, `uploads delete` and
    `runs start` / `runs finish` got the same treatment — `✓ Took art_2e1d down`,
    `✓ Finished run run_7f`, and no wire timestamp read out at a person.
  - An expiry is said the way somebody would say it out loud: `expires tomorrow`
    rather than `expires in 24h`, counted in midnights and in the reader's own
    zone, so an upload at eleven at night expires tomorrow however few hours that
    is. The MCP server still prints the exact duration, since an agent does
    better with a number.
- `krowk help` is now laid out for reading rather than for completeness: the
  commands are grouped under `PUSH & PASTE`, `RUNS`, `UPLOADS` and
  `ACCOUNT & SYSTEM` in two aligned columns, under a `USAGE` block that leads
  with the one command that matters, and it closes on what to type next. The
  groups are written down once and filled from the same catalog `krowk help
  --json` is rendered from, so a command cannot exist in one and not the other.
  The machine surface is unchanged.

## [0.8.1] - 2026-08-28

### Added

- The Krowk mark at the top of `krowk` and `krowk help`: the four-by-four grid
  of squares from the logo, drawn in half block characters so that two rows of
  the grid share one row of text — a character cell is twice as tall as it is
  wide, so a square of the grid drawn as a whole character would stretch the
  mark, and half a character keeps it square at the smallest size it can be
  drawn at. A blank line above and below so it is not jammed against the chrome
  or the words, and no colour, so it takes the foreground of whatever theme is
  running. Under it, `Krowk` and the version on one line and what krowk is on
  the next. It opens what a person reads and nothing else — the JSON surface
  stays a data structure, and one command's help stays an answer to the
  narrower question.
- A moving major tag for the GitHub Action: `uses: krowkcom/cli@v0` follows the
  0.x line rather than freezing a workflow on one patch release, and each
  release moves it once the archives and the npm packages are up. A release tag
  still pins the action and the CLI together, and an explicit `version` input
  still wins over both. The tag has no release of its own, so it installs the
  latest — and the action now refuses to install across a major line rather
  than hand a workflow pinned to `@v0` a 1.x binary with a changed command
  surface.

### Changed

- `krowk` on its own now greets rather than printing the manual. Typing the name
  to see what happens used to answer with every flag, every exit code and every
  paragraph of prose — about 150 lines, and neither "what is this" nor "what do
  I type" was any easier to find for it. It is now the mark, what krowk is, and
  three lines: the first upload, the key that makes uploads keep, and
  `krowk help` for the rest. Those three are the ones the installer signs off
  with, so a first run says what the install said. `krowk help` and
  `krowk --help` are unchanged and still answer in full, and a program reading
  `krowk` — piped, `--json`, or with a `--jq` expression — still gets the whole
  surface, since prose is no use to it and the surface is what it came for.

### Fixed

- The release workflow no longer triggers on every `v*` tag, only on a
  three-component version. The moving major tag is a `v*` tag too, and a
  release run for `v0` would have tried to cut a release of version "0" and
  publish it to npm.

## [0.8.0] - 2026-08-27

### Added

- `--link`, for the links a piece of work is about — the issue it fixes, the
  spec it implements, the discussion behind it. Repeat it for more than one, up
  to twenty, and label each with `--link-title` and classify it with
  `--link-rel` (`tracks`, `fixes`, `spec`, `discussion`, `source`,
  `supersedes`, or a word of your own); both describe the `--link` before them.
  They land on the run as `krowk.links`, an array of `{url, title, rel}`
  objects, so a reader can name a link instead of showing a raw URL. A link
  that is not an absolute `http(s)` URL, one with a space in it, a title over
  140 characters or a rel over 64, either of them carrying a tab, a newline or
  another control character, a twenty-first link, or a set of links
  large enough to crowd out the detected metadata is refused rather than
  trimmed — metadata is stored verbatim and nothing downstream validates it
  again, so a shortened URL would be a link to somewhere else for as long as
  the record lives. `--reference` is
  unchanged and is now the place for identifiers that are not URLs, such as a
  bare ticket key.
- The same links on the MCP `krowk_push` tool, as a `links` array whose schema
  names the suggested `rel` values, so an agent picks from the vocabulary
  rather than inventing one.
- A GitHub Action, `uses: krowkcom/cli@<tag>`, wrapping the CLI for CI: give it
  files or globs, it installs the binary, pushes them, and hands back `urls`,
  a `markdown` paste block ready for a PR comment, the `run-slug` and the
  `json` envelope with its claim tokens stripped — with the links also written
  to the job's step summary. The pull request, repo and commit are detected
  from the runner's environment, the same way they are locally. Pinning the
  action to a release tag pins the binary to that release, an explicit
  `version` input wins over the tag, a directory a glob swept up is named
  rather than handed to krowk, and a `**` glob on a bash too old for one
  (macOS ships 3.2) fails saying exactly that while plain globs keep working.

### Fixed

- Run metadata passed to a push that names an existing run is now reported as
  dropped instead of vanishing. `krowk push shot.png --run run_… --link …`
  records nothing on that run — a run carries the metadata it was opened with —
  and both the CLI and the MCP tool now say so in `notes`, naming the flags and
  the run. `--caption` and `--metadata` are unaffected: they land on the
  artifact. The keyless note gained `--title` for the same reason: it was
  dropped and unmentioned.
- The branch a run records in CI. GitHub checks out a detached HEAD, where
  git can only answer the literal `HEAD` — the branch is read from the
  runner's environment instead, preferring a pull request's source branch
  over the synthetic `412/merge` ref, and taking nothing from a tag push. A
  local detached HEAD records no branch at all now, which is the truth of it.

## [0.7.0] - 2026-08-26

### Removed

- The `registry serve` command. It was a development tool, but it sat in the
  public help and the surface JSON, where an agent reading `krowk --help` would
  take it for a way to host uploads — and host them on a process whose links
  die with it. The stand-in still exists for developing krowk itself: run it
  with `make mock` (`go run ./internal/devregistry`) and point commands at it
  with `--dev` as before.

## [0.6.0] - 2026-08-24

Upgrading from 0.4.1 over npm? This carries everything 0.5.0 did as well —
`--jq`, pasted links where a slug is asked for, and the rest — because 0.5.0
was released on GitHub but never published to npm.

### Changed

- Every paste form krowk prints now comes from the registry verbatim — the
  block, the bare link, and the `destinations` table beside them in the JSON
  envelope. Nothing is assembled in the CLI any more, which is what lets the
  look of a krowk reference change in a single registry deploy, including for
  the installs that already exist. `--format markdown` therefore prints the
  whole block rather than a one-line embed, and several files come back as
  several blocks separated by a blank line rather than one line each.
- The bundled agent skill now says plainly what it only implied: never paste a
  bare artifact link anywhere, use `paste.markdown` / `paste.url` and pick
  between them with the served `paste.destinations` table, and reach for
  `--destination` where the destination is known. It also nudges: an unclaimed
  artifact pasted into a pull request, an issue or a doc becomes a broken image
  once it expires, so the claim step is surfaced to the person before the paste
  rather than after. A test holds the skill to those lines.
- `--title` no longer relabels a pasted link. It is the title of the work and
  lands on the run, as it always did; what a pasted link says about a file is
  now that file's `--caption`, which is recorded on the artifact and read back
  by whatever renders it. `krowk_push` over MCP follows the same rule.

### Added

- `--destination <tool>` on `push` prints what that tool wants pasted into it —
  the krowk block for `github`, `linear` and the other markdown surfaces, the
  bare card link for `slack`, `basecamp` and the others that unfurl one
  themselves. A tool krowk has not been told about gets the block, and the push
  still succeeds: a block where it does not render is informative text, a bare
  link is a link nobody can tell anything about. Which tool wants which form is
  the registry's table, served with the artifact and readable at
  `paste.destinations`, so a tool proving out reaches installs that predate it —
  there is no list of tools inside the CLI. It cannot be combined with
  `--format`, `--json` or `--jq`, which ask for a different rendering of the same
  result; that is refused as `bad_flag` rather than silently ranked.
- `--caption '<text>'` on `push` records what a file shows on the artifact
  itself, as `krowk.caption`, so whatever renders the link later — a card page,
  a pull request comment, an integration — reads the caption off the record
  instead of being told it again at every destination. It is per file and
  repeatable: `krowk push before.png after.png --caption 'Cart before the fix'
  --caption 'Cart after the fix'` captions each one, a single caption covers a
  whole set, and a count that matches neither is refused as `bad_flag` rather
  than guessed at. Distinct from `--title`, which stays a label for the work and
  lands on the run. A keyless push drops it as it drops all metadata, and says
  so in `notes`.
- Ordinary `krowk push` output now ends with the ready-to-paste krowk block, so
  the last thing on screen is the thing worth copying rather than a bare link.
  `--quiet` still prints the record and nothing suggested.
- The paste envelope `krowk registry serve` answers with now carries the krowk
  block itself — the image, the caption from `krowk.caption`, the link through
  to the card, and the expiry of an unclaimed upload — beside the bare link and
  the destination table. It is what the production registry serves, so a paste
  built against the local stand-in looks like a paste built against production.

## [0.5.0] - 2026-08-21

### Added

- `--jq '<expression>'` filters a result inside krowk, with jq compiled in — no
  jq binary to install and no pipe to build. It works on every command, implies
  `--json`, and reads what the command rendered: the envelope normally, the bare
  record under `--quiet`. A string result prints without its quotes, so
  `URL=$(krowk push shot.png --jq '.data.artifacts[0].url')` is the whole
  ceremony; anything else prints as JSON, one value per line. `krowk help --json`
  is filterable too, which is the shortest way for an agent to read the surface.
  A failure is filtered like any other result, in whatever shape the command
  rendered it: `--jq '.error.error'` reads the code out of an envelope, and
  `--quiet --jq '.error'` reads it out of the bare body. An expression that does
  not parse is refused as `bad_jq` before the command sends anything, and one
  that does not fit the result it was pointed at answers `jq_failed` afterwards,
  saying that the command itself succeeded so that a wrapper retrying on a
  non-zero exit does not repeat the work. A failure `--jq` caused is always
  reported whole, since filtering the complaint with the expression behind it
  would bury it. `auth token`, `registry serve` and `--version` print no JSON,
  and refuse the flag rather than ignore it — the surface says which commands
  those are, under `no_json`. Neither can it be combined with `--format human`,
  `markdown` or `url`, since one of the two would have to be discarded.
  `doctor` and `upgrade` answer with a bare record and no envelope, as they
  always have, so filter those as `--jq '.token_source'`.
- Every command that names a record now takes the link as readily as the slug.
  Paste the card page, `https://krowk.com/a/art_…`, the CDN URL under it, or the
  markdown line carrying both, into `uploads show`, `uploads attach`,
  `uploads delete`, `claim`, `runs show`, `runs finish` or `--run` — the slug is
  read out of it, and the MCP tools take one the same way. Anything that is not
  link-shaped is passed on untouched, so slugs behave exactly as they did.
- A link carrying no slug of the kind the command wants now fails as
  `bad_artifact` or `bad_run` (exit 1) before anything is sent, instead of going
  out and coming back as a record that does not exist. A card link handed to
  `runs show` names the artifact it carries, and a link carrying two different
  artifacts is refused rather than acted on — the takedown has no undo.

### Changed

- A `--format` nobody has heard of is now refused even when `--json` or `--jq`
  was passed as well. It used to be accepted and ignored, so a caller who meant
  `--format markdown` and mistyped it was told nothing.
- A claim token is trimmed before it is sent, on `claim` and on
  `uploads delete`, so one copied with a trailing space or newline works instead
  of failing as an unauthorised claim.
- A blank record where one is required is now the command's own missing-argument
  failure rather than a request. `--run "  "` — a shell expanding an unset
  variable — no longer reads as "no run at all", where it used to open a fresh
  run on a push and widen `uploads list` to the whole workspace. A blank
  artifact answers `no_artifact` (exit 1) on both the CLI and the MCP server,
  which previously answered `missing_claim` (exit 3, a credential to fix).
- Failures about a pasted value no longer quote it back. A URL is where
  credentials travel, and a refusal is written to stderr and into the JSON
  envelope.

[Unreleased]: https://github.com/gruntas/gruntas/compare/v2026.11.5...HEAD
[2026.11.5]: https://github.com/gruntas/gruntas/compare/v2026.11.4...v2026.11.5
[2026.11.4]: https://github.com/gruntas/gruntas/compare/v2026.11.3...v2026.11.4
[2026.11.3]: https://github.com/gruntas/gruntas/compare/v2026.11.2...v2026.11.3
[2026.11.2]: https://github.com/gruntas/gruntas/compare/v2026.11.1...v2026.11.2
[2026.11.1]: https://github.com/gruntas/gruntas/compare/v2026.11.0...v2026.11.1
[2026.11.0]: https://github.com/gruntas/gruntas/compare/v0.18.0...v2026.11.0
[0.18.0]: https://github.com/krowkcom/krowk/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/krowkcom/krowk/compare/v0.16.2...v0.17.0
[0.16.2]: https://github.com/krowkcom/krowk/compare/v0.16.1...v0.16.2
[0.16.1]: https://github.com/krowkcom/krowk/compare/v0.16.0...v0.16.1
[0.16.0]: https://github.com/krowkcom/krowk/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/krowkcom/krowk/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/krowkcom/krowk/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/krowkcom/krowk/compare/v0.12.1...v0.13.0
[0.12.1]: https://github.com/krowkcom/krowk/compare/v0.12.0...v0.12.1
[0.12.0]: https://github.com/krowkcom/krowk/compare/v0.11.2...v0.12.0
[0.11.2]: https://github.com/krowkcom/krowk/compare/v0.11.1...v0.11.2
[0.11.1]: https://github.com/krowkcom/krowk/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/krowkcom/krowk/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/krowkcom/krowk/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/krowkcom/cli/compare/v0.8.2...v0.9.0
[0.8.2]: https://github.com/krowkcom/cli/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/krowkcom/cli/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/krowkcom/cli/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/krowkcom/cli/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/krowkcom/cli/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/krowkcom/cli/compare/v0.4.1...v0.5.0

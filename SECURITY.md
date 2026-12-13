# Security

gruntas runs commands with your own credentials, and it carries encrypted
transcripts of your sessions between your machines. Both have to hold up to
anyone reading this source. This file says how to report a problem, what
gruntas sends without being asked, and how to check that a release is the one
this repository built.

## Reporting a vulnerability

Email **security@gruntas.com**. Please don't open a public issue, pull request
or discussion for a vulnerability.

Include what you found, the version (`gruntas --version`) and platform, and
the steps or a proof of concept that shows it. If you want credit, say how
you would like to be named.

What happens next:

- We acknowledge the report within **3 working days**, and give a first
  assessment within **10 working days**.
- We keep you told as the fix goes, and agree a disclosure date with you. The
  default is **90 days** from the report, sooner once a fixed release is out,
  and later only if you agree.
- The fix ships as a release, with a GitHub security advisory and a CVE where
  one applies, crediting you unless you ask us not to.

We won't pursue or support legal action against research done in good
faith: that stays within your own accounts and data, stops at the first
proof, doesn't degrade the service for others, and gives us the time above
before going public.

## What is in scope

This repository — the `gruntas` and `gruntas-mcp` binaries, both builds, the
installer (`scripts/install.sh`), the npm packages and the GitHub Action —
and the services it talks to: the registry at `api.gruntas.com`, the relay,
and the permalinks it serves. The sharpest edges, and the ones we most want
reports about:

- **End-to-end encryption** (`crates/gruntas-core`): anything that lets the
  registry, the relay or storage read, change, reorder or replay session
  content, or learn more than the threat model says it can.
- **The relay and the registry's sync endpoints**: joining a session, or
  holding its lease, as a device that shouldn't; reading another
  workspace's data.
- **The agent's permissions and fences**: a tool call that runs, reads or
  writes something the permission rules or the sandbox should have stopped.
- **Uploads**: `gruntas push` sending a file it should have refused
  (credentials, a hard link, something outside the root).

Out of scope: problems in the model providers themselves, attacks that need
an attacker already running code as your user (the threat model says why),
and missing hardening headers on marketing pages.

The [threat model](docs/security/threat-model.md), with the server side
assumed hostile, says what gruntas protects, from whom, and which risks it
accepts. The [crypto design](docs/security/crypto.md) is what it rests on.

## Supported versions

The latest release. A fix is a new release; older versions are not patched.
A machine that gruntas's installer set up moves to it on its own
([below](#the-unattended-upgrade)); `gruntas upgrade` moves any other.

## Telemetry

gruntas has **no telemetry and no crash reporting**. It records nothing about
how you use it for anyone but you, and a panic prints to your terminal and
nowhere else. There is nothing to opt out of, so there is no schema to
document; if that ever changes, it will be opt-in, off by default, and its
schema will be written here first.

The network calls gruntas makes on its own, without a command that asks for
the network:

| When | Where | What it sends | How to stop it |
|---|---|---|---|
| after a command, at most once a day, on a release build | `api.github.com` (`/repos/gruntas/gruntas/releases`), then a newer release's `checksums.txt`, its signature and `release.json` from `github.com` | GETs, nothing else | `GRUNTAS_NO_UPDATE_CHECK=1`; never under `CI` or GitHub Actions |
| the server, at its start and every 6 hours after the last check (plus up to 30 minutes), on a release build with gruntas's install receipt | the same list, then the release it takes: its archive, `checksums.txt`, signature, `release.json` and plugin archive from `github.com` | GETs, nothing else | `gruntas config set autoUpgrade off`, or `GRUNTAS_NO_UPDATE_CHECK=1`; never under `CI` or GitHub Actions |
| `gruntas sessions sync`, when prices are a day old | `models.dev/api.json` | a GET, nothing else | `gruntas sessions sync --no-network` |

Everything else goes where you point it: your model providers, your gruntas
registry and relay, with your keys. When gruntas drives Claude Code for you, it
starts it with `DISABLE_TELEMETRY=1`, which an instance can undo in its
`env`.

## Verifying a release

Every release is built from its tag by `.github/workflows/release.yml`,
nowhere else, and carries:

- `checksums.txt`, the SHA-256 of every archive, and
  `checksums.txt.sigstore.json`, its signature. The signature is keyless
  ([Sigstore](https://www.sigstore.dev/)): it is bound to that workflow at
  that tag and logged in the public Rekor transparency log, so no signing
  key exists to steal.
- `gruntas_<version>.cdx.json` and `gruntas-lean_<version>.cdx.json`, CycloneDX
  SBOMs of the full and lean builds, each with its own `.sigstore.json`.
- `gruntas-plugins_<version>.tar.gz`, the Claude Code plugin, the Codex
  plugin and the pi package at that version, one directory each
  (`claude-code/`, `codex/`, `pi/`). A release build of gruntas installs its
  plugins from this archive, never from the GitHub marketplace or npm.
- `release.json`, the signed release metadata: the plugin archive's name,
  and `"security": true` when the release fixes a security issue. The
  marker comes from the `### Security` heading of the release's
  CHANGELOG.md section, read when the release is built. Auto-upgrade lets
  a marked release skip the 24-hour soak and restart outside the nightly
  window. Only this file decides that: the notes on the GitHub Release,
  which anyone who can edit the release can change, decide nothing.

`checksums.txt` names the SHA-256 of the plugin archive and of
`release.json` as well, so the one signature covers them too.

Nothing is signed or published until a person approves it. The release
workflow's `sign` and `publish` jobs run in the `release` environment,
which the repository protects. A tag push builds and checks the release,
then waits for an approval to sign it and another to publish it. Two
settings make that hold:

- Settings → Environments → `release`. Required reviewers: the people who
  may release gruntas. Tick "Prevent self-review", so the person who
  pushed the tag can't approve their own release. Deployment branches and
  tags: "Selected branches and tags", with the tag rule `v*`.
- Settings → Rules → Rulesets → a tag ruleset targeting `v*.*.*`, which
  restricts creating, updating and deleting those tags to the same people
  (the bypass list). The environment only holds a workflow that names it.
  Someone who could push a release tag on a commit whose `release.yml`
  doesn't name it would get the same signing identity with no approval.
  The pattern leaves out `v0`, which the workflow moves itself.

Someone who can approve a release can still reach every machine that
upgrades itself. The 24-hour soak, and the trial that rolls back a release
that won't start, bound what a bad release can do.

To check a download, with [cosign](https://docs.sigstore.dev/cosign/system_config/installation/)
3 or later:

```bash
tag=vX.Y.Z   # the gruntas release you downloaded
cosign verify-blob checksums.txt --bundle checksums.txt.sigstore.json \
  --certificate-identity "https://github.com/gruntas/gruntas/.github/workflows/release.yml@refs/tags/$tag" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-github-workflow-repository gruntas/gruntas \
  --certificate-github-workflow-trigger push
sha256sum --check --ignore-missing checksums.txt
jq .security release.json   # true when the release fixes a security issue
```

The first command proves the checksums came from this repository's release
workflow, run by pushing that tag; the second that your archive is one of
them, and with `release.json` and the plugin archive downloaded beside it,
that those are the ones the workflow signed. An SBOM verifies the same way, with its own bundle. Releases from before the
rename were signed as `krowkcom/krowk`, with `krowk_*` archives: verify those
with `krowkcom/krowk` in both places above. The npm packages
are published with npm provenance (npm 9.5 or later), which `npm audit
signatures` checks.

`gruntas upgrade` checks the signature itself before it reads a line of
`checksums.txt`: the certificate chains to Sigstore's Fulcio root, names this
workflow at the tag it is installing, from GitHub's OIDC issuer, in this
repository, run by a push, and signed those bytes; and Rekor's signed entry
timestamp, inclusion proof and checkpoint (for rekor.sigstore.dev's own
origin) verify against Rekor's key. The roots are Sigstore's
`trusted_root.json`, embedded in the binary
(`crates/gruntas/src/cli/upgrade/trusted_root.json`) and replaced when Sigstore
rotates them; a gruntas built before a rotation refuses a release signed after
it rather than installing it unchecked. Unlike cosign it does not check the
certificate's CT-log SCT or the RFC 3161 timestamp. The release is signed
with the signing config in the repository (`.github/sigstore/`), which logs
to Rekor v1, the log `gruntas upgrade` reads, and the release workflow checks
the new signature with `gruntas upgrade`'s own code before it publishes.

Which release is the newest, and when each was published, gruntas learns
from GitHub's releases list, which is not signed (gruntas has no TUF
metadata of its own). Someone who could change that answer cannot make it
install anything the release workflow did not sign, nor go back to an older
version, but can hold it on any signed version between this one and the
newest, and can make a signed release look old enough to skip the 24-hour
soak below.

The installer checks the signature with `cosign verify-blob`, as above, when
cosign is installed, and refuses the install if it fails; without cosign it
checks the checksum only, over HTTPS, and prints the command.
`GRUNTAS_REQUIRE_SIGNATURE=1` makes the signature required, refusing to install
without cosign:

```bash
curl -fsSL https://gruntas.com/install | GRUNTAS_REQUIRE_SIGNATURE=1 bash
```

Releases before 0.12.0 were not signed, so a `GRUNTAS_VERSION` pinned before
it is installed on its checksum alone, and refused under
`GRUNTAS_REQUIRE_SIGNATURE=1`.

### The unattended upgrade

A machine whose binaries gruntas's installer, `gruntas machines add` or
`gruntas upgrade` put in place carries an install receipt beside them
(`.gruntas-upgrade.json`), and upgrades itself: its server stages each
release it takes, then restarts onto it when idle overnight. Nothing else is
upgraded: no npm install, source build, Windows build, CI or container
(lean) build, and no binary outside `~/.local/bin` or `~/bin` that the
installer did not put there. `gruntas config set autoUpgrade off` turns it
off; `asap` takes each release as soon as it is out rather than once it is
a day old.

- **The same checks as `gruntas upgrade`.** The server verifies the
  release's `checksums.txt` signature as above, then each archive against
  it, before it writes a byte beside the live binaries. A release whose
  signature doesn't verify (after a Sigstore rotation this binary predates,
  say) is not retried in a loop: the machine is blocked, and `gruntas
  machines` says so, until a newer release verifies or a person reinstalls.
- **Nothing on the PATH changes until the restart.** The verified binaries
  and plugin bundles are written under fresh, dot-prefixed names in the
  binaries' own directory, created exclusively and synced, and renamed over
  the live ones together only when the server restarts. A directory that
  other users may write is not upgraded.
- **Every new version is on trial.** A watcher the server's exit can't take
  down (a transient systemd unit, or a process in a session of its own)
  rolls the binaries and plugins back to the last version confirmed healthy
  if the new one doesn't open its socket within 30 seconds, or is gone
  within 5 minutes without saying it meant to exit. Before a rollback runs
  them, the kept binaries are checked to be regular files owned by the
  user, matching the SHA-256 the record holds; one that doesn't is never
  run, and the machine pauses. Two failed releases in a row pause it until
  a person runs `gruntas upgrade`.
- **The plugins come from the signed release.** Each harness's gruntas
  plugin is read from a gruntas-managed copy of the release's plugin
  archive, swapped and rolled back with the binaries, never from the GitHub
  marketplace's main branch or npm's latest. A version the installer or
  `gruntas machines add` put in place keeps no plugin archive, so a rollback
  to it puts its binaries back and leaves the plugins as they are, until
  the machine has upgraded once.
- **Only the signed release decides.** The security marker in `release.json`
  is the only thing that lets a release restart outside the window, and,
  short of the releases list's dates above, skip the soak. Tests replace the release source, the verifier and the clock, but
  only in a build with debug assertions: a release build compiles none of
  that, and no variable or setting redirects or skips any of them there.

Before the approval gate, anyone who could push a `v*` tag got a release
signed and published, and with auto-upgrade it would have reached every
machine within a day, with nobody watching. A tag alone now signs nothing
([above](#verifying-a-release)).

### Rebuilding a release

The binaries are reproducible: the same tag, built with the same toolchain,
gives the same bytes wherever it is checked out. The release proves it on
every tag — its `reproduce` job builds Linux x86-64 a second time, on
another runner from another path, and refuses to publish unless every
binary matches. To do it yourself on Linux, with the exact Rust release the
tag's `mise.toml` names (1.97.1 as of this writing — the same bytes need
the same compiler), zig 0.16.0 and cargo-zigbuild 0.23.4 (the versions in
`mise.toml` and `.github/workflows/dist.yml`):

```bash
git clone https://github.com/gruntas/gruntas && cd gruntas && git checkout "$tag"
rustup target add x86_64-unknown-linux-musl
scripts/dist.sh build x86_64-unknown-linux-musl "${tag#v}"
curl -fsSLO "https://github.com/gruntas/gruntas/releases/download/$tag/gruntas_${tag#v}_linux_amd64.tar.gz"
tar -xzOf "gruntas_${tag#v}_linux_amd64.tar.gz" gruntas | sha256sum   # the release's
sha256sum dist/x86_64-unknown-linux-musl/gruntas                      # yours
```

The release's archive lands in the checkout's root, beside `dist/`, which
holds your own build and its archive under the same name.

The first release built with this in place is a release candidate
(`v0.x.y-rc1`): its `reproduce` job is the first proof that the full,
size-tuned release build is byte-identical across runners. Until one has
run, reproducibility is shown for the fast profile only.

Every dependency is checked by [`cargo deny`](deny.toml) on every pull
request and again at the tag: a crate with a RustSec advisory, a licence
outside the list, or a source other than crates.io stops the build.

# Agent identity and required review (DC08)

Agents open PRs as a dedicated GitHub App, `gruntas-agents`, never as the
admin's own login. GitHub won't let an author approve their own PR, so while
the admin opened everything, "require a code owner's review" could not work.
With the App as author, the admin is a code owner who can approve.

## What needs review

`.github/CODEOWNERS` lists the sensitive paths: CI and release workflows,
shared actions, sigstore config, the dist/release/install scripts,
`deny.toml`, `.config/nextest.toml`, the autoupgrade and release-signature
code, and the sandbox. A PR touching any of them needs the owner's approval.
A PR touching none merges with no approval.

## The App's permissions

Repository permissions, nothing else:

- Contents: read and write
- Pull requests: read and write
- Metadata: read (implied)

Never grant Administration, Workflows write, Environments, Secrets, Actions
write, or anything that can approve deployments to the `release` environment.
Install it on this repository only. Without Workflows write the App cannot push
edits to `.github/workflows/`; if an agent must change a workflow, a person
pushes that change. This is deliberate: it is a second lock on the same door.

## How an agent authenticates

1. Create the App (Settings > Developer settings > GitHub Apps), generate a
   private key, install it on `gruntas/gruntas`.
2. Store the App ID and private key where the agent host keeps secrets (never
   in the repo, never in a workflow secret the App can read).
3. Per session, mint a short-lived installation token (1 hour):
   - sign a JWT (RS256, `iss` = App ID, `exp` <= 10 min) with the key, then
   - `POST /app/installations/<id>/access_tokens` with
     `{"repositories":["gruntas"],"permissions":{"contents":"write","pull_requests":"write"}}`.
4. Export it as `GH_TOKEN` and run `gh auth setup-git` so git uses it through
   a credential helper (don't put the token in a remote URL: it would land in
   `.git/config`).

`gh auth status` should show the App's `gruntas-agents[bot]` as the actor; if
it shows the admin's login, the PR will be unreviewable and must be reopened.
Commits are authored `gruntas-agents[bot]`.

## Ruleset (apply by hand; agents may not)

On the `main` ruleset enable "Require a pull request before merging" with
required approvals `0` and **Require review from Code Owners**. GitHub then
asks for an owner's approval only on PRs that touch a CODEOWNERS path, so
ordinary PRs merge on a green `signoff`. If the "Checking it works" test shows
sensitive PRs are *not* blocked at 0, set approvals to `1`: that makes every PR
need one approval, which is the fallback, not the goal. Also enable "Dismiss
stale approvals on new commits", leave the bypass list empty, and add a tag
ruleset restricting creation of `v*` tags (Contents write lets the App push
tags, and a `v*.*.*` tag starts `release.yml`; the `release` environment
approval is only the backstop). Check the CODEOWNERS file shows no errors in
GitHub's UI; the owner must have write access.

Roll back: untick "Require review from Code Owners" (or set approvals to 0).
CODEOWNERS is inert without that rule, so it can stay.

## Checking it works

Open two PRs as the App: one editing `.github/workflows/ci.yml`, one editing
ordinary code. The first shows "Review required" from the owner and cannot
merge; the second merges on a green `signoff`.

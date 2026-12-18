# Adding a machine by a link: security summary for the owner's signature

Onboarding-link spec D20, R-ONB2-20. The canon is `threat-model.md` (A browser device; Accepted risks → Adding a machine by a link) and `crypto.md` → Adding a machine by link. Lists B and C merge to main only after this page is signed.

**What changes.** A new machine B prints `gruntas.com/add#…`. The person opens it in a browser they already paired, checks the name and OS, and approves with one passkey or Face ID prompt. One of their machines then pairs with B by B's code, which rides in the link's fragment and never reaches gruntas's servers.

## The trade

- **D9, the approval line.** A machine adds B only on an act signed by a browser's approval key that one of the person's machines pinned: the first browser at its pairing, a later one by the machine pairing it, after a question saying it can approve new machines (terminal and `gruntas telegram`), or by a person at that machine's terminal. The act must be for a machine, unexpired, unseen, and lock mode off. Its 80-bit hash of B's keys binds it to B: a substitute needs a second preimage within about 20 minutes, plus B's code. The registry can withhold or replay, not make an approval; a replay gives no second guess.
- **A phishing link is accepted**, as Tailscale's is: a person who approves an attacker's link adds that machine. Mitigations: the wording, the name and OS, the key hash, one use and one claim (10 minutes to approve, then up to 10 more for a machine to pair), the toast on every machine (`! <name> joined · approved in <client> on <machine>`, then `gruntas machines remove <name>`), and lock mode on machines that have read it.
- **A prompt-injected agent can open a real `/add` page**, or install gruntas on a host in `known_hosts` and print its link. Nothing is added until the person approves with Face ID.
- **A hostile key origin can add a machine at the next ceremony**, and use the person's registry session on `/add`'s first-machine calls as far as CORS allows. Mitigations: its separate deploy at the release hash, the toast, and lock mode on machines that have read it.
- **D11, the passkey trade.** A fresh laptop restores its approver from the synced passkey in one prompt, so the passkey provider and the registry together could rebuild an approver.
- **Lock mode** (`gruntas config set join code`, at a terminal): every machine that has read it refuses link approvals and pairs browsers without restore; a registry can't lift it there.
- **D21: a code may travel in a URL fragment**, or be typed at a terminal. The link is a bearer capability: whoever opens a leaked one first joins B to their account. It may stay in the approving browser's history and its history sync, and an agent's link passes through the model vendor's transcript; one use and one guess bound both.

## Stated limits

1. **A stale browser can hand B's code to a removed machine.** A registry withholding a removal, or replaying an old restore blob, makes a browser seal the order under a user key a removed machine still holds; B then joins a fork the thief reads. Needs the registry and a removed machine together; no cryptographic fix exists.
2. **Lock mode doesn't reach restore blobs published before it.** Such a blob still restores a browser that reads and sends host commands, though its approvals are refused where the lock was read.
3. **Lock mode holds only where it was read.** A withholding registry can keep a machine, one added later included, from seeing it. Carrying open locks in a new machine's pairing reply blocks release (C06): https://app.basecamp.com/5483893/buckets/48355687/todos/10619423892.
4. **The browser's "Done" doesn't wait for the machine.** A refused order still shows Done; nothing is added.
5. **First machine (D12).** B takes the registry's sign-in without proof of the code; the code gates only the approver pairing. The registry's `X-Gruntas-Add` and `Origin` checks are gruntas/cloud's release gate.

The typed code's extra guesses (A pairing phish), the "at a terminal" heuristic, the release order and `/pair`'s connect are rows in `threat-model.md`.

## Evidence

The journey (D19) runs on real systemd and launchd (Linux, both macOS) with a scripted browser: B is on A's board within 90 s of its install line, one approval, no code typed. Every `b11_hostile_*` case passes; none is pending. The advisor's rerun found nothing critical; its first major is fixed in code, the others are limits 1–3.

Signed: ____________________  Date: __________

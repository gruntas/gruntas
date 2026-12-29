# The ring relay

The Cloudflare Worker that holds @gruntas_bot's token, and the only thing
that does (D3, R-TG-1). It carries the chat both ways (R-TC-1): each update
from the person's private chat goes to the registry, and what the registry
asks to be said goes to the chat. Whoever holds a bot's token can change what its Mini App button opens
without any visible sign, so the token stays with the release's custodian
and never with the registry.

## What it accepts

`POST /ring`, with `Authorization: Bearer <RING_SECRET>`, a JSON body of at
most 1 KiB holding exactly these eight fields:

| Field | Value |
|---|---|
| `chat` | the person's Telegram user id: an integer from 1 to 2^53−1 |
| `class` | `decision`, `list_failed`, `holder_gone`, `stalled`, `permission`, `plan_failed`, `brief`, `wrap`, `rule_answer`, `list_finished` or `digest` |
| `count` | an integer from 1 to 999 |
| `machine` | 1–32 of `A–Z a–z 0–9 . _ -` |
| `fingerprint` | 16–64 lowercase hex digits |
| `nonce` | 16–64 base64url characters, no padding |
| `silent` | boolean: sent with `disable_notification` |
| `fallback` | boolean: the button opens `https://keys.gruntas.com/inbox?m=<fingerprint>&r=<nonce>` (the ring's item, in the system browser) instead of the Mini App |

| Answer | Meaning |
|---|---|
| 200 | sent |
| 400 | a field missing, extra or malformed, or the body too big |
| 401 | the bearer is wrong |
| 429 | the chat's budget is spent (a message a second, 30 an hour); `Retry-After` says when |
| 502 | the Bot API refused, or could not be reached: `{"error":"bot_api","status":<its HTTP status, or 0>}` |
| 503 | the Worker's secrets are missing or shorter than 32 characters |

The message is the class's template over the count and the machine
("1 decision needs you · primevise-arch", "Your brief is ready"), with no
parse mode and no link preview, the machine's name marked as code so that a
name like a domain is never a link, and one button: a `web_app` "Open" to
`https://keys.gruntas.com/tg/?m=<fingerprint>&r=<nonce>`, or with
`fallback` a `url` "Open" to the inbox.

### `POST /send`: the registry's chat send

Same bearer, a JSON body of at most 64 KiB, one of five kinds, each with
exactly these fields and no other:

| Kind | Fields | Bot API method |
|---|---|---|
| `message` | `chat`, `text`, and optionally `label`, `buttons` (at most 8), `fingerprint`, `ring`, `silent` | `sendMessage` |
| `edit` | `chat`, `message` (a sent message's id), `text`, optionally `label` | `editMessageText`, with its buttons dropped |
| `pin` | `chat`, `message` (a sent message's id), and optionally `replaces` (the id of the message pinned before it) | `pinChatMessage` with no notification, then `unpinChatMessage` on `replaces` |
| `typing` | `chat` | `sendChatAction` (`typing`) |
| `ack` | `callback` (a button press's id), optionally `text` (the toast, cut at 200) | `answerCallbackQuery` |

A `label` is `{machine, project?, session?, kind}`, each part 1–64 printable
characters; the message is the label's parts joined by ` · `, a line break
and the text. A button is `{kind:"press", text, reference}`, whose
`reference` (1–32 of `A–Z a–z 0–9 : _ -`) is the button's whole callback
data, or `{kind:"faceId", text, nonce}`, a `web_app` button to
`https://keys.gruntas.com/tg/?m=<fingerprint>&r=<nonce>` (so a message with
one carries the machine's `fingerprint`, and only such a message does). Two
buttons sit side by side, more one to a row. `ring` (a ring class) marks a
message as a ring; `silent` sends it without a notification.

The text is plain: no parse mode, no entities, no link preview, and it is
cut to Telegram's 4096 characters with a visible "…" as its last. Agent text
reaches nothing but the text and a button's label; a button's data is only
the opaque reference.

A `message` and an `edit` answer `200 {"message": <id>}`, the sent message's
id, which the registry keeps to route a reply; a `pin` answers `200
{"pinned": <boolean>}`; the others `200 {}`. Other
answers are `/ring`'s: 400, 401, 502, 503, and for a `message` marked `ring`
a 429 with `Retry-After` when the chat's ring budget is spent, so the
registry holds that ring for the next hour. Messages that answer the person
(no `ring`), edits, typing and acknowledgements are limited only by
Telegram, and a ring's budget isn't spent on them.

A `pin`'s `message` is one the relay answered for that chat; the relay keeps
no list of them, so the registry pins only what it had sent. `{"pinned":
true}`: it is pinned (or was already), and `replaces` was unpinned, or
Telegram refused to unpin it (400 or 403: it is gone, say), which is not
tried again. `{"pinned": false}`: the chat refuses the pin (the message is
gone, the bot is blocked: Telegram's 400 or 403), nothing was unpinned, and
sending it again changes nothing. A 429 or a 502 is worth another try, and
the same request sent again is safe. A `message` or `replaces` that is no
message id, or the two the same, is a 400, which is also what a relay from
before `pin` answers.

### `POST /telegram`: the webhook

Checked against `X-Telegram-Bot-Api-Secret-Token`. Each message or button
press in a private chat is forwarded as JSON to the registry's chat endpoint
(`CHAT_URL`, an https URL in the Worker's vars) with `Authorization: Bearer
<RING_SECRET>`; the relay sends nothing to the chat for it, the registry
decides what to say. Every forward carries `update` (Telegram's update id,
to deduplicate a resend), `chat` and `from` (the sender's Telegram id), and:

| `kind` | When | More fields |
|---|---|---|
| `text` | a message that is not a reply | `message`, `text` |
| `reply` | a reply | `message`, `to` (the replied-to message's id), `text`, `quoted` (its text, when it has one) |
| `button` | an inline button pressed | `callback`, `to` (the message the button is under), `reference` (the button's data) |
| `not_text` | voice, a photo, a sticker, a file: a message with no text | `message` |
| `start` | `/start` | `message` |

Edited messages, Telegram's note that a message was pinned, updates from
groups or channels, and anything malformed are acknowledged and dropped. Telegram resends an update until the webhook
answers 200. The webhook answers 502, so Telegram resends, while the
registry is down, unreachable, slow (10 s) or misdeployed: it answered 5xx,
401 (a secret it doesn't know), 404 (its route not in place), 408 or 429.
Every other answer is final. So the registry takes an update it won't act on
(a stranger's, one for a gone item) with a 200, never 401/403/404.

The Worker calls only `sendMessage`, `editMessageText`, `pinChatMessage`,
`unpinChatMessage`, `sendChatAction` and `answerCallbackQuery`, and logs
nothing: no message body is written anywhere.

Rings (`/ring`, and a `/send` message marked `ring`) are limited per chat to
one a second and 30 an hour, counted in one Durable Object per chat.

## Release

Every release attaches `gruntas-ring_<version>.tar.gz` (`worker.js` and its
`wrangler.toml`) and its SHA-256 in a signed `.sha256` file
(`scripts/ring_relay.sh`). It is deployed only at that hash, with Cloudflare
credentials separate from the registry's. `make ring-test` runs the tests;
`make ring-typecheck` checks the types.

## Custodian runbook

Done once, by the holder of the release's credentials, never by the registry.

1. **Create the bot.** In Telegram, message @BotFather: `/newbot`, name it
   Gruntas, username `gruntas_bot`. Keep the token it gives you off disk and
   out of shell history; it goes only into step 3.
2. **Deploy the relay at the release's hash.** Download
   `gruntas-ring_<version>.tar.gz` and its `.sha256`, verify the `.sha256`'s
   signature as SECURITY.md says for `checksums.txt`, then
   `sha256sum --check gruntas-ring_<version>.tar.gz.sha256`. Extract it and,
   with the relay's own Cloudflare account, add the account and route to
   `wrangler.toml` and run `npx wrangler deploy`.
3. **Set its secrets.** The token is typed at wrangler's prompt; the two
   shared secrets are generated into files (base64url, which the webhook's
   secret must be) and passed on stdin, never as arguments:
   ```bash
   npx wrangler secret put BOT_TOKEN        # paste the token from BotFather
   for s in ring-secret webhook-secret; do
     (umask 077; openssl rand -base64 48 | tr '+/' '-_' | tr -d '=\n' > "$s")
   done
   npx wrangler secret put RING_SECRET < ring-secret
   npx wrangler secret put WEBHOOK_SECRET < webhook-secret
   ```
   Hand `ring-secret` to the registry's operator over a private channel, then
   `shred -u ring-secret`.
4. **Set the webhook**, pointing Telegram at the relay with that secret and
   only messages and button presses:
   ```bash
   read -rs TOKEN   # the BotFather token, typed, not stored
   # The token reaches curl on stdin (printf is the shell's own) and the
   # secret from its file, so neither is in any process's arguments.
   printf 'url = "https://api.telegram.org/bot%s/setWebhook"\n' "$TOKEN" | curl -sS -K - \
     --data-urlencode "url=https://<relay host>/telegram" \
     --data-urlencode "secret_token@webhook-secret" \
     --data-urlencode 'allowed_updates=["message","callback_query"]' \
     --data-urlencode "drop_pending_updates=true"
   shred -u webhook-secret; unset TOKEN
   ```
5. **Set the Main Mini App URL.** In @BotFather: `/mybots` → gruntas_bot →
   Bot Settings → Configure Mini App → Enable Mini App, URL
   `https://keys.gruntas.com/tg/`. Set the menu button to the same URL. Nothing
   else in BotFather points anywhere.

Rotating a secret is steps 3 and 4 again; a leaked token is revoked in
BotFather (`/revoke`) first.

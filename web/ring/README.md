# The ring relay

The Cloudflare Worker that holds @gruntas_bot's token, and the only thing
that does (D3, R-TG-1). The registry asks it to ring; it sends one
fixed-template message with one Open button and never anything an agent
wrote. Whoever holds a bot's token can change what its Mini App button opens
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

`POST /telegram` is the bot's webhook, checked against
`X-Telegram-Bot-Api-Secret-Token`. A message in a private chat, whatever it
says, gets "Open Gruntas to see what needs you." and a `web_app` button
"Open Gruntas" to `https://keys.gruntas.com/tg/`, within the same per-chat
budget; anything else is acknowledged and dropped.

The Worker calls no Bot API method but `sendMessage`.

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
   only message updates:
   ```bash
   read -rs TOKEN   # the BotFather token, typed, not stored
   # The token reaches curl on stdin (printf is the shell's own) and the
   # secret from its file, so neither is in any process's arguments.
   printf 'url = "https://api.telegram.org/bot%s/setWebhook"\n' "$TOKEN" | curl -sS -K - \
     --data-urlencode "url=https://<relay host>/telegram" \
     --data-urlencode "secret_token@webhook-secret" \
     --data-urlencode 'allowed_updates=["message"]' \
     --data-urlencode "drop_pending_updates=true"
   shred -u webhook-secret; unset TOKEN
   ```
5. **Set the Main Mini App URL.** In @BotFather: `/mybots` → gruntas_bot →
   Bot Settings → Configure Mini App → Enable Mini App, URL
   `https://keys.gruntas.com/tg/`. Set the menu button to the same URL. Nothing
   else in BotFather points anywhere.

Rotating a secret is steps 3 and 4 again; a leaked token is revoked in
BotFather (`/revoke`) first.

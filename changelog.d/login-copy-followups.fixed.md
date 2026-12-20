- **`gruntas providers copy --from` no longer holds back a re-shared
  Claude token after an answer too large for one record.** The note that
  leaves copied Claude accounts out of the next request is kept only
  while it helps, so a Codex login too large to ever fit, or a Codex
  account that never reads as signed in here, no longer keeps it for
  good. `gruntas providers share` off a terminal now says what to do
  next: run it at a terminal.

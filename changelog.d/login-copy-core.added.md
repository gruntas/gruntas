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

- **Sessions gruntas starts can run on pi.** gruntas keeps one headless
  `pi --mode rpc` per session, on your own pi setup and the gruntas
  provider. It sends nothing until pi's gruntas gate proves it loaded. A
  project's own pi extensions load only in a clone this machine trusts,
  and never in a session started from a chat. A message steers a running
  turn, a stop keeps the work, a sentence starting with `/` is sent as
  text, and the session resumes after a restart. Tested on pi 1.10; any
  other version is refused with one line.

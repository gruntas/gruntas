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

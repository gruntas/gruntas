- **After a machine is removed and your key changes, each machine's project
  ledger is sealed again to the end.** With more than 120 records (one a
  project a day) it started over every time and never finished, sending
  hundreds of refused writes. It now goes on from where it stopped, keeps
  under the registry's limit, and waits when the registry asks it to.
  Session status goes first, and a machine no longer shows as offline while
  it catches up.

- **A gruntas on another home never commands this account's launchd,
  systemd, linger or crontab.** The service is one per account, so a
  gruntas whose `HOME` isn't the account's own (a test's scratch home)
  could boot out the person's own server. It is now refused, with the
  reason. Running the test suite on a Mac was what unloaded its server
  overnight.

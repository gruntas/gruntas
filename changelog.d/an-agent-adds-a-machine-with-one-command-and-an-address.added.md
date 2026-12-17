- **An agent adds a machine with one command and an address.**
  `gruntas machines add` takes `ssh://user@host:port`, `user@host`, an
  ssh alias or a Tailscale machine name. It installs gruntas over your
  ssh, starts the server there and says whether the machine can take
  work; `--json` answers the same. An agent no one is watching, which
  was refused before, now gets a link for you to approve on a phone or
  browser. An address with anything but a name's characters is refused
  before ssh runs.

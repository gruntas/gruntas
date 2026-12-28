- **The Linux server is no longer the first thing killed when memory runs
  short, nor stopped whole when one of its processes is.** Its systemd unit
  now says so, and a delegated task's processes are offered to the kernel
  before it. Run `gruntas server install` once on each Linux machine to
  write the new unit; it takes effect when the server next starts.

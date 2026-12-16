- **A machine you just added takes the newest release right away, instead
  of waiting for the night.** Once your other machines can see it, and
  before it has done any work, it restarts onto a release it staged, at
  any hour. The version it joined on is kept, so a new version that fails
  its first start rolls back to it. While a machine restarts onto a new
  release, your other machines no longer see it as not running.

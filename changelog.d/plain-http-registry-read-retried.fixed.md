- **A call to a registry over plain `http://` no longer fails as "cannot
  reach" when the machine's server is interrupted mid-read.** A run the
  server started ending at the moment it read the registry's answer broke
  the read, and an assistant request said its notebook could not be
  written. Such a read is now made again. HTTPS registries were not
  affected.

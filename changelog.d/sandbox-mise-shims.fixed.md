- **Sandboxed commands find a mise-managed Rust toolchain.** mise's shim
  directories are taken off the sandbox's search path, since mise cannot
  read its config from the home the sandbox replaces. When only the shims
  led to `cargo`, the cargo home's `bin` takes their place, ahead of a
  distribution's `cargo` in `/usr/bin`, so `cargo` resolves to rustup's;
  `RUSTUP_TOOLCHAIN`, which mise pins the toolchain with, now reaches the
  command. Other tools reached only through mise's shims (node, python, …)
  are not on the sandbox's path.

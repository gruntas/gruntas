- **Sandboxed commands find a mise-managed Rust toolchain.** mise's shim
  directories are taken off the sandbox's search path, since mise cannot
  read its config from the home the sandbox replaces, so `cargo` resolves
  to rustup's in the cargo home, which is put on the path when only the
  shims led to it; `RUSTUP_TOOLCHAIN`, which mise pins the toolchain with,
  now reaches the command.

#!/usr/bin/env bash
# The browser device's module, built and wrapped: gruntas-wasm for
# wasm32-unknown-unknown, then wasm-bindgen's JavaScript and declarations for
# it, in target/wasm-pkg. `make wasm-check` holds the result to BRD-2, and the
# key origin's site (a later ticket) ships these files. wasm-bindgen's CLI
# must be the exact version the crate links, or its output does not load.
set -euo pipefail
cd "$(dirname "$0")/.."

want=$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/[^0-9.]/, "", $0); print; exit}' Cargo.lock)
have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)
if [ "$have" != "$want" ]; then
  echo "wasm-bindgen $want is needed, and this has ${have:-none}: cargo install wasm-bindgen-cli --version $want --locked" >&2
  exit 1
fi

CARGO_TARGET_DIR="$PWD/target/core-wasm" cargo build --locked -p gruntas-wasm --target wasm32-unknown-unknown --release
rm -rf target/wasm-pkg
wasm-bindgen --target web --out-dir target/wasm-pkg target/core-wasm/wasm32-unknown-unknown/release/gruntas_wasm.wasm

#!/bin/sh
# wasm-bindgen's CLI at the version Cargo.lock links (scripts/wasm_pkg.sh
# fails when they differ), from the project's release on GitHub, its archive
# checked against the sha256 published beside it, into ~/.cargo/bin. For CI
# on x86_64 Linux; anywhere else, cargo install builds it.
set -eu
version=$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/[^0-9.]/, ""); print; exit}' Cargo.lock)
name="wasm-bindgen-$version-x86_64-unknown-linux-musl"
if [ "$(uname -sm)" != "Linux x86_64" ]; then
	exec cargo install wasm-bindgen-cli --version "$version" --locked
fi
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
base="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$version"
curl -fsSL --retry 3 -o "$dir/$name.tar.gz" "$base/$name.tar.gz"
curl -fsSL --retry 3 -o "$dir/$name.tar.gz.sha256sum" "$base/$name.tar.gz.sha256sum"
# The sum file names the archive by a path of its build's; only the sum counts.
want=$(cut -d' ' -f1 "$dir/$name.tar.gz.sha256sum")
got=$(sha256sum "$dir/$name.tar.gz" | cut -d' ' -f1)
[ "$want" = "$got" ] || { echo "wasm-bindgen $version: sha256 $got, the release says $want" >&2; exit 1; }
tar -xzf "$dir/$name.tar.gz" -C "$dir"
mkdir -p "$HOME/.cargo/bin"
install -m 755 "$dir/$name/wasm-bindgen" "$dir/$name/wasm-bindgen-test-runner" "$HOME/.cargo/bin/"
"$HOME/.cargo/bin/wasm-bindgen" --version

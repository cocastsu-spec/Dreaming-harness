#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")"
test "$(wasm-bindgen --version)" = "wasm-bindgen 0.2.130" || { echo 'Requires wasm-bindgen-cli 0.2.130' >&2; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../target}"
cargo build --manifest-path ../crates/dreaming-web/Cargo.toml --target wasm32-unknown-unknown --release --locked
mkdir -p dist
wasm-bindgen "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/dreaming_web.wasm" --target web --no-typescript --out-dir dist
cp index.html app.css boot.js dist/

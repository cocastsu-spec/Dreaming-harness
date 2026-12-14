#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")"
test "$(wasm-bindgen --version)" = "wasm-bindgen 0.2.130" || { echo 'Requires wasm-bindgen-cli 0.2.130' >&2; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../target}"
cargo build --manifest-path ../crates/dreaming-web/Cargo.toml --target wasm32-unknown-unknown --release --locked
mkdir -p dist
# Keep symbol names in the Cargo artifact, not in every browser download.
wasm-bindgen "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/dreaming_web.wasm" \
  --target web --no-typescript --remove-name-section --out-dir dist
# Keep a single render-blocking stylesheet; no runtime CSS imports.
cat app.css navigation.css conversations.css settings.css > dist/app.css
cp index.html boot.js dist/

#!/bin/sh
# Builds the example apps into examples/dist, ready to be served:
#
#   examples/build.sh
#   python3 -m http.server --directory examples/dist 8000
#   cargo run -p shell -- localhost:8000/counter-rs.wasm
#
# The Go example is built only if TinyGo and wasm-tools are installed.
set -eu
cd "$(dirname "$0")"
mkdir -p dist

(cd counter-rs && cargo build --release --target wasm32-wasip2)
cp counter-rs/target/wasm32-wasip2/release/counter_rs.wasm dist/counter-rs.wasm

if command -v tinygo >/dev/null && command -v wasm-tools >/dev/null; then
    counter-go/build.sh "$PWD/dist/counter-go.wasm"
else
    echo "skipping counter-go: needs tinygo and wasm-tools" >&2
fi

ls -l dist

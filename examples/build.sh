#!/bin/sh
# Builds the example apps and documents into examples/dist, ready to be served:
#
#   examples/build.sh
#   examples/serve.py &
#   cargo run -p shell -- localhost:8000/index.doc.json
#
# The Go example is built only if TinyGo and wasm-tools are installed.
set -eu
cd "$(dirname "$0")"
mkdir -p dist

for app in counter-rs sketch-rs; do
    (cd "$app" && cargo build --release --target wasm32-wasip2)
    cp "$app/target/wasm32-wasip2/release/$(echo "$app" | tr - _).wasm" "dist/$app.wasm"
done

cp docs/*.doc.json dist/

if command -v tinygo >/dev/null && command -v wasm-tools >/dev/null; then
    counter-go/build.sh "$PWD/dist/counter-go.wasm"
else
    echo "skipping counter-go: needs tinygo and wasm-tools" >&2
fi

ls -l dist

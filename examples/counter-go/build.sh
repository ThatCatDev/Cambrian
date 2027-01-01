#!/bin/sh
# Builds the Go counter into a component at the path given as $1.
#
# TinyGo's runtime is written against WASI, so the component has to declare
# WASI's imports alongside the browser's UI interface, even though the browser
# provides none of them and stops an app that calls one. This puts both sets
# of interface files in one place for the build.
# gen/ is the Go the interface is called through, generated from
# wit/ui.wit. It is kept in the repository and is NOT made again here, so
# when ui.wit changes, make it again or the app lays its values out the old
# way and is stopped:
#
#   mkdir -p build/only && cp ../../wit/ui.wit build/only/ && rm -rf gen
#   go run go.bytecodealliance.org/cmd/wit-bindgen-go@v0.6.2 generate \
#       --world app --out gen -p counter-go/gen build/only
set -eu
cd "$(dirname "$0")"
out=$1

wasi="$(tinygo env TINYGOROOT)/lib/wasi-libc/wasi/p2/wit/deps"
version=$(ls "$wasi" | sed -n 's/^wasi-cli-//p')

rm -rf build
mkdir -p build/wit/deps/browser-ui
cp -R "$wasi"/. build/wit/deps/
cp ../../wit/ui.wit build/wit/deps/browser-ui/
cat > build/wit/world.wit <<WIT
package example:counter-go;

world app {
    include browser:ui/app@0.1.0;
    include wasi:cli/imports@$version;
}
WIT

tinygo build -target=wasip2 -no-debug \
    --wit-package build/wit --wit-world example:counter-go/app -o "$out" .

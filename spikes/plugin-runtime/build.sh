#!/bin/sh
# Builds everything the measurements use: the guest modules, one `rtbench` binary per
# runtime option (target/bin/rtbench-<variant>), the widget's QuickJS bytecode for the
# WebAssembly and native engines, and the Wizer snapshot of the JavaScript guest.
# Needs the wasm32-unknown-unknown Rust target and clang with the wasm32 back end.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$here/target/bin"

cargo build --release --target wasm32-unknown-unknown --manifest-path "$here/guests/Cargo.toml"

host() {
    variant=$1
    shift
    cargo build --release --manifest-path "$here/host/Cargo.toml" "$@"
    cp "$here/host/target/release/rtbench" "$here/target/bin/rtbench-$variant"
}
host none
host wasmi --features wasmi
host wasmtime --features wasmtime
host pulley --features pulley
host qjs --features qjs
host tools --features wasmi,wasmtime,pulley,qjs,wizer

tools="$here/target/bin/rtbench-tools"
"$tools" compile-js --rt wasmi --guest js --root "$here" --out "$here/target/widget.wasm.qjsbc"
"$tools" compile-js --rt native --guest js --root "$here" --out "$here/target/widget.native.qjsbc"
"$tools" wizen --rt wasmtime --guest js --root "$here" --out "$here/target/widget.wizer.wasm"

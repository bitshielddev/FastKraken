#!/bin/bash
set -euo pipefail

client=$(cd "$(dirname "$0")" && pwd)
cd "$client"
target=wasm32-unknown-unknown
wasm=target/$target/release/fk_remote_client.wasm

cargo build --locked --release --target "$target"
mkdir -p dist
find dist -mindepth 1 -delete
tools/bin/wasm-bindgen --target web --no-typescript --out-dir dist/pkg "$wasm"
cp web/* dist/

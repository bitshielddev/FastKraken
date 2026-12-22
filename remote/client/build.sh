#!/bin/bash
set -euo pipefail

client=$(cd "$(dirname "$0")" && pwd)
cd "$client"
target=wasm32-unknown-unknown
wasm=target/$target/release/fk_remote_client.wasm
bindgen=0.2.130
archive=wasm-bindgen-$bindgen-aarch64-apple-darwin.tar.gz
archive_sum=b90ddb9357f584b1af897d58ad77e4cce2b48fc17e2a967bc249a87f72809444

if [[ $(tools/bin/wasm-bindgen --version 2>/dev/null) != "wasm-bindgen $bindgen" ]]; then
    if [[ $(uname -sm) != "Darwin arm64" ]]; then
        echo "Put wasm-bindgen $bindgen in $client/tools/bin first." >&2
        exit 1
    fi
    mkdir -p tools/bin
    fetched=$(mktemp -d tools/.fetched.XXXXXX)
    trap 'rm -rf "$fetched"' EXIT
    curl --fail --location --silent --show-error --retry 2 -o "$fetched/$archive" \
        "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$bindgen/$archive"
    if [[ $(shasum -a 256 "$fetched/$archive" | cut -d' ' -f1) != "$archive_sum" ]]; then
        echo "SHA-256 verification failed for $archive" >&2
        exit 1
    fi
    tar -xzf "$fetched/$archive" -C "$fetched" --strip-components 1
    if [[ $("$fetched/wasm-bindgen" --version) != "wasm-bindgen $bindgen" ]]; then
        echo "Unexpected wasm-bindgen in the verified archive" >&2
        exit 1
    fi
    mv -f "$fetched/wasm-bindgen" tools/bin/wasm-bindgen
fi
if [[ ! -d $(rustc --print target-libdir --target "$target") ]]; then
    rustup target add "$target"
fi

cargo build --locked --release --target "$target" --target-dir target
mkdir -p dist
find dist -mindepth 1 -delete
tools/bin/wasm-bindgen --target web --no-typescript --out-dir dist/pkg "$wasm"
cp web/* dist/

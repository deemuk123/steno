#!/bin/sh
# Builds the try-it page into web/dist. Needs Rust with the
# wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown)
# and Node with the packages of package.json (npm ci).
set -eu
cd "$(dirname "$0")"
mkdir -p dist
cargo build --release --locked --target wasm32-unknown-unknown --manifest-path engine/Cargo.toml
cp engine/target/wasm32-unknown-unknown/release/steno_web.wasm dist/steno.wasm
npx esbuild tokenizer-entry.js --bundle --format=esm --minify --log-level=warning --outfile=dist/tokenizer.js
cp index.html steno.js app.js dist/
mkdir -p dist/samples
cp ../bench/corpus/tool-output/find-node-modules.txt ../bench/corpus/tool-output/grep-absolute.txt ../bench/corpus/tool-output/cargo-test.txt dist/samples/
echo "built web/dist"

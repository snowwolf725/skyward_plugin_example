#!/usr/bin/env bash
# Build the plug-in library for Android and wrap it with resources/ into a
# Skyward install package. Extra arguments are forwarded to the packer, e.g.
#   ./build.sh --out /tmp/image-browser.zip
set -euo pipefail

cd "$(dirname "$0")"

cargo ndk -t arm64-v8a --platform 30 build --release
cargo run --bin pack --features pack -- "$@"

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
cargo ndk -t arm64-v8a --platform 30 build --release
cargo run --bin pack --features pack -- "$@"

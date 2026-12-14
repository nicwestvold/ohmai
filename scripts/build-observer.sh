#!/bin/bash
# Use the same architectures as the app. Keep the developer's home out of Rust panics.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
export CARGO_PROFILE_RELEASE_STRIP=symbols
export CARGO_TARGET_DIR="$PWD/target"
bins=()
for arch in "$@"; do
  case "$arch" in
    arm64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) echo "Unsupported observer architecture $arch" >&2; exit 1 ;;
  esac
  cargo build --release --locked --offline -p ohmai-cli --target "$target"
  bins+=("$CARGO_TARGET_DIR/$target/release/ohmai")
done
lipo -create "${bins[@]}" -output "$CARGO_TARGET_DIR/ohmai-observer"

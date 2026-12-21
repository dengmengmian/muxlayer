#!/usr/bin/env bash
# Builds the portable Rust core as static libraries for the Apple hosts.
# Usage: scripts/build-apple-core.sh [--macos-only]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MACOS_ONLY=false
if [[ "${1:-}" == "--macos-only" ]]; then
  MACOS_ONLY=true
fi

echo "==> macOS arm64"
cargo build -p meshvia-ffi --release --target aarch64-apple-darwin
echo "==> macOS x86_64"
cargo build -p meshvia-ffi --release --target x86_64-apple-darwin
mkdir -p native/apple/build/macos
lipo -create \
  target/aarch64-apple-darwin/release/libmeshvia_ffi.a \
  target/x86_64-apple-darwin/release/libmeshvia_ffi.a \
  -output native/apple/build/macos/libmeshvia_ffi.a
lipo -info native/apple/build/macos/libmeshvia_ffi.a

if [[ "$MACOS_ONLY" == "true" ]]; then
  exit 0
fi

echo "==> iOS device arm64"
cargo build -p meshvia-ffi --release --target aarch64-apple-ios
echo "==> iOS simulator arm64"
cargo build -p meshvia-ffi --release --target aarch64-apple-ios-sim
mkdir -p native/apple/build/ios-device native/apple/build/ios-sim
cp target/aarch64-apple-ios/release/libmeshvia_ffi.a native/apple/build/ios-device/
cp target/aarch64-apple-ios-sim/release/libmeshvia_ffi.a native/apple/build/ios-sim/
echo "Apple core libraries are ready under native/apple/build/."

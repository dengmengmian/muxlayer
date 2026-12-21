#!/usr/bin/env bash
# Local P0 verification. This script runs the checks that do not require a
# signed build, a Windows machine, an Android SDK or a physical mobile device.
# A passing run is NOT real-device acceptance and does not make P0 PASS.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "==> Rust format"
cargo fmt --all -- --check
echo "==> Rust clippy"
cargo clippy --workspace --all-targets -- -D warnings
echo "==> Rust tests"
cargo test --workspace
echo "==> Windows cross-check"
cargo check --target x86_64-pc-windows-msvc -p meshvia-windows-host
echo "==> Android Rust cross-check"
cargo check --target aarch64-linux-android -p meshvia-jni
echo "==> Frontend"
(
  cd apps/client
  npm ci --no-audit --no-fund
  npm run build
)
echo "==> Tauri backend"
(
  cd apps/client/src-tauri
  cargo test
)
echo "==> Apple core libraries"
scripts/build-apple-core.sh
echo "==> macOS unsigned native build"
(
  cd native/apple
  xcodebuild -project MeshViaApple.xcodeproj -target MeshViaMacHost \
    -configuration Debug SYMROOT="$PWD/build/macos-sym" OBJROOT="$PWD/build/macos-obj" \
    CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build
)
echo "==> iOS simulator unsigned build"
(
  cd native/apple
  xcodebuild -project MeshViaApple.xcodeproj -target MeshViaIOS \
    -sdk iphonesimulator -configuration Debug \
    SYMROOT="$PWD/build/ios-sim-sym" OBJROOT="$PWD/build/ios-sim-obj" \
    ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build
)
echo "Local checks completed. Real-device gates remain BLOCKED unless separately executed."

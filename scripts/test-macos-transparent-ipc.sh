#!/usr/bin/env bash
# Compiles the transparent extension IPC source with the contract tests and
# runs them against real local Unix sockets. No system extension activation is
# required.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SRC="$ROOT/native/macos/transparent-extension"
OUT="$(mktemp -d "${TMPDIR:-/tmp}/muxlayer-transparent-ipc.XXXXXX")"
trap 'rm -rf "$OUT"' EXIT

swiftc -O \
  -target arm64-apple-macos15.0 \
  -module-name MuxLayerTransparentTests \
  -framework NetworkExtension -framework Network -framework Security -framework Foundation \
  "$SRC/TransparentIPC.swift" "$SRC/tests/IPCContractTests.swift" \
  -o "$OUT/ipc-contract-tests"
"$OUT/ipc-contract-tests"

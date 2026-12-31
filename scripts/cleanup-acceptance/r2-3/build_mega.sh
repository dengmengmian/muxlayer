#!/usr/bin/env bash
# Build the isolated mega workspace fixtures for R2.3 large-scale scenarios.
set -uo pipefail
: "${R23_LAB:=/private/tmp/muxlayer-cleanup-center-r2-3-r7}"
WS="$R23_LAB/lab/roots/root-b/mega-ws"
HOST_HOME="${HOST_HOME:-$HOME}"
export HOME="$R23_LAB/lab/home"
export CARGO_HOME="$R23_LAB/cargo-home"
export RUSTUP_HOME="${HOST_RUSTUP_HOME:-$HOST_HOME/.rustup}"
export RUSTUP_AUTO_INSTALL=0
mkdir -p "$R23_LAB/evidence"
LOG="$R23_LAB/evidence/mega-build.log"
: > "$LOG"
cd "$WS" || exit 1
echo "=== debug default ===" >> "$LOG"
cargo build --workspace --tests --bins >> "$LOG" 2>&1; echo "rc1=$?" >> "$LOG"
echo "=== debug all-features ===" >> "$LOG"
cargo build --workspace --tests --bins --all-features >> "$LOG" 2>&1; echo "rc2=$?" >> "$LOG"
echo "=== release default ===" >> "$LOG"
cargo build --workspace --release --bins >> "$LOG" 2>&1; echo "rc3=$?" >> "$LOG"
echo "=== test no-run default ===" >> "$LOG"
cargo test --workspace --no-run >> "$LOG" 2>&1; echo "rc4=$?" >> "$LOG"
echo "DONE" >> "$LOG"
touch "$R23_LAB/evidence/mega-build-done"

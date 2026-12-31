#!/bin/bash
# Rebuild the macOS Accessibility/CGEvent helper binaries from tracked Swift
# sources. Requires Xcode Command Line Tools (swiftc).
set -euo pipefail
cd "$(dirname "$0")"
swiftc r3ui.swift -o r3ui
swiftc r3win.swift -o r3win
echo "built r3ui + r3win"

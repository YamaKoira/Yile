#!/usr/bin/env bash
# Builds Yile and Yarn's helper (release). Then install with: scripts/install.sh
# Extra arguments go straight to cargo, e.g. ./build.sh --locked
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

VER=$(grep -m1 '^version' Cargo.toml | cut -d '"' -f 2)
echo "========================================"
echo "            Yile ${VER}"
echo "========================================"
echo

if ! command -v cargo >/dev/null 2>&1; then
    echo "ERROR: Cargo was not found. Install Rust: sudo pacman -S rust   (or use https://rustup.rs/)" >&2
    exit 1
fi
if ! command -v cc >/dev/null 2>&1; then
    echo "ERROR: No C compiler/linker was found. Install one: sudo pacman -S base-devel" >&2
    exit 1
fi

if ! cargo build --release --bins "$@"; then
    echo
    echo "BUILD FAILED." >&2
    exit 1
fi

echo
echo "BUILD SUCCESSFUL"
echo "Output: $PWD/target/release/yile (and yarn-host)"
echo "Install it with: bash scripts/install.sh"

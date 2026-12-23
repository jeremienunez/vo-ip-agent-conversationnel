#!/usr/bin/env bash
# Install what the development needs, besides Docker and SIPp.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v rustup >/dev/null 2>&1; then
  echo "rustup is required: see https://rustup.rs" >&2
  exit 1
fi

# The version and the components of rust-toolchain.toml.
rustup toolchain install
rustup component add llvm-tools

command -v cargo-llvm-cov >/dev/null 2>&1 || cargo install --locked cargo-llvm-cov
command -v cargo-deny >/dev/null 2>&1 || cargo install --locked cargo-deny

command -v sipp >/dev/null 2>&1 ||
  echo "sipp is missing: the tests of crates/signalling/tests/sipp.rs need it" >&2
echo "Ready. Try: make help"

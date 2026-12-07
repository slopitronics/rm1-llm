#!/usr/bin/env bash
# Cross-build rm1-llm for the reMarkable 1 (armv7, glibc 2.39 on fw 3.28).
# Output: target/armv7-unknown-linux-gnueabihf/release/rm1-llm
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
# Pin the glibc version so the binary never needs a newer one than the tablet has.
GLIBC="${RM1_GLIBC:-2.39}"
cargo zigbuild --release --target "armv7-unknown-linux-gnueabihf.$GLIBC" "$@"
ls -l target/armv7-unknown-linux-gnueabihf/release/rm1-llm

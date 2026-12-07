#!/usr/bin/env bash
# Set up an Ubuntu x86_64 machine to build rm1-llm for the reMarkable 1.
# User-level only: no sudo, no Docker. Safe to re-run.
#
# Installs:
#   - rustup + stable Rust (if missing), target armv7-unknown-linux-gnueabihf
#   - Zig (used by cargo-zigbuild as the cross C compiler/linker) under ~/.local/opt
#   - cargo-zigbuild
# Needs: curl, tar, xz-utils, python3 (all in a default Ubuntu install).
set -euo pipefail

ZIG_VERSION="${ZIG_VERSION:-0.17.1}"
ZIG_SHA256="${ZIG_SHA256:-3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a}"
TARGET=armv7-unknown-linux-gnueabihf
PREFIX="$HOME/.local"

say() { printf '\n== %s\n' "$*"; }

say "Rust"
if ! command -v rustup >/dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi
rustup toolchain install stable --profile minimal >/dev/null
rustup target add "$TARGET"
rustc --version

say "Zig $ZIG_VERSION"
ZIG_DIR="$PREFIX/opt/zig-x86_64-linux-$ZIG_VERSION"
if [ ! -x "$ZIG_DIR/zig" ]; then
    tmp=$(mktemp -d)
    curl -sSfL -o "$tmp/zig.tar.xz" "https://ziglang.org/download/$ZIG_VERSION/zig-x86_64-linux-$ZIG_VERSION.tar.xz"
    echo "$ZIG_SHA256  $tmp/zig.tar.xz" | sha256sum -c -
    mkdir -p "$PREFIX/opt"
    tar -xJf "$tmp/zig.tar.xz" -C "$PREFIX/opt"
    rm -rf "$tmp"
fi
mkdir -p "$PREFIX/bin"
ln -sfn "$ZIG_DIR/zig" "$PREFIX/bin/zig"
"$PREFIX/bin/zig" version

say "cargo-zigbuild"
if ! command -v cargo-zigbuild >/dev/null && [ ! -x "$HOME/.cargo/bin/cargo-zigbuild" ]; then
    cargo install --locked cargo-zigbuild
fi
"$HOME/.cargo/bin/cargo-zigbuild" --version

case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) echo; echo "NOTE: add $PREFIX/bin and ~/.cargo/bin to PATH (e.g. in ~/.bashrc):"
       echo '  export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"' ;;
esac

say "Done. Build with: tools/build.sh"

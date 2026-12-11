#!/usr/bin/env bash
# Build rm1-minivmac: Mini vMac (Mac Plus, GPL-2) with our own windowless glue OSGLURM1.c
# (plan C12, specs/mac.md "Local Mac"). Needs gcc (for the setup tool and the host build)
# and, for the tablet, zig (tools/setup-dev.sh installs it).
#
#   tools/minivmac/build.sh host     -> target/minivmac/host/rm1-minivmac   (dev box, for tests)
#   tools/minivmac/build.sh tablet   -> target/minivmac/tablet/rm1-minivmac (armv7, glibc 2.39)
set -euo pipefail

VERSION=36.04
URL="https://www.gryphel.com/d/minivmac/minivmac-$VERSION/minivmac-$VERSION.src.tgz"
SHA256=9b7343cec87723177a203e69ad3baf20f49b4e8f03619e366c4bf2705167dfa4
GLIBC=2.39

which="${1:-host}"
case "$which" in
    host) target=lx64; cc=(gcc); strip=(strip) ;;
    tablet) target=larm; cc=(zig cc -target "arm-linux-gnueabihf.$GLIBC" -mcpu=cortex_a9); strip=(true) ;;
    *) echo "usage: $0 host|tablet" >&2; exit 2 ;;
esac

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
work="$root/target/minivmac"
tgz="$work/dl/minivmac-$VERSION.src.tgz"

mkdir -p "$work/dl"
if [ ! -f "$tgz" ]; then
    curl -sSfL -o "$tgz.part" "$URL"
    mv "$tgz.part" "$tgz"
fi
echo "$SHA256  $tgz" | sha256sum -c --quiet -

# A fresh tree each time: the setup tool writes into it.
tree="$work/$which"
rm -rf "$tree"
mkdir -p "$tree"
tar -xzf "$tgz" -C "$tree" --strip-components=1

cd "$tree"
gcc -O1 -o setup_t setup/tool.c
# -m Plus: a Mac Plus. -sound 0: no sound (the tablet has none). -drives 16: room for a
# library (MAC-16; 6 by default). The speed is our --speed.
./setup_t -t "$target" -m Plus -sound 0 -drives 16 > setup.sh
bash setup.sh > /dev/null

# Our glue has no window: drop the X11 headers from the generated platform config.
sed -i '/#include <X11\//d' cfg/CNFGRAPI.h
cp "$here/OSGLURM1.c" src/

# -fno-strict-overflow: the 68000 core checks a jump stayed in its block by comparing host
# pointers after adding the distance (m68k_setpc). On 32-bit hosts that sum wraps, and clang
# (zig cc) drops the check as impossible: Apple's ROM jumps with junk in the address's top byte
# and the emulator ran off into nowhere (segfault on the tablet, 2026-12-10).
flags=(-c -Wall -Wmissing-prototypes -Wno-uninitialized -Wundef -Wstrict-prototypes -Wno-unused-function -Wno-unused-variable
    -Icfg/ -Isrc/ -Os -fno-strict-overflow)
mkdir -p bld
objs=()
for f in MINEM68K OSGLURM1 GLOBGLUE M68KITAB VIAEMDEV IWMEMDEV SCCEMDEV RTCEMDEV ROMEMDEV \
        SCSIEMDV SONYEMDV SCRNEMDV MOUSEMDV KBRDEMDV PROGMAIN; do
    "${cc[@]}" "src/$f.c" -o "bld/$f.o" "${flags[@]}" &
    objs+=("bld/$f.o")
done
wait
"${cc[@]}" -o rm1-minivmac "${objs[@]}" -s
"${strip[@]}" rm1-minivmac 2>/dev/null || true
cp COPYING.txt "$tree/COPYING"
ls -l "$tree/rm1-minivmac"

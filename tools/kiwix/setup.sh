#!/usr/bin/env bash
# Local Wikipedia for rm1-llm (plan C4): installs kiwix-serve and downloads a Wikipedia ZIM,
# both checked against Kiwix's published checksums. User-level, no sudo, no Docker.
# Safe to re-run: finished steps are skipped, an interrupted download resumes.
#
#   tools/kiwix/setup.sh                 # tools + Wikipedia (foreground; hours)
#   tools/kiwix/setup.sh --background    # same, detached; progress in $KIWIX_DIR/download.log
#   tools/kiwix/setup.sh --service       # also install + start the kiwix-serve user service
#
# Settings (environment): KIWIX_DIR, ZIM (file name without .zim), TOOLS_VERSION.
# Pick a newer ZIM from https://download.kiwix.org/zim/wikipedia/ (see tools/kiwix/README.md).
set -euo pipefail
KIWIX_DIR=${KIWIX_DIR:-/mnt/model-cache/wikipedia-kiwix}
ZIM=${ZIM:-wikipedia_en_all_maxi_2026-08}
TOOLS_VERSION=${TOOLS_VERSION:-3.8.2}
# Where the .zim comes from. The checksum always comes from download.kiwix.org itself. Mirrors
# differ a lot in speed: list them with `curl -sL <zim url>.meta4` and time a few (README).
MIRROR=${MIRROR:-https://download.kiwix.org/zim/wikipedia}
OPT=$HOME/.local/opt
TOOLS=$OPT/kiwix-tools_linux-x86_64-$TOOLS_VERSION
HERE=$(cd "$(dirname "$0")" && pwd)

if [ "${1:-}" = "--background" ]; then
    mkdir -p "$KIWIX_DIR"
    setsid nohup "$0" > "$KIWIX_DIR/download.log" 2>&1 < /dev/null &
    echo "running in the background: tail -f $KIWIX_DIR/download.log"
    exit 0
fi

# 1. kiwix-tools (kiwix-serve). Kiwix publishes only an MD5 for these, so the archive comes
#    from the master server (not a mirror) over HTTPS and is compared with that MD5.
if [ ! -x "$TOOLS/kiwix-serve" ]; then
    mkdir -p "$OPT"
    T=kiwix-tools_linux-x86_64-$TOOLS_VERSION.tar.gz
    curl -fsSL -o "$OPT/$T" "https://master.download.kiwix.org/release/kiwix-tools/$T"
    want=$(curl -fsSL "https://download.kiwix.org/release/kiwix-tools/$T.md5" | cut -d' ' -f1)
    got=$(md5sum "$OPT/$T" | cut -d' ' -f1)
    [ "$want" = "$got" ] || { echo "kiwix-tools checksum mismatch ($got, want $want)"; rm -f "$OPT/$T"; exit 1; }
    tar xzf "$OPT/$T" -C "$OPT" && rm -f "$OPT/$T"
fi
"$TOOLS/kiwix-serve" --version | sed -n 1p   # not head: it closes the pipe early, which pipefail turns into an exit

# 2. The ZIM file, resumable, then checked against Kiwix's SHA-256.
mkdir -p "$KIWIX_DIR"
cd "$KIWIX_DIR"
F=$ZIM.zim
if [ -f "$F.verified" ]; then
    echo "$F already downloaded and verified"
else
    curl -fsSL -o "$F.sha256" "https://download.kiwix.org/zim/wikipedia/$F.sha256"
    until curl -L --fail -C - --retry 20 --retry-delay 10 -o "$F" "$MIRROR/$F"; do
        echo "$(date) download interrupted, retrying in 60 s"; sleep 60
    done
    echo "$(date) checking SHA-256 (takes a few minutes)..."
    sha256sum -c "$F.sha256" && date > "$F.verified"
fi

# 3. Optional: the user service serving it on the LAN (port 8090).
if [ "${1:-}" = "--service" ]; then
    mkdir -p "$HOME/.config/systemd/user"
    sed -e "s|@TOOLS@|$TOOLS|g" -e "s|@ZIM@|$KIWIX_DIR/$F|g" "$HERE/kiwix-serve.service" \
        > "$HOME/.config/systemd/user/kiwix-serve.service"
    systemctl --user daemon-reload
    systemctl --user enable --now kiwix-serve
    systemctl --user --no-pager status kiwix-serve | head -n 5
fi

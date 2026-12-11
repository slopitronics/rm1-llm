#!/usr/bin/env bash
# Build and copy rm1-llm to the tablet (dev machine side). Never touches /etc: the service is
# (re)started only if install.sh has already been run on the tablet.
#   tools/deploy.sh [root@192.168.1.191]
set -euo pipefail
cd "$(dirname "$0")/.."
HOST="${1:-${RM1_HOST:-root@192.168.1.191}}"
DIR=/home/root/rm1-llm
tools/build.sh
ssh -o BatchMode=yes "$HOST" "mkdir -p $DIR/fonts"
# Copy to a temp name then rename, so a running daemon's binary is replaced atomically.
scp -q target/armv7-unknown-linux-gnueabihf/release/rm1-llm "$HOST:$DIR/rm1-llm.new"
scp -q deploy/rm1-llm.service deploy/install.sh config.example.toml "$HOST:$DIR/"
scp -q deploy/fonts/NotoSansMath-Regular.ttf deploy/fonts/OFL-1.1.txt "$HOST:$DIR/fonts/"
# C12 (MAC-12): the Mac Plus emulator, if built (tools/minivmac/build.sh tablet), with its licence.
if [ -x target/minivmac/tablet/rm1-minivmac ]; then
    ssh -o BatchMode=yes "$HOST" "mkdir -p $DIR/mac"
    scp -q target/minivmac/tablet/rm1-minivmac "$HOST:$DIR/rm1-minivmac.new"
    scp -q target/minivmac/tablet/COPYING "$HOST:$DIR/rm1-minivmac.COPYING"
    ssh -o BatchMode=yes "$HOST" "mv $DIR/rm1-minivmac.new $DIR/rm1-minivmac && chmod +x $DIR/rm1-minivmac"
fi
ssh -o BatchMode=yes "$HOST" "mv $DIR/rm1-llm.new $DIR/rm1-llm && chmod +x $DIR/rm1-llm $DIR/install.sh
  if [ ! -f $DIR/config.toml ]; then cp $DIR/config.example.toml $DIR/config.toml; echo 'created config.toml from the example'; fi
  if systemctl is-enabled rm1-llm >/dev/null 2>&1; then cmp -s $DIR/rm1-llm.service /etc/systemd/system/rm1-llm.service || echo 'unit file changed: run  sh $DIR/install.sh  on the tablet'; systemctl daemon-reload && systemctl restart rm1-llm && echo 'service restarted'; else echo 'service not installed: run  sh $DIR/install.sh  on the tablet'; fi"

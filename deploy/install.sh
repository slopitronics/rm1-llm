#!/bin/sh
# Runs ON THE TABLET. Idempotent: installs and starts the rm1-llm service.
# The unit is COPIED into /etc, not symlinked: systemd loads units before /home is mounted, so
# a link into /home is dangling at boot and the service silently never starts (found 2026-12-06).
# Re-run after every firmware update:   sh /home/root/rm1-llm/install.sh
# Undo:                                 sh /home/root/rm1-llm/install.sh --uninstall
set -e
DIR=/home/root/rm1-llm
UNIT=/etc/systemd/system/rm1-llm.service
if [ "$1" = "--uninstall" ]; then
    systemctl disable --now rm1-llm 2>/dev/null || true
    rm -f "$UNIT"
    systemctl daemon-reload
    echo "rm1-llm service removed (files in $DIR kept)"
    exit 0
fi
[ -x "$DIR/rm1-llm" ] || { echo "missing $DIR/rm1-llm"; exit 1; }
[ -f "$DIR/config.toml" ] || echo "warning: no $DIR/config.toml; the panel will say 'No config'"
# Old installs: drop the symlinks (the unit and its .wants link pointed into /home).
systemctl disable rm1-llm 2>/dev/null || true
rm -f "$UNIT"
cp "$DIR/rm1-llm.service" "$UNIT"
systemctl daemon-reload
systemctl enable rm1-llm
systemctl restart rm1-llm
sleep 1
systemctl --no-pager status rm1-llm | head -n 5

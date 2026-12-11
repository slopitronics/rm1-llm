#!/usr/bin/env bash
# One-time host setup for the rm1-llm classic Mac (plan C12), run with sudo on the dev machine:
#   sudo tools/mac/install-host.sh
# Needs Docker and gVisor (tools/web/install-host.sh installs both). Creates the Mac's own
# isolated network and profile volume, builds the image and starts the rm1-mac system service.
# Re-run after changing the Dockerfile, the unit or this script. mac.py is mounted read-only
# from tools/mac/ and restarts itself when the file changes, so editing it needs no sudo.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run with sudo"; exit 1; }
HERE=$(cd "$(dirname "$0")" && pwd)
command -v docker >/dev/null || { echo "no docker: run tools/web/install-host.sh first"; exit 1; }
docker info 2>/dev/null | grep -q runsc || { echo "no gVisor runtime: run tools/web/install-host.sh first"; exit 1; }

docker network inspect rm1mac >/dev/null 2>&1 || docker network create --driver bridge \
    --subnet 172.30.93.0/24 -o com.docker.network.bridge.name=br-rm1mac rm1mac
docker volume inspect rm1-mac-profile >/dev/null 2>&1 || docker volume create rm1-mac-profile >/dev/null
install -D -m 755 "$HERE/firewall.sh" /usr/local/lib/rm1-mac/firewall.sh
# Docker's built-in resolver doesn't work under gVisor's network stack: public resolvers.
printf 'nameserver 1.1.1.1\nnameserver 9.9.9.9\n' > /usr/local/lib/rm1-mac/resolv.conf
docker build -t rm1-mac "$HERE"
sed "s|@HERE@|$HERE|g" "$HERE/rm1-mac.service" > /etc/systemd/system/rm1-mac.service
systemctl daemon-reload
systemctl enable rm1-mac.service
systemctl restart rm1-mac.service

# Check the isolation: the public internet yes, the LAN and this host no.
for _ in $(seq 30); do
    docker exec rm1-mac true 2>/dev/null && curl -s -o /dev/null --max-time 2 http://127.0.0.1:8093/ && break
    sleep 1
done
docker exec rm1-mac true 2>/dev/null || { echo "FAIL: container not running: journalctl -u rm1-mac -n 30"; exit 1; }
probe() { docker exec rm1-mac python3 -c "import socket,sys; socket.create_connection((sys.argv[1], int(sys.argv[2])), 4)" "$1" "$2" >/dev/null 2>&1; }
probe 1.1.1.1 443 && echo "ok: internet reachable" || echo "FAIL: no internet from the container"
for t in "192.168.1.1 80" "192.168.1.25 22" "192.168.1.25 8091" "192.168.1.5 8000"; do
    probe $t && echo "FAIL: container reached $t" || echo "ok: $t blocked"
done
[ "$(docker inspect -f '{{.HostConfig.Runtime}}' rm1-mac)" = runsc ] && echo "ok: runtime runsc (gVisor)" || echo "FAIL: not under gVisor"
[ "$(docker inspect -f '{{.HostConfig.Init}}' rm1-mac)" = true ] && echo "ok: an init reaps the browser's exited helpers" || echo "FAIL: no --init (zombie processes pile up)"
curl -s --max-time 2 http://127.0.0.1:8093/ >/dev/null && echo "ok: service answers on :8093" || echo "FAIL: no answer on :8093"

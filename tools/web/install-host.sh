#!/usr/bin/env bash
# One-time host setup for the rm1-llm web renderer (plan C5), run with sudo on the dev machine:
#   sudo tools/web/install-host.sh
# Installs Docker (Ubuntu's docker.io) and gVisor (runsc, from gvisor.dev's apt repo), creates
# the isolated network, builds the image and starts the rm1-web system service. Re-run after
# changing the Dockerfile or this script. browse.py is mounted read-only from tools/web/ and
# restarts itself when the file changes, so editing it needs no sudo. Nobody is added to the docker group.
set -euo pipefail
[ "$(id -u)" = 0 ] || { echo "run with sudo"; exit 1; }
HERE=$(cd "$(dirname "$0")" && pwd)

if ! command -v docker >/dev/null; then
    apt-get update
    apt-get install -y docker.io
fi
if ! command -v runsc >/dev/null; then
    apt-get install -y curl gnupg
    curl -fsSL https://gvisor.dev/archive.key | gpg --dearmor --yes -o /usr/share/keyrings/gvisor-archive-keyring.gpg
    echo "deb [arch=$(dpkg --print-architecture) signed-by=/usr/share/keyrings/gvisor-archive-keyring.gpg] https://storage.googleapis.com/gvisor/releases release main" \
        > /etc/apt/sources.list.d/gvisor.list
    apt-get update
    apt-get install -y runsc
fi
if ! docker info 2>/dev/null | grep -q runsc; then
    runsc install          # adds the runsc runtime to /etc/docker/daemon.json
    systemctl restart docker
fi

docker network inspect rm1web >/dev/null 2>&1 || docker network create --driver bridge \
    --subnet 172.30.91.0/24 -o com.docker.network.bridge.name=br-rm1web rm1web
install -D -m 755 "$HERE/firewall.sh" /usr/local/lib/rm1-web/firewall.sh
# Docker's built-in resolver (127.0.0.11) doesn't work under gVisor's network stack: public
# resolvers, mounted over the container's /etc/resolv.conf.
printf 'nameserver 1.1.1.1\nnameserver 9.9.9.9\n' > /usr/local/lib/rm1-web/resolv.conf
docker build -t rm1-web "$HERE"
sed "s|@HERE@|$HERE|g" "$HERE/rm1-web.service" > /etc/systemd/system/rm1-web.service
systemctl daemon-reload
systemctl enable rm1-web.service
systemctl restart rm1-web.service

# Check the isolation: the public internet yes, the LAN and this host no.
for _ in $(seq 30); do
    docker exec rm1-web true 2>/dev/null && curl -s -o /dev/null --max-time 2 http://127.0.0.1:8091/ && break
    sleep 1
done
docker exec rm1-web true 2>/dev/null || { echo "FAIL: container not running: journalctl -u rm1-web -n 30"; exit 1; }
probe() { docker exec rm1-web python3 -c "import socket,sys; socket.create_connection((sys.argv[1], int(sys.argv[2])), 4)" "$1" "$2" >/dev/null 2>&1; }
probe 1.1.1.1 443 && echo "ok: internet reachable" || echo "FAIL: no internet from the container"
for t in "192.168.1.1 80" "192.168.1.25 22" "192.168.1.25 8090" "192.168.1.5 8000"; do
    probe $t && echo "FAIL: container reached $t" || echo "ok: $t blocked"
done
[ "$(docker inspect -f '{{.HostConfig.Runtime}}' rm1-web)" = runsc ] && echo "ok: runtime runsc (gVisor)" || echo "FAIL: not under gVisor"
[ "$(docker inspect -f '{{.HostConfig.Init}}' rm1-web)" = true ] && echo "ok: an init reaps the browser's exited helpers" || echo "FAIL: no --init (zombie processes pile up)"
docker exec rm1-web cat /proc/version 2>/dev/null | sed 's/^/kernel seen inside: /'
curl -s --max-time 2 http://127.0.0.1:8091/ >/dev/null && echo "ok: service answers on :8091" || echo "FAIL: no answer on :8091"

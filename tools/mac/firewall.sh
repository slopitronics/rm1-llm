#!/bin/sh
# MAC-9: the rm1-mac container may reach the public internet only (as tools/web/firewall.sh,
# with its own chain and bridge). Drops anything it starts towards private, loopback,
# link-local, CGNAT (Tailscale) and multicast ranges, both to other machines (FORWARD, via
# DOCKER-USER) and to this host itself (INPUT). Replies to the tablet's requests (established
# connections) still flow. Idempotent; run before each container start.
set -eu
BR=br-rm1mac
iptables -N RM1MAC 2>/dev/null || iptables -F RM1MAC
iptables -A RM1MAC -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN
for net in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 127.0.0.0/8 0.0.0.0/8 224.0.0.0/4 240.0.0.0/4; do
    iptables -A RM1MAC -d "$net" -j DROP
done
iptables -N DOCKER-USER 2>/dev/null || true
iptables -C DOCKER-USER -i "$BR" -j RM1MAC 2>/dev/null || iptables -I DOCKER-USER -i "$BR" -j RM1MAC
# To this host (kiwix, SSH, anything listening here): only replies.
iptables -C INPUT -i "$BR" -m conntrack ! --ctstate ESTABLISHED,RELATED -j DROP 2>/dev/null \
    || iptables -I INPUT -i "$BR" -m conntrack ! --ctstate ESTABLISHED,RELATED -j DROP

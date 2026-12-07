#!/bin/sh
# WEB-9: the rm1-web container may reach the public internet only. Drops anything it starts
# towards private, loopback, link-local, CGNAT (Tailscale) and multicast ranges, both to other
# machines (FORWARD, via DOCKER-USER) and to this host itself (INPUT). Replies to the tablet's
# requests (established connections) still flow. Idempotent; run before each container start.
set -eu
BR=br-rm1web
iptables -N RM1WEB 2>/dev/null || iptables -F RM1WEB
iptables -A RM1WEB -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN
for net in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 127.0.0.0/8 0.0.0.0/8 224.0.0.0/4 240.0.0.0/4; do
    iptables -A RM1WEB -d "$net" -j DROP
done
iptables -N DOCKER-USER 2>/dev/null || true
iptables -C DOCKER-USER -i "$BR" -j RM1WEB 2>/dev/null || iptables -I DOCKER-USER -i "$BR" -j RM1WEB
# To this host (kiwix, SSH, anything listening here): only replies.
iptables -C INPUT -i "$BR" -m conntrack ! --ctstate ESTABLISHED,RELATED -j DROP 2>/dev/null \
    || iptables -I INPUT -i "$BR" -m conntrack ! --ctstate ESTABLISHED,RELATED -j DROP

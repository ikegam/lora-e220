#!/bin/sh
# hold.sh N PORT SECONDS: wpan0 in a network of its own, without NetworkManager, with server.rb. For tests.
exec unshare -Urn sh -c 'ip link set lo up; ip tuntap add wpan0 mode tun; ip addr add 10.222.0.'$1'/24 dev wpan0; ip addr add fd0a:dc00:e154::ff:fe00:'$1'/64 dev wpan0 nodad; ip link set wpan0 up mtu 1280
ruby server.rb & timeout '$3' ~/.local/bin/pipeattach '$2' wpan0 --modem ieee802154 --ipv6; kill %1; ip -s link show wpan0'

#!/bin/sh
# bt0.sh N PORT: the interface bt0 with the address 10.221.0.N, started at login. PORT is bluetooth:listen on one
# computer and bluetooth:ADDRESS on the other. They are paired. Needs ~/.local/bin/pipeattach and pipeattach@.service.
set -e; D=~/.config/systemd/user/pipeattach@bt0.service.d; mkdir -p ~/.config/pipeattach "$D"
printf 'PORT=%s\nOPTIONS=--modem bluetooth --ipv6\n' "$2" > ~/.config/pipeattach/bt0.conf
printf '[Service]\nRestartSec=15\n[Install]\nWantedBy=default.target\n' > "$D/start.conf"
nmcli -t -f NAME connection | grep -qx bt0 || nmcli connection add type tun con-name bt0 ifname bt0 mode tun owner "$(id -u)" autoconnect no \
  ipv4.method manual ipv4.addresses "10.221.0.$1/24" ipv4.routes "10.221.0.0/24 mtu=1400" ipv4.never-default yes \
  ipv6.method manual ipv6.addresses "fd0a:dc00:b700::$1/64" ipv6.routes "fd0a:dc00:b700::/64 mtu=1400" ipv6.never-default yes
systemctl --user daemon-reload; systemctl --user enable --now pipeattach@bt0

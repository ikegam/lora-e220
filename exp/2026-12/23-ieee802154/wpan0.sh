#!/bin/sh
# wpan0.sh N: the interface wpan0 with the address 10.222.0.N, on the ESP32-C6 with pipeattach's firmware/ieee802154.
# Starts when it is plugged in. Needs ~/.local/bin/pipeattach and pipeattach@.service.
set -e; D=~/.config/systemd/user/pipeattach@wpan0.service.d; mkdir -p ~/.config/pipeattach "$D"
P=$(ls /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_*-if00); U=$(systemd-escape -p --suffix=device "$P")
printf 'PORT=%s\nOPTIONS=--modem ieee802154 --ipv6\n' "$P" > ~/.config/pipeattach/wpan0.conf
printf '[Install]\nWantedBy=default.target %s\n' "$U" > "$D/start.conf"
nmcli -t -f NAME connection | grep -qx wpan0 || nmcli connection add type tun con-name wpan0 ifname wpan0 mode tun owner "$(id -u)" autoconnect no \
  ipv4.method manual ipv4.addresses "10.222.0.$1/24" ipv4.routes "10.222.0.0/24 mtu=1280" ipv4.never-default yes \
  ipv6.method manual ipv6.addresses "fd0a:dc00:e154::ff:fe00:$1/64" ipv6.routes "fd0a:dc00:e154::/64 mtu=1280" ipv6.never-default yes
systemctl --user daemon-reload; systemctl --user enable --now pipeattach@wpan0

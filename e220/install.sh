#!/bin/sh
# Builds e220 and installs it with its services, also over an older version.
# Before the first time: ~/.config/lora0.conf and the connection lora0, see
# exp/2026-12/13-ip-over-lora.md. No sudo.
set -eu
cd "$(dirname "$0")"
units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
. "$HOME/.config/lora0.conf"
: "${PORT:?}" "${ADDRESS:?}"

cargo build --release

# What is enabled may change with the version.
names=$(systemctl --user is-enabled lora-names 2>/dev/null || true)
systemctl --user disable --now lora0 lora-names lora-home 2>/dev/null || true
install -Dm755 target/release/e220 "$HOME/.local/bin/e220.new"
mv "$HOME/.local/bin/e220.new" "$HOME/.local/bin/e220"
install -Dm644 -t "$units" lora0.service lora-home.service lora-names.service lora-beacon.service

# lora0 comes and goes with this dongle.
device=$(systemd-escape -p --suffix=device "$PORT")
mkdir -p "$units/lora0.service.d"
printf '[Unit]\nBindsTo=%s\nAfter=%s\n\n[Install]\nWantedBy=%s\n' "$device" "$device" "$device" \
  > "$units/lora0.service.d/port.conf"
# The IPv6 address follows from the number (src/sixlowpan.rs).
nmcli connection modify lora0 connection.autoconnect no \
  ipv6.method manual ipv6.addresses "$(printf 'fd0a:dc00:e220::ff:fe00:%x/64,fe80::ff:fe00:%x/64' "$ADDRESS" "$ADDRESS")" \
  ipv6.routes "fd0a:dc00:e220::/64 mtu=1280" ipv6.route-metric 50 ipv6.never-default yes ||
  echo "nmcli was refused: run this at the computer itself, not over ssh" >&2

systemctl --user daemon-reload
systemctl --user enable lora0 lora-home
[ "$names" != enabled ] || systemctl --user enable lora-names
if [ -e "$PORT" ]; then
  systemctl --user start lora0 lora-home
  sleep 2
  systemctl --user --no-pager --lines=3 status lora0 || true
else
  echo "$PORT is not there. lora0 starts when the dongle is plugged in."
fi

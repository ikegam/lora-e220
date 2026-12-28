#!/bin/sh
# Puts pipeattach in the place of `e220 net` on this computer, for the same
# lora0. usage: replace.sh PIPEATTACH_BINARY PIPEATTACH_REPO [beacon]
# Back: systemctl --user disable --now pipeattach@lora0 && systemctl --user enable --now lora0
set -e
command -v socat >/dev/null || { echo "socat is missing"; exit 1; }
U=~/.config/systemd/user; HERE=$(cd "$(dirname "$0")" && pwd)
. ~/.config/lora0.conf
install -Dm755 "$1" ~/.local/bin/pipeattach
install -Dm644 "$2/systemd/pipeattach@.service" "$U/pipeattach@.service"
mkdir -p ~/.config/pipeattach "$U/pipeattach@lora0.service.d"
printf 'PORT=%s\nOPTIONS=--modem e220\n' "$PORT" > ~/.config/pipeattach/lora0.conf
# Starts and stops with the dongle, as lora0.service did, and starts with the
# login too: by the dongle alone it stayed off after a reboot.
cp "$U/lora0.service.d/port.conf" "$U/pipeattach@lora0.service.d/port.conf"
printf '[Install]\nWantedBy=default.target\n' > "$U/pipeattach@lora0.service.d/start.conf"
install -m644 "$HERE"/ip-beacon.service "$U/"
systemctl --user daemon-reload
for u in lora-beacon2 lora-beacon lora-home lora-names; do systemctl --user stop $u 2>/dev/null || true; done
systemctl --user disable --now lora-beacon-slower.timer 2>/dev/null || true
rm -f "$U/lora0.service.wants/lora-beacon.service"
systemctl --user disable --now lora0
systemctl --user enable --now pipeattach@lora0
if [ "$3" = beacon ]; then systemctl --user enable --now ip-beacon; fi
sleep 2; systemctl --user is-active pipeattach@lora0
journalctl _SYSTEMD_USER_UNIT=pipeattach@lora0.service -n 3 -o cat --no-pager

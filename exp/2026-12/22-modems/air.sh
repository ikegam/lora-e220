#!/bin/bash
# air.sh N SECONDS SINK SOURCE "COMMAND" [modem73 options]: station N through a real speaker and microphone
N=$1 T=$2 SI=$3 SO=$4 C=$5; shift 5; H=$(dirname "$(readlink -f "$0")"); D=$(mktemp -d); cd $D; cp $H/*.rb .
if [ -n "$ALSA" ]; then echo "</usr/share/alsa/alsa.conf>
pcm.!default { type asym playback.pcm { type plug slave.pcm \"pipewire:NODE=$SI\" } capture.pcm { type plug slave.pcm \"pipewire:NODE=$SO\" } }" > alsa.conf; export ALSA_CONFIG_PATH=$D/alsa.conf
AU="--audio-backend alsa"; else AU="--audio-backend pulse --input-device $SO --output-device $SI"; fi
HOME=$D timeout $T $H/src/modem73 --headless -v $AU --bind 127.0.0.1 -p 18001 --control-port 0 -c N0CALL "$@" > m.log 2>&1 &
for i in $(seq 20); do grep -q "listening on" m.log && break; sleep .3; done; timeout $T socat pty,raw,echo=0,link=$D/tty TCP:127.0.0.1:18001 & sleep .5
MTU=${MTU:-512} timeout $T sh $H/host.sh pa $N $D/tty "$C"; echo "-- modem $N"; grep -avE '^\s*$' m.log | head -${HEAD:-16}; echo ...; tail -${TAIL:-14} m.log; cp m.log $H/last$N.log

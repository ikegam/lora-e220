#!/bin/bash
# station.sh N SECONDS PEER|- "COMMAND": pipeattach on a serial line over Bluetooth (RFCOMM channel 22).
# "-" waits for the other side; PEER is its Bluetooth address. PA=pipeattach. No root; both PCs are paired.
N=$1 T=$2 H=$(dirname "$(readlink -f "$0")") D=$(mktemp -d); cd $D; cp $H/*.rb .
if [ "$3" = - ]; then L=SOCKET-LISTEN:31:3:x0000000000001600
else L=SOCKET-CONNECT:31:3:x$(echo $3 | tr ':' '\n' | tac | tr -d '\n' | tr A-F a-f)1600; fi
timeout $T socat -d pty,raw,echo=0,link=$D/tty $L 2> s.log & sleep 1
MTU=${MTU:-1400} timeout $T sh $H/host.sh pa $N $D/tty "$4"; cat s.log | sed -E 's/0x[0-9a-f]+/**/g' | tail -3; tail -2 at$N.log

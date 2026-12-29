#!/bin/bash
# DW=direwolf TNC=tncattach PA=pipeattach pair.sh ID BAUD RUNS [name=value..]
# LEFT and RIGHT: pa (default) or tnc, the program of station 1 (server) and 2 (client). Nothing is heard: the lines are
# PipeWire null sinks, removed at the end. Prints: id baud run connect total resent result.
ID=$1 BAUD=$2 RUNS=$3; shift 3; export "$@" X=1; SIZE=${SIZE:-600}; LIMIT=${LIMIT:-60}
S=$(dirname "$(readlink -f "$0")"); D=$(mktemp -d); mkdir -p $D; cd $D; M=(); K=()
end() { kill ${K[@]} 2>/dev/null; sleep .3; for ((i=${#M[@]}-1;i>=0;i--)); do pactl unload-module ${M[i]}; done; rm -r "$D"; }; trap end EXIT
A=/usr/share/alsa/alsa.conf; echo "<$A>" > alsa.conf
for n in 1 2; do L=${ID}l$n
 M+=($(pactl load-module module-null-sink sink_name=$L rate=48000 channels=1 channel_map=mono))
 M+=($(pactl load-module module-remap-source source_name=${L}in master=$L.monitor channels=1 channel_map=mono))
 echo "pcm.o$n { type plug slave.pcm \"pipewire:NODE=$L\" }
pcm.i$n { type plug slave.pcm \"pipewire:NODE=${L}in\" }" >> alsa.conf; done
export ALSA_CONFIG_PATH=$D/alsa.conf
for n in 1 2; do printf 'ADEVICE i%s o%s\nARATE 48000\nACHANNELS 1\nCHANNEL 0\nMYCALL N0CALL-%s\nMODEM %s\nTXDELAY 10\nTXTAIL 5\nAGWPORT 0\nKISSPORT 0\n' $((3-n)) $n $n $BAUD > c$n
 "$DW" -c c$n -t 0 -p > m$n.log 2>&1 & K+=($!); sleep 1.2; done
P1=$(grep -oE '/dev/pts/[0-9]+' m1.log | head -1); P2=$(grep -oE '/dev/pts/[0-9]+' m2.log | head -1)
cp $S/srv.rb $S/cli.rb .; T=$((RUNS*(LIMIT+4)+5))
sh $S/host.sh ${LEFT:-pa} 1 $P1 "timeout $T ruby srv.rb" & K+=($!); sleep .8
sh $S/host.sh ${RIGHT:-pa} 2 $P2 "timeout $T ruby cli.rb $ID $BAUD $RUNS $SIZE $LIMIT"

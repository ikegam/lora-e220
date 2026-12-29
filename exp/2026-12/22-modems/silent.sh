#!/bin/bash
# M73=modem73 PA=pipeattach silent.sh ID RUNS SIZE LIMIT MTU [modem73 options]: two MODEM73, whose sound goes
# over sockets, so nothing is heard. Each is with pipeattach in a network namespace. No root. LIMIT in s for each run.
ID=$1 RUNS=$2 SIZE=$3 LIMIT=$4 MTU=$5; shift 5; S=$(dirname "$(readlink -f "$0")"); D=$(mktemp -d); cd $D; cp $S/*.rb .
trap 'kill $L $P 2>/dev/null; [ -n "$KEEP" ] && cp *.log $KEEP; rm -r $D' EXIT; T=$((RUNS*(LIMIT+3)+${PING:-0}*12+20))
ruby line.rb a1 a2 2>/dev/null & L=$!
export T0=$(date +%s)
host() { N=$1 C=$2 M="$3" MTU=$MTU HOME=$D timeout $T unshare -Urnpf --kill-child bash -c '
 ip link set lo up; for i in $(seq 50); do [ -S a$N ] && break; sleep .2; done
 socat -b 1920 TCP-LISTEN:9000,reuseaddr UNIX-CONNECT:a$N 2>so$N.log & sleep .3
 $M73 --headless -v -d tcp:127.0.0.1:9000 --bind 127.0.0.1 -p 8001 --control-port 0 -c N0CALL $M 2>&1 | gawk "{ print systime() - $T0, \$0; fflush() }" > m$N.log &
 for i in $(seq 50); do grep -q "listening on" m$N.log && break; sleep .2; done
 ip tuntap add radio0 mode tun user 0; ip addr add 10.9.0.$N/32 dev radio0; ip link set radio0 up
 ip route add 10.9.0.0/24 dev radio0 src 10.9.0.$N mtu $MTU $ROUTE
 $PA tcp:127.0.0.1:8001 radio0 --modem ${MODEM:-modem73} > at$N.log 2>&1 & sleep 1; eval "$C"'; }
host 1 "ruby srv.rb" "$*" & P=$!
host 2 "sleep 2; [ -n '$PING' ] && ping -q -c ${PING:-1} -i 10 -W 20 10.9.0.1 | tail -2; ruby cli.rb $ID - $RUNS $SIZE $LIMIT" "$*"; tail -qn 2 at?.log

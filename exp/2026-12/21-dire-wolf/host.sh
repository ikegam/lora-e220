# host.sh pa|tnc N PORT "COMMAND": a network namespace with pipeattach or the original tncattach on PORT
export N=$2 P=$3 C=$4 W=$1; H=$(dirname "$0")
[ "$W" = tnc ] && gcc -shared -fPIC -o txq$N.so "$H/txq.c"
unshare -Urnpf --kill-child sh -c '
 ip link set lo up
 if [ $W = tnc ]; then
  LD_PRELOAD=$PWD/txq$N.so "$TNC" $P 115200 --mtu ${MTU:-256} --noipv6 --ipv4 10.9.0.$N/24 -v > at$N.log 2>&1 & sleep 1
 else
  ip tuntap add radio0 mode tun user 0; ip addr add 10.9.0.$N/32 dev radio0; ip link set radio0 up
  ip route add 10.9.0.0/24 dev radio0 src 10.9.0.$N mtu ${MTU:-256} $ROUTE
  "$PA" $P radio0 > at$N.log 2>&1 & sleep 0.5
 fi; eval "$C"'

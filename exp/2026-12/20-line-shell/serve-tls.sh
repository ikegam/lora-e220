#!/bin/sh
# commands.sh behind TLS 1.3 with a shared key and no certificates.
# usage: serve-tls.sh ADDRESS PORT KEYFILE   (key: openssl rand -hex 16)
# One client at a time, for at most 5 minutes. Without -groups, openssl begins with
# a post-quantum key: a first message of 1483 bytes, not 299.
# The key is on openssl's command line: other users of this computer can see it.
D=$(dirname "$(readlink -f "$0")")
while :; do
  socat EXEC:"$D/commands.sh" EXEC:"timeout 300 openssl s_server -accept $1\\:$2 -naccept 1 -nocert -quiet -tls1_3 -psk $(cat "$3") -num_tickets 0 -groups X25519 -ciphersuites TLS_CHACHA20_POLY1305_SHA256" || sleep 1
done

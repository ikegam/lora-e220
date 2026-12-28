#!/bin/bash
# One command a line, from this list only: there is no password on the radio.
# socat TCP-LISTEN:PORT,bind=10.220.0.2,reuseaddr,fork EXEC:commands.sh
while read -r -t 600 line; do
  case ${line%$'\r'} in
    date) date +%T ;;
    up) uptime -p ;;
    load) cut -d' ' -f1-3 /proc/loadavg ;;
    disk) df -h --output=avail,pcent / | tail -n 1 ;;
    bat) cat /sys/class/power_supply/BAT0/capacity ;;
    exit) exit ;;
    *) echo 'date up load disk bat exit' ;;
  esac | cut -c1-120
  [ "$line" = exit ] && exit
done

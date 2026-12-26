# Strict Mode (firmware 2.0) on or off. Config mode (DIP OFF/OFF).
# usage: ruby setup/strict.rb PORT on|off [0x0A value in hex]
# on : 0x09 = 6C (strict; received packets carry size, destination and checksum), 0x0A = FF (wait up to 5 s for a free channel)
#      0x0A = 00 may skip carrier sense: see exp/08-strict-mode.md. Do not use it.
# off: 0x09 = 14, 0x0A = 0D (values found on two new dongles)
require_relative '../lib/e220'
port, mode, timeout = ARGV
r9, ra = { 'on' => [0x6C, 0xFF], 'off' => [0x14, 0x0D] }[mode] || abort('usage: ruby setup/strict.rb PORT on|off')
ra = Integer(timeout, 16) if timeout
abort %(0x0A = 00 is not safe, see exp/08) if ra.zero?
E220.open(port, E220::CONFIG_BAUD) do |e|
  sleep 0.2
  # Each register separately: a 2-byte write from 0x09 is refused. Replies gain a size byte and a checksum once strict.
  { 0x09 => r9, 0x0A => ra }.each do |reg, value|
    reply = e.ask(E220.bytes(0xC0, reg, 1, value), 6, 0.5)
    ok = reply.include?(E220.bytes(0xC1, reg, 1, value))
    puts format('%02x = %02x: %s (%s)', reg, value, ok ? 'OK' : 'FAILED', E220.hex(reply))
    sleep 0.3
  end
end

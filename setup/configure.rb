# Write experiment settings to one E220 in config mode (DIP OFF/OFF) and verify.
# usage: setup/configure.rb PORT ADDRESS [REG0hex] [CHANNEL]
# REG0 default F0 = UART 115200, SF9/BW125. Encryption key registers are not touched.
require_relative '../lib/e220'

port = ARGV.fetch(0)
addr = Integer(ARGV.fetch(1), 10)
reg0 = Integer(ARGV[2] || 'F0', 16)
ch = Integer(ARGV[3] || '0', 10)
# 0x21: 200-byte packets, ambient RSSI on, 13 dBm / 0xC3: RSSI byte on, fixed addressing, WOR 2000 ms
want = E220.bytes(addr >> 8, addr & 255, reg0, 0x21, ch, 0xC3)
read = E220.unhex('c10006')

E220.open(port, E220::CONFIG_BAUD) do |s|
  sleep 0.2
  before = s.ask(read, 9, 1)
  abort "not in config mode: '#{E220.hex(before)}'" unless before.bytesize == 9 && before.start_with?(read)
  puts "before #{E220.hex(before[3..])}"
  s.ask(E220.unhex('c00006') + want, 9, 1)
  sleep 0.3
  after = s.ask(read, 9, 1)[3..] || ''.b
  puts "after  #{E220.hex(after)} #{after == want ? 'OK' : 'MISMATCH'}"
  exit(after == want)
end

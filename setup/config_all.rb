# Same settings for every connected dongle, addresses kept. Config mode (DIP OFF/OFF). Verifies each one.
# usage: ruby setup/config_all.rb [REG0 hex, default F0 = UART 115200, SF9/BW125]
# Strict Mode on, carrier-sense timeout 0x60. Encryption key registers are not touched.
require_relative '../lib/e220'
reg0 = Integer(ARGV[0] || 'F0', 16)
# Reply to a register command. In Strict Mode it is wrapped in a size byte and a checksum.
ask = lambda do |e, cmd, start, size|
  r = e.ask(cmd, start.bytesize + size + 2, 0.4)
  i = r.index(start)
  i && r.bytesize >= i + start.bytesize + size ? r.byteslice(i + start.bytesize, size) : nil
end
ok = E220.ports.map do |port|
  E220.open(port, E220::CONFIG_BAUD) do |e|
    sleep 0.2
    read = ->(reg, n) { ask.call(e, E220.bytes(0xC1, reg, n), E220.bytes(0xC1, reg, n), n) }
    now = read.call(0, 6) or next puts("#{port}: not in config mode") || false
    want = now.byteslice(0, 2) + E220.bytes(reg0, 0x21, 0, 0xC3)
    { 0 => want, 9 => E220.bytes(0x6C), 10 => E220.bytes(0x60) }.each do |reg, data|
      ask.call(e, E220.bytes(0xC0, reg, data.bytesize) + data, E220.bytes(0xC1, reg, data.bytesize), data.bytesize)
      sleep 0.3
    end
    good = [read.call(0, 6), read.call(9, 1), read.call(10, 1)] == [want, "\x6C".b, "\x60".b]
    puts "#{port}: address #{now.getbyte(0) * 256 + now.getbyte(1)} #{E220.hex(now)} -> #{E220.hex(want)} #{good ? 'OK' : 'FAILED'}"
    good
  end
end
exit ok.all? && !ok.empty?

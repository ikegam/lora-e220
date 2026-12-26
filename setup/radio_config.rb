# Change only SF, power or WOR period of the given dongles, then read back. Config mode (both DIP switches OFF).
# usage: ruby setup/radio_config.rb [--sf 7|9] [--power 0-13] [--wor 500|1000|1500|2000|2500|3000] [--standard] PORT...
# --standard = --sf 9 --power 13 --wor 2000. Without options it only shows the settings.
# Refuses a dongle without the standard Strict Mode settings (09 = 6C, 0A = 60): run setup/config_all.rb first.
require 'optparse'
require_relative '../lib/e220'
want = {}
OptionParser.new do |o|
  o.on('--standard') { want.update(sf: 9, power: 13, wor: 2000) }
  o.on('--sf N', Integer) { |v| want[:sf] = v }
  o.on('--power DBM', Integer) { |v| want[:power] = v }
  o.on('--wor MS', Integer) { |v| want[:wor] = v }
end.parse!
RATE = { 7 => 0x08, 9 => 0x10 }.freeze                              # register 02, bits 4-0, 125 kHz
POWER = { 13 => 1, 0 => 3 }.merge((1..12).to_h { |d| [d, d + 3] }).freeze # register 03, bits 3-0
WOR = [500, 1000, 1500, 2000, 2500, 3000].freeze                   # register 05, bits 2-0
abort "SFは#{RATE.keys.join('か')}" if want[:sf] && !RATE[want[:sf]]
abort '出力は0から13' if want[:power] && !POWER[want[:power]]
abort "WORは#{WOR.join('、')}" if want[:wor] && !WOR.include?(want[:wor])
abort 'usage: ruby setup/radio_config.rb [options] PORT...' if ARGV.empty?

def show(regs)
  sf = RATE.key(regs.getbyte(2) & 0x1F) || '?'
  power = POWER.key(regs.getbyte(3) & 0x0F) || '?'
  "#{E220.hex(regs)} (SF#{sf}、#{power}dBm、CH#{regs.getbyte(4)}、WOR #{WOR[regs.getbyte(5) & 7] || '?'}ms)"
end

ok = ARGV.map do |port|
  E220.open(port, E220::CONFIG_BAUD) do |e|
    sleep 0.2
    # In Strict Mode a reply is wrapped in a size byte and a checksum, so look for its start.
    ask = lambda do |command, register, size|
      start = E220.bytes(0xC1, register, size)
      reply = e.ask(command, size + 5, 0.4)
      i = reply.index(start)
      found = reply.byteslice(i + 3, size) if i
      found if found&.bytesize == size
    end
    read = ->(register, size) { ask.call(E220.bytes(0xC1, register, size), register, size) }
    now = read.call(0, 6) or next puts("#{port}: 設定モードではない (スイッチを2つともOFFに)") || false
    unless [read.call(9, 1), read.call(10, 1)] == ["\x6C".b, "\x60".b] && now.getbyte(4) < 15
      next puts("#{port}: 標準設定ではない。先に setup/config_all.rb") || false
    end
    new = now.dup
    new.setbyte(2, now.getbyte(2) & 0xE0 | RATE[want[:sf]]) if want[:sf]
    new.setbyte(3, now.getbyte(3) & 0xF0 | POWER[want[:power]]) if want[:power]
    new.setbyte(5, now.getbyte(5) & 0xF8 | WOR.index(want[:wor])) if want[:wor]
    if new != now
      ask.call(E220.bytes(0xC0, 2, 4) + new.byteslice(2, 4), 2, 4)
      sleep 0.3
    end
    good = read.call(0, 6) == new
    puts "#{port}: #{now.getbyte(0) * 256 + now.getbyte(1)}台目 #{show(new)} #{good ? 'OK' : '失敗'}"
    good
  end
end
exit ok.all?

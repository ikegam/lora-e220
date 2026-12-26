# Counts how often a dongle postpones sending because the channel is busy (status register A2, Strict Mode only).
# usage: ruby carrier_sense.rb SENDER_PORT BUSY_PORT BUSY_ADDR   (normal mode; BUSY also receives)
require_relative 'lib/e220'
sp, bp, baddr = ARGV
s, b = [sp, bp].map { |p| E220.open(p, E220::NORMAL_BAUD) }
sleep 0.3
count = lambda do
  s.clear
  s.write(E220.unhex('ffffc1a201'))
  r = s.read(8, 0.4) # size, FF FF C1 A2 01, value, checksum
  r.bytesize == 8 ? r.getbyte(6) : nil
end
[['channel free', nil], ['busy, sender starts 50 ms later', 0.05], ['busy, 300 ms later', 0.3], ['busy, 500 ms later', 0.5]].each do |name, wait|
  rows = Array.new(5) do
    c0 = count.call
    if wait
      b.send_to(0x99, 0, E220.random(190))
      sleep wait
    end
    b.clear
    d = E220.random(20)
    t = E220.now
    s.send_to(baddr.to_i, 0, d)
    buf = b.read(3 + 20 + 2, 1.5)
    ms = (E220.now - t) * 1000
    sleep 0.1
    c1 = count.call
    [c0 && c1 && (c1 - c0) % 256, buf.include?(d) ? ms.round : 'lost']
  end
  puts "#{name}: postponed #{rows.map(&:first).inspect} times, arrived after #{rows.map(&:last).inspect} ms"
end

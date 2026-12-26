# 1) one packet to address FFFF: who hears it? 2) back-to-back packets: real throughput. 3) ambient RSSI over time.
# usage: ruby measure/broadcast_burst.rb TX_PORT RX_PORT RX_ADDR [OTHER_RX_PORT...]
require_relative '../lib/e220'
txp, rxp, addr, *others = ARGV
addr = addr.to_i
tx = E220.open(txp, E220::NORMAL_BAUD)
rxs = [rxp, *others].to_h { |p| [p, E220.open(p, E220::NORMAL_BAUD)] }
rx = rxs[rxp]
sleep 0.3
heard = Hash.new(0)
5.times do
  data = E220.random(20)
  rxs.each_value(&:clear)
  tx.send_to(0xFFFF, 0, data)
  t = E220.now
  buf = Hash.new { |h, k| h[k] = ''.b }
  rxs.each { |p, e| buf[p] << e.read_now } while E220.now - t < 0.5
  buf.each { |p, b| heard[p] += 1 if b.include?(data) }
end
puts "broadcast: #{rxs.keys.map { |p| "#{File.basename(p)} #{heard[p]}/5" }.join(', ')}"
[20, 197].each do |n|
  count = n == 20 ? 30 : 15
  gap = n == 20 ? 0.12 : 0.45 # write a little faster than it can send
  msgs = Array.new(count) { E220.random(n) }
  rx.clear
  t0 = E220.now
  buf = ''.b
  last = t0
  msgs.each_with_index do |m, i|
    while E220.now < t0 + i * gap
      d = rx.read_now
      (buf << d; last = E220.now) unless d.empty?
      sleep 0.001
    end
    tx.send_to(addr, 0, m)
  end
  while E220.now - last < 1.5
    d = rx.read_now
    (buf << d; last = E220.now) unless d.empty?
    sleep 0.001
  end
  ok = msgs.count { |m| buf.include?(m) }
  puts format('burst %d bytes: %d/%d in %.1f s = %.0f bps of payload', n, ok, count, last - t0, ok * n * 8 / (last - t0))
end
v = Array.new(100) do
  rx.clear
  rx.write(E220.unhex('c0c1c2c30001'))
  r = rx.read(4, 0.15)
  sleep 0.05
  E220.dbm(r.getbyte(3)) if r.bytesize == 4 && r.start_with?("\xC1\x00\x01".b)
end.compact.sort
puts "ambient RSSI, #{v.size} samples: min #{v.first}, median #{E220.median(v)}, max #{v.last}, above -90 dBm: #{v.count { |x| x > -90 }}"

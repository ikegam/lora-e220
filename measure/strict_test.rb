# What Strict Mode adds: raw received frame, status registers, and polling RSSI during reception.
# usage: ruby measure/strict_test.rb TX_PORT RX_PORT RX_ADDR   (normal mode, both dongles in Strict Mode)
require_relative '../lib/e220'
txp, rxp, addr = ARGV
tx, rx = [txp, rxp].map { |p| E220.open(p, E220::NORMAL_BAUD) }
addr = addr.to_i
sleep 0.3
status = lambda do |e|
  e.clear
  e.write(E220.unhex('ffffc1a005'))
  E220.hex(e.read(11, 0.3))
end
puts "status tx: #{status.call(tx)}", "status rx: #{status.call(rx)}"
['HELLO'.b, 'A'.b, E220.random(30)].each do |d|
  rx.clear
  tx.send_to(addr, 0, d)
  puts "sent #{E220.hex(d)}\n got #{E220.hex(rx.read(d.bytesize + 10, 0.6))}"
end
{ 'no polling' => nil, 'polling every 20 ms' => 0.02 }.each do |name, gap|
  ok = 0
  replies = 0
  10.times do
    d = E220.random(50)
    rx.clear
    tx.send_to(addr, 0, d)
    t = E220.now
    nxt = t
    buf = ''.b
    while E220.now - t < 0.45
      if gap && E220.now >= nxt
        rx.write(E220.unhex('ffffc1a301'))
        nxt = E220.now + gap
      end
      buf << rx.read_now
      sleep 0.001
    end
    ok += 1 if buf.include?(d)
    replies += buf.scan("\xFF\xFF\xC1\xA3\x01".b).size
  end
  puts "#{name}: #{ok}/10 packets, #{replies} status replies"
end
puts "status tx: #{status.call(tx)}", "status rx: #{status.call(rx)}"

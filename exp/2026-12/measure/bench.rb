# Throughput between this dongle and the Tab5 app (which answers "LBE"/"LBS", see spec/protocol.md). Payload bits only.
# usage: ruby measure/bench.rb PORT PEER_ADDR [ROUNDS] [SIZE...]   (normal mode, Strict Mode, SF9; stop e220 home first)
require_relative '../lib/strict_frame'
port, peer, rounds, *sizes = ARGV
rounds = Integer(rounds || '6')
sizes = [197] if sizes.empty?
e = E220.open(port, E220::NORMAL_BAUD)
dec = StrictDecoder.new
def recv_loop(e, dec, timeout)
  limit = E220.now + timeout
  while E220.now < limit
    b = e.read_now
    b.empty? ? sleep(0.001) : dec.feed(b).each { |item, rssi| yield(item, rssi) && (return true) }
  end
  false
end
sizes.map(&:to_i).each do |size|
  # Both directions in turn: each packet comes back
  ok = 0
  rssi = []
  t0 = E220.now
  rounds.times do |i|
    d = "LBE#{i.chr}".b + E220.random(size - 4)
    e.send_to(peer.to_i, 0, d)
    ok += 1 if recv_loop(e, dec, 5) { |item, r| item == d && rssi << r }
  end
  s = E220.now - t0
  puts format('%d B both ways: %d/%d came back, %.0f ms per round trip, %.0f bps each way at once, %.0f bps in total, %s dBm',
              size, ok, rounds, s / rounds * 1000, ok * size * 8 / s, 2 * ok * size * 8 / s, rssi.compact.empty? ? '-' : E220.median(rssi.compact).round)
  # Tab5 -> here only
  times = []
  seen = {}
  e.send_to(peer.to_i, 0, "LBS".b + E220.bytes(rounds, size))
  recv_loop(e, dec, rounds * 2 + 4) do |item, _|
    next unless item.is_a?(String) && item.start_with?('LBD'.b) && item.bytesize == size
    seen[item.getbyte(3)] = true
    times << E220.now
    item.getbyte(3) == rounds - 1
  end
  rate = times.size > 1 ? (times.size - 1) * size * 8 / (times.last - times.first) : 0
  puts format('%d B Tab5 -> home: %d/%d arrived, %.0f bps', size, seen.size, rounds, rate)
  sleep 1
end

# Latency for every payload size: LoRa sends whole symbols, so time should rise in steps, not smoothly.
# usage: ruby airtime.rb TX_PORT RX_PORT RX_ADDR SF BW_KHZ [MAX_SIZE] [REPEAT]
# Fits latency - UART time to the airtime formula of the datasheet, with unknown header bytes and fixed delay.
require_relative 'lib/e220'
tx_port, rx_port, addr, sf, bw, max, rep = ARGV
addr, sf, bw = addr.to_i, sf.to_i, bw.to_f
max, rep = (max || 50).to_i, (rep || 3).to_i
tx, rx = [tx_port, rx_port].map { |p| E220.open(p, E220::NORMAL_BAUD) }
sleep 0.3
UART = 10_000.0 / E220::NORMAL_BAUD # ms per byte
lost = 0
best = (1..max).to_h do |n|
  t = Array.new(rep) do
    data = E220.random(n)
    rx.clear
    t0 = E220.now
    tx.send_to(addr, 0, data)
    r = rx.read(n + 1, 0.7)
    dt = (E220.now - t0) * 1000
    sleep 0.06
    unless r[0...-1] == data
      lost += 1
      sleep 0.6 # let a delayed packet drain, or every later one arrives late too
    end
    r[0...-1] == data ? dt : nil
  end.compact
  [n, t.min && t.min - UART * (2 * n + 4)] # minus UART in (data+3) and out (data+1)
end.compact
symbol = 2**sf / bw
# de = 1 is LoRa's "low data rate optimisation": 2 bits per symbol are given up for robustness
fits = [0, 1].product((0..9).to_a).map do |de, extra|
  head = sf < 7 ? 20 : 28
  part = ->(n) { ([8 * (n + extra) + 16 - 4 * sf + head, 0].max / (4.0 * (sf - 2 * de))).ceil * 5 * symbol }
  rest = best.map { |n, v| v - part.call(n) }
  c = E220.median(rest)
  [E220.median(rest.map { |v| (v - c).abs }), de, extra, c]
end
puts "lost #{lost}"
puts best.map { |n, t| format('%d:%.1f', n, t) }.join(' ')
[0, 1].each do |de|
  err, _, extra, fixed = fits.select { |f| f[1] == de }.min
  puts format('low data rate optimisation %s: typical error %.2f ms (%d hidden bytes, fixed part %.1f ms)', de == 1 ? 'on ' : 'off', err, extra, fixed)
end

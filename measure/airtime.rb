# Latency for every payload size: LoRa sends whole symbols, so time should rise in steps, not smoothly.
# usage: ruby measure/airtime.rb TX_PORT RX_PORT RX_ADDR SF BW_KHZ [MAX_SIZE] [REPEAT] [--strict] [--quiet ADDR]
# --strict: both dongles are in Strict Mode. --quiet: ask the Tab5 app at that address to pause its pings meanwhile.
# Fits latency - UART time to the airtime formula of the datasheet, with unknown header bytes and fixed delay.
require_relative '../lib/e220'
strict = ARGV.delete('--strict')
quiet = (i = ARGV.index('--quiet')) && ARGV.slice!(i, 2)[1].to_i
tx_port, rx_port, addr, sf, bw, max, rep = ARGV
addr, sf, bw = addr.to_i, sf.to_i, bw.to_f
max, rep = (max || 50).to_i, (rep || 3).to_i
tx, rx = [tx_port, rx_port].map { |p| E220.open(p, E220::NORMAL_BAUD) }
sleep 0.3
UART = 10_000.0 / E220::NORMAL_BAUD # ms per byte
lost = 0
wrap = strict ? 5 : 1 # received bytes besides the data
skip = strict ? 3 : 0
asked = -9
best = (1..max).to_h do |n|
  t = Array.new(rep) do
    if quiet && E220.now - asked > 2
      tx.send_to(quiet, 0, "LBS\0\x04".b) # throughput test with no packets: pings stop for 4 s
      asked = E220.now
      sleep 0.6
    end
    data = E220.random(n)
    rx.clear
    t0 = E220.now
    tx.send_to(addr, 0, data)
    r = rx.read(n + wrap, 0.9).byteslice(skip, n)
    dt = (E220.now - t0) * 1000
    sleep 0.06
    unless r == data
      lost += 1
      sleep 0.6 # let a delayed packet drain, or every later one arrives late too
    end
    r == data ? dt : nil
  end.compact
  [n, t.min && t.min - UART * (2 * n + 3 + wrap)] # minus UART in (data+3) and out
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

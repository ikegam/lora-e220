# When may the next packet be written? At the wrong moment the modem sends only the part it has got so far.
# usage: ruby measure/back_to_back.rb TX_PORT RX_PORT [TRIALS] [OFFSET_MS,...]   (normal mode, Strict Mode, SF9/125). About 60 s.
# Offset 0 = UART time + 38 ms + time on air + 50 ms after the first write (exp/07).
require_relative '../lib/strict_link'

tx_port, rx_port, trials, offsets = ARGV
abort 'usage: ruby measure/back_to_back.rb TX_PORT RX_PORT [TRIALS] [OFFSET_MS,...]' unless rx_port
offsets = (offsets || '-600,-60,-30,-15,0,15,30,60').split(',').map(&:to_i)
SIZES = [197, 60]
BASE = 200 * 10 / 115_200.0 + 0.038 + 1.381 + 0.050 # 197 bytes at SF9/125
tx, rx = [tx_port, rx_port].map { |p| StrictLink.new(p) }
result = offsets.to_h { |o| [o, []] }

(trials || 3).to_i.times do
  offsets.shuffle.each do |offset|
    rx.clear
    first, second = SIZES.map { |n| "B2#{Random.bytes(n - 2)}".b }
    start = E220.now
    tx.broadcast(first)
    got = []
    listen = lambda do |stop|
      while (left = stop - E220.now).positive?
        got.concat(rx.poll.map { |item, _| item })
        sleep [left, 0.001].min
      end
    end
    listen.(start + BASE + offset / 1000.0)
    tx.broadcast(second)
    listen.(start + BASE + 0.85)
    data = got.grep(String)
    result[offset] <<
      if data.include?(first) && data.include?(second) then 'ok'
      elsif !data.include?(first) then 'first lost'
      elsif (part = data.find { |d| d != first && second.start_with?(d.byteslice(0, 10)) }) then "cut to #{part.bytesize}"
      else 'second lost'
      end
  end
end
result.each { |offset, r| puts format('%+5d ms  %s', offset, r.join(', ')) }

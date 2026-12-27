# Three dongles send to one. How many packets survive with different sending rules?
# usage: ruby measure/many_to_one.rb RX_PORT RX_ADDR ROUNDS TX_PORT TX_PORT TX_PORT   (normal mode, same SF)
require_relative '../lib/e220'
rx_port, rx_addr, rounds, *tx_ports = ARGV
rx_addr, rounds = rx_addr.to_i, rounds.to_i
rx = E220.open(rx_port, E220::NORMAL_BAUD)
txs = tx_ports.map { |p| E220.open(p, E220::NORMAL_BAUD) }
sleep 0.3
SIZE = 20
rules = {
  'same instant' => ->(_i) { 0.0 },
  'random 0-1 s' => ->(_i) { rand },
  '0.3 s slots' => ->(i) { i * 0.3 }
}
rules.each do |name, delay|
  got = Array.new(txs.size, 0)
  last = []
  rounds.times do
    rx.clear
    msgs = txs.map { E220.random(SIZE) }
    todo = txs.each_index.map { |i| [delay.call(i), i] }.sort
    t0 = E220.now
    buf = ''.b
    seen = {}
    while (t = E220.now - t0) < 1.9
      while todo.any? && todo[0][0] <= t
        i = todo.shift[1]
        txs[i].send_to(rx_addr, 0, msgs[i])
      end
      buf << rx.read_now
      msgs.each_with_index { |m, i| seen[i] ||= t if buf.include?(m) }
      sleep 0.001
    end
    seen.each_key { |i| got[i] += 1 }
    last << seen.values.max if seen.size == txs.size
  end
  total = rounds * txs.size
  puts "#{name}: #{got.sum}/#{total} per sender #{got.inspect}, all three #{last.size}/#{rounds}" +
       (last.empty? ? '' : ", done at median #{(E220.median(last) * 1000).round} ms")
  $stdout.flush
end

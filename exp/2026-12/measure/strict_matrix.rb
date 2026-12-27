# Every connected dongle broadcasts in turn; the others report what they heard. Normal mode, Strict Mode on.
# usage: ruby measure/strict_matrix.rb [ROUNDS]
require_relative '../lib/strict_frame'
dongles = E220.ports.to_h { |p| [p, E220.open(p, E220::NORMAL_BAUD)] }
rounds = Integer(ARGV[0] || '3')
sleep 0.3
dongles.each do |from, tx|
  heard = Hash.new { |h, k| h[k] = [] }
  ms = []
  rounds.times do
    data = E220.random(16)
    decoders = dongles.except(from).transform_values { StrictDecoder.new }
    decoders.each_key { |p| dongles[p].clear }
    t = E220.now
    tx.send_to(0xFFFF, 0, data)
    while E220.now - t < 0.8
      decoders.each do |p, d|
        d.feed(dongles[p].read_now).each do |item, rssi|
          next unless item == data
          heard[p] << (rssi || 0)
          ms << ((E220.now - t) * 1000).round
        end
      end
      sleep 0.001
    end
  end
  list = (dongles.keys - [from]).map { |p| "#{File.basename(p)} #{heard[p].size}/#{rounds} #{heard[p].empty? ? '' : "#{E220.median(heard[p]).round}dBm"}" }
  puts "#{File.basename(from)} -> #{list.join(', ')}; #{ms.empty? ? '-' : E220.median(ms).round} ms"
end

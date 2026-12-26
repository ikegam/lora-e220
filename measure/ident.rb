# Which port is which dongle, found over the air. Normal mode (DIP ON/ON), same SF and channel.
# usage: ruby measure/ident.rb [ADDRESS...]   default: 1 2 3 4
require_relative '../lib/e220'
addresses = ARGV.empty? ? [1, 2, 3, 4] : ARGV.map(&:to_i)
ports = E220.ports.to_h { |p| [p, E220.open(p, E220::NORMAL_BAUD)] }
sleep 0.3
mark = 'IDENT'.b
addresses.each do |a|
  heard = {}
  ports.each do |from, tx|
    ports.each_value(&:clear)
    tx.send_to(a, 0, mark)
    buf = Hash.new { |h, k| h[k] = ''.b }
    limit = E220.now + 0.6
    while E220.now < limit
      ports.each { |p, e| buf[p] << e.read_now }
      sleep 0.005
    end
    buf.each { |p, b| (heard[p] ||= {})[from] = E220.dbm(b.getbyte(5)) if b.start_with?(mark) && b.bytesize >= 6 }
  end
  puts "address #{a}: " + (heard.empty? ? 'not found' : heard.map { |p, r| "#{p} (#{r.map { |f, d| "#{File.basename(f)} #{d}dBm" }.join(', ')})" }.join(' / '))
end

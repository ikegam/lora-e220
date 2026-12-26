# Pass a message along a chain of dongles; the PC forwards at each hop.
# usage: ruby measure/relay.rb ROUNDS PORT:ADDR PORT:ADDR ...   (normal mode, same SF)
require_relative '../lib/e220'
rounds = ARGV.shift.to_i
nodes = ARGV.map { |a| p, n = a.split(':'); [E220.open(p, E220::NORMAL_BAUD), n.to_i] }
sleep 0.3
def hop(from, to, address, data)
  to.clear
  t = E220.now
  from.send_to(address, 0, data)
  r = to.read(data.bytesize + 1, 1.0)
  r[0...-1] == data ? E220.now - t : nil
end
{ 'direct' => [nodes.first, nodes.last], "#{nodes.size - 1} hops" => nodes }.each do |name, path|
  times = Array.new(rounds) do
    data = E220.random(20)
    hops = path.each_cons(2).map { |(a, _), (b, n)| hop(a, b, n, data) }
    sleep 0.1
    hops.all? ? hops.sum * 1000 : nil
  end
  ok = times.compact
  puts "#{name}: #{ok.size}/#{rounds}" + (ok.empty? ? '' : ", median #{E220.median(ok).round} ms")
end

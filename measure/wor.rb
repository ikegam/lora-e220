# WOR (wake on radio): delivery and latency to a sleeping receiver. About 70 s. See exp/10-wor.md.
# usage: ruby measure/wor.rb PERIOD_MS [--seconds S] [PORT...]   (default: 28 s for each kind of sender, all ports)
# Needs three dongles with the same settings: WOR receiver (switch 1 ON, 2 OFF), WOR sender (1 OFF, 2 ON), normal (ON, ON).
# Roles are found over the air, so the order of the ports does not matter.
require 'optparse'
require_relative '../lib/strict_link'
$stdout.sync = true
seconds = 28.0
OptionParser.new { |o| o.on('--seconds S', Float) { |v| seconds = v } }.parse!
period = Integer(ARGV.shift || abort('usage: ruby measure/wor.rb PERIOD_MS [PORT...]')) / 1000.0
abort 'PERIOD_MSは500から3000' unless period.between?(0.5, 3)
ports = ARGV.empty? ? E220.ports : ARGV
abort "ドングルは3台必要 (見つかったのは #{ports.join(' ')})" unless ports.size == 3
links = ports.map { |p| StrictLink.new(p) }
sleep 0.3

def ms(values) = values.empty? ? '-' : "#{(E220.median(values) * 1000).round}ms (#{(values.min * 1000).round}〜#{(values.max * 1000).round})"

# The WOR receiver does not take commands (datasheet 5.3), so it is the one that stays silent.
awake, silent = links.partition { |l| l.status(0xA0) || l.status(0xA0) }
unless silent.size == 1
  abort "返事をしないドングル (WOR受信) は1台のはず: #{silent.map(&:name).join(' ')}。DIPを確認"
end
receiver = silent[0]
probe = awake.to_h do |from|
  from.take_flags
  data = E220.random(16)
  from.broadcast(data)
  seen = StrictLink.arrivals(awake - [from], data, E220.now, period + 2.5)
  abort "#{from.name} からもう1台へ届かない" if seen.empty?
  sleep 0.3
  [from, seen.values[0][0]]
end
normal, waker = awake.sort_by { |l| probe[l] }
extra = probe[waker] - probe[normal]
abort "WOR送信のドングルが見つからない (時間の差が #{(extra * 1000).round}ms だけ)" if extra < 0.25
puts "WOR受信 #{receiver.name}、WOR送信 #{waker.name}、通常 #{normal.name}"
puts "WOR送信は、通常より #{(extra * 1000).round}ms 長い (周期の設定 #{(period * 1000).round}ms)"
puts '注意: 周期と合わない。レジスタ05を確認' unless (extra / period).between?(0.7, 1.5)

total = 0
{ 'WOR送信' => [waker, normal, period + 2.5], '通常送信' => [normal, waker, 1.0] }.each do |title, (from, witness, limit)|
  sent = skipped = 0
  got = []
  heard = []
  finish = E220.now + seconds
  while E220.now < finish
    sleep 0.3 + rand * period # do not lock to the receiver's wake-up cycle
    [receiver, witness].each(&:clear)
    data = E220.random(16)
    since = E220.now
    from.broadcast(data)
    seen = StrictLink.arrivals([receiver, witness], data, since, limit)
    next skipped += 1 if from.take_flags != 0 # channel was busy: nothing went out
    sent += 1
    got << seen[receiver] if seen[receiver]
    heard << seen[witness] if seen[witness]
  end
  total += got.size
  puts "#{title}: WOR受信へ #{got.size}/#{sent}、#{ms(got.map(&:first))}、RSSI #{got.filter_map(&:last).then { |r| r.empty? ? '-' : E220.median(r).round }}"
  puts "  起きているドングルへ #{heard.size}/#{sent}、#{ms(heard.map(&:first))}。混んでいて送らなかった #{skipped}"
end
puts '注意: WOR受信に1つも届いていない。電源とDIPを確認' if total.zero?

answers = Array.new(3) do
  awake.each(&:clear)
  data = E220.random(16)
  receiver.broadcast(data)
  !StrictLink.arrivals(awake, data, E220.now, 1.0).empty?
end
puts "WOR受信のドングルから送る: #{answers.count(true)}/3 届いた"

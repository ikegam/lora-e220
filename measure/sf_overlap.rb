# Do packets of different spreading factors survive a real overlap at equal strength? About 60 s. See exp/11-sf-overlap.md.
# usage: ruby measure/sf_overlap.rb levels|same|diff VICTIM_PORT RX_PORT JAM_PORT [--trials N] [--delays MS,MS...]
# levels: show both strengths at the receiver until Ctrl-C. same: jammer at SF9 too. diff: jammer at SF7.
# Victim and receiver stay at SF9. Normal mode, Strict Mode, 0x0A = 60 on both senders.
# Both packets are on air for longer than the 0.1 s wait of the carrier sense. So when neither sender reports a timeout,
# they started at almost the same moment and overlapped.
require 'optparse'
require_relative '../lib/strict_link'
$stdout.sync = true
trials = 20
delays = [-6, -4, -2, 0, 2, 4, 6]
OptionParser.new do |o|
  o.on('--trials N', Integer) { |v| trials = v }
  o.on('--delays LIST', Array) { |v| delays = v.map { |x| Integer(x) } }
end.parse!
MODE, *ports = ARGV
unless %w[levels same diff].include?(MODE) && ports.uniq.size == 3
  abort 'usage: ruby measure/sf_overlap.rb levels|same|diff VICTIM_PORT RX_PORT JAM_PORT [--trials N] [--delays MS,...]'
end
VICTIM, RX, JAM = ports.map { |p| StrictLink.new(p) }
VICTIM_SIZE = 20
JAM_SIZE = { 'same' => 45, 'diff' => 197, 'levels' => 45 }.fetch(MODE) # both about 0.48 s on air

# Time on air in ms, 125 kHz: datasheet 8.2, low data rate optimization on, 3 hidden bytes (exp/07)
def airtime(sf, size)
  preamble = { 7 => 60, 9 => 35 }.fetch(sf)
  payload = (8 * (size + 3) + 44 - 4 * sf).ceildiv(4 * (sf - 2)) * 5
  (preamble + 12.25 + payload) * 2**sf / 125.0
end

# Strength at the receiver, from its noise register while the sender is on air (works for any SF). nil: not measurable.
def level(link, size)
  values = Array.new(3) do
    link.broadcast(E220.random(size))
    t0 = E220.now
    sleep 0.12
    found = []
    while E220.now - t0 < 0.32
      value = RX.status(0xA3, timeout: 0.1)
      found << value[0] if value
      sleep 0.02
    end
    sleep 0.6
    link.take_flags.zero? ? found : []
  end.flatten
  return if values.size < 3 || values.count(0) > values.size / 2 # 0: too strong to measure
  E220.dbm(E220.median(values.reject(&:zero?))).round
end

def levels
  v, j = level(VICTIM, VICTIM_SIZE), level(JAM, JAM_SIZE)
  note = if !v || !j then '測れない (近すぎるか、返事がない)'
         elsif [v, j].max > -20 then '強すぎる。受信側を離す'
         elsif [v, j].min < -70 then '弱すぎる。空き確認の境目 (-80dBm) に近い'
         elsif (v - j).abs > 3 then "#{v > j ? '送信側' : 'じゃま役'}を受信側から離す"
         else 'よい'
         end
  puts "強さ: 送信側 #{v || '-'}dBm、じゃま役 #{j || '-'}dBm、差 #{v && j ? j - v : '-'}dB。#{note}"
  [v, j]
end

# One try. delay: when the victim's last byte reaches its dongle, after the jammer's last byte (ms). nil: victim alone.
def go(delay)
  [VICTIM, JAM].each(&:take_flags)
  RX.clear
  victim, jam = E220.random(VICTIM_SIZE), E220.random(JAM_SIZE)
  uart = ->(size) { (size + 3) * 10 / 115.2 }
  plan = [[0, VICTIM, victim]]
  plan = [[delay - uart.(VICTIM_SIZE), VICTIM, victim], [-uart.(JAM_SIZE), JAM, jam]].sort_by(&:first) if delay
  t0 = E220.now
  plan.each do |at, link, data|
    nil while (E220.now - t0) * 1000 < at - plan[0][0] # busy wait: sleep is not exact enough
    link.broadcast(data)
  end
  got = []
  got += RX.poll.map(&:first) while E220.now - t0 < 0.9 && (sleep(0.001) || true)
  v, j = [VICTIM, JAM].map(&:take_flags)
  result = if ((v | j) & ~StrictLink::TIMEOUT) != 0 then :invalid
           elsif v.zero? && j.zero? then got.include?(victim) ? :ok : :lost
           elsif j.zero? then :victim_waited
           elsif v.zero? then :jam_waited
           else :invalid
           end
  [result, got.include?(jam)]
end

sleep 0.3
if MODE == 'levels'
  puts '2つの強さの差が3dB以内になるように置く。Ctrl-Cで終わり'
  begin
    loop { levels }
  rescue Interrupt
    exit
  end
end

jam_sf = MODE == 'same' ? 9 : 7
puts format('送信側 SF9 %dバイト (電波は計算で%.0fms)、じゃま役 SF%d %dバイト (同%.0fms)',
            VICTIM_SIZE, airtime(9, VICTIM_SIZE), jam_sf, JAM_SIZE, airtime(jam_sf, JAM_SIZE))
levels
# The receiver hears the jammer's packet only if the SF is the same: checks that the settings are as intended.
heard = Array.new(3) do
  RX.clear
  data = E220.random(JAM_SIZE)
  JAM.broadcast(data)
  !StrictLink.arrivals([RX], data, E220.now, 0.9).empty?
end.count(true)
abort "じゃま役のSFが違う (受信側に#{heard}/3届いた)" if MODE == 'same' ? heard < 2 : heard > 0

alone = Array.new(3) { go(nil)[0] }
abort "じゃまなしでも届かない (#{alone.join(' ')})" if alone.count(:ok) < 2
NAMES = { ok: '届いた', lost: '失われた', victim_waited: '送信側が待った', jam_waited: 'じゃま役が待った', invalid: '無効' }.freeze
overlapped = ->(list) { list.count { |r, _| %i[ok lost].include?(r) } }
scan = delays.to_h do |d|
  tries = Array.new(2) { go(d) }
  puts format('ずれ %+dms: %s', d, tries.map { |r, _| NAMES[r] }.join('、'))
  [d, tries]
end
most = scan.values.map(&overlapped).max
abort '電波が重なるずれが見つからない。--delays を変える' if most.zero?
best = scan.keys.select { |d| overlapped.(scan[d]) == most }.then { |d| d[d.size / 2] }
puts "ずれ #{best}ms で#{trials}回"
main = Array.new(trials) do |i|
  alone << go(nil)[0] if i % 5 == 4 # keep checking that the link works without the jammer
  go(best)
end
all = scan.values.flatten(1) + main
count = all.map(&:first).tally
puts "重なった #{overlapped.(all)}/#{all.size}、そのうち届いた #{count[:ok].to_i}、失われた #{count[:lost].to_i}"
puts "待った: 送信側 #{count[:victim_waited].to_i}、じゃま役 #{count[:jam_waited].to_i}。無効 #{count[:invalid].to_i}"
puts "重なったとき、じゃま役のデータが届いた #{all.count { |r, jam| jam && %i[ok lost].include?(r) }}" if MODE == 'same'
puts "じゃまなしの確認 #{alone.count(:ok)}/#{alone.size}"
levels

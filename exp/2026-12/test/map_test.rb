require 'json'
require 'open3'
require_relative 'helper'
require_relative 'fake_walk'
require_relative '../lib/range_log'

HOME = FakeWalk::HOME

def tmp(text)
  Dir.mktmpdir { |d| yield File.join(d, 'f').tap { |p| File.write(p, text) } }
end

test('GPX: 属性の順、引用符、時刻帯、時刻なしの点') do
  xml = <<~X
    <gpx><trk><trkseg><trkpt lat="9" lon="9"/>
    <trkpt lon='2.5' lat='-1.5'><time>2026-01-01T09:00:10.500+09:00</time></trkpt>
    <trkpt lat="1" lon="2"><time>2026-01-01T00:00:00Z</time></trkpt>
    <trkpt lat="3" lon="3"><ele>5</ele></trkpt></trkseg></trk></gpx>
  X
  tmp(xml) do |f|
    same [[FakeWalk::START, 1.0, 2.0], [FakeWalk::START + 10_500, -1.5, 2.5]], RangeLog.read_gpx(f).map(&:to_a)
  end
end

test('位置の補間と、30秒を超える空き') do
  fixes = [[0, 1.0, 2.0], [30_000, 1.3, 2.6], [60_001, 5.0, 5.0]].map { |v| RangeLog::Fix.new(*v) }
  lat, lon = RangeLog.locate(fixes, 10_000)
  near 1.1, lat, 1e-9
  near 2.2, lon, 1e-9
  same [1.0, 2.0], RangeLog.locate(fixes, 0)
  same [5.0, 5.0], RangeLog.locate(fixes, 60_001)
  ok RangeLog.locate(fixes, 40_000, max_gap_ms: 90_000), '--max-gapが効いていない'
  [-1, 40_000, 60_002].each { |ms| same nil, RangeLog.locate(fixes, ms) }
end

test('CSV: 書きかけの行と2度目のヘッダーを捨てる') do
  head = 'unix_ms,seq,x'
  tmp("#{head}\n1,2,a\n#{head}\n3,4,\n5,6") { |f| same %w[1 3], RangeLog.read_csv(f, %w[seq]).map { |r| r['unix_ms'] } }
  tmp(head) { |f| ok((RangeLog.read_csv(f, %w[result]) rescue $!.message).include?('result')) }
end

test('結合: 片道だけ、時計合わせ前、時刻の補正') do
  fixes = [0, 20_000].map { |ms| RangeLog::Fix.new(ms, 0.0, ms / 1e6) }
  row = ->(ms, seq, result, synced = '1') do
    { 'unix_ms' => ms.to_s, 'seq' => seq.to_s, 'result' => result, 'time_synced' => synced,
      'rssi_tab5_dbm' => (result == 'ok' ? '-80' : ''), 'rssi_home_dbm' => '' }
  end
  heard = ->(ms, seq) { { 'unix_ms' => ms.to_s, 'event' => 'ping', 'seq' => seq.to_s, 'rssi_home_dbm' => '-99' } }
  hand = [row[1000, 1, 'ok'], row[6000, 2, 'lost'], row[11_000, 3, 'lost'], row[12_000, 4, 'ok', '0'], row[90_000, 5, 'ok']]
  points, skipped = RangeLog.join(fixes, hand, [heard[6400, 2], heard[50_000, 3]])
  same [[1, :ok, -80, nil], [2, :oneway, nil, -99], [3, :lost, nil, nil]],
       points.map { |p| [p.seq, p.status, p.rssi_tab5, p.rssi_home] }
  same({ unsynced: 1, no_position: 1 }, skipped)
  shifted, = RangeLog.join(fixes, hand, offset_s: -75.0)
  same [5], shifted.map(&:seq)
  near 0.015, shifted[0].lon, 1e-9
end

test('距離と集計') do
  near 111_195, RangeLog.distance(0, 0, 0, 1), 1
  points = [[10, :ok], [90, :lost], [130, :ok], [420, :lost]].map { |dist, status| RangeLog::Point.new(dist:, status:) }
  s = RangeLog.summary(points)
  same [4, 2, 130, 50], s.values_at(:total, :ok, :furthest, :step)
  same [[0, 1, 1], [50, 1, 0], [100, 1, 1], [400, 1, 0]], s[:bands].map { |b| b.values_at(:from, :total, :ok) }
end

# --- 共有用 ---

test('基準点: 半径以内でずれ、同じ秘密なら同じ、半径ごとに向きが違う') do
  shifts = (1..300).map { |i| RangeLog.distance(*HOME, *RangeLog.decoy(HOME, 500, "s#{i}")) }
  ok shifts.max <= 500.01
  near 250, shifts.count { |d| d > 500 * Math.sqrt(1 / 6.0) }, 25 # 円の中に一様
  same RangeLog.decoy(HOME, 500, 's'), RangeLog.decoy(HOME, 500.0, 's')
  # 向きが同じだと、半径の違う2枚から家を計算できる
  bearing = ->(r) { c = RangeLog.decoy(HOME, r, 's'); Math.atan2(c[1] - HOME[1], c[0] - HOME[0]) }
  ok (bearing[500] - bearing[1000]).abs > 0.01
end

# 点と「ある中心からの距離」の組から、中心を最小二乗で求める (攻撃者の計算)
def trilaterate(points)
  k = Math.cos(points[0]['lat'] * Math::PI / 180)
  y0, x0 = points[0].values_at('lat', 'lon')
  xy = points.map { |p| [(p['lon'] - x0) * k / FakeWalk::M, (p['lat'] - y0) / FakeWalk::M, p['dist']] }
  x = y = 0.0
  5000.times do
    gx = gy = 0.0
    xy.each { |px, py, d| r = Math.hypot(x - px, y - py) + 1e-9; e = (r - d) / r; gx += e * (x - px); gy += e * (y - py) }
    x -= gx / xy.size
    y -= gy / xy.size
  end
  [y0 + y * FakeWalk::M, x0 + x * FakeWalk::M / k]
end

def map(dir, *args)
  out, status = Open3.capture2e('ruby', File.join(ROOT, 'map.rb'), *%w[g.gpx h.csv o.csv].map { |f| File.join(dir, f) },
                                '--log-dir', File.join(dir, 'logs'), '-o', File.join(dir, 'out.html'), *args)
  html = File.join(dir, 'out.html')
  [out, status.success?, File.exist?(html) ? File.read(html) : nil]
end
def data(html) = JSON.parse(html[/^const D = (.*);$/, 1])

Dir.mktmpdir do |dir|
  # 家をぐるりと囲む点も入れる。穴の形と距離から中心を求める攻撃を試せる
  ring = (2...360).step(5).map do |deg|
    a = deg * Math::PI / 180
    [HOME[0] + 1700 * Math.cos(a) * FakeWalk::M, HOME[1] + 1700 * Math.sin(a) * FakeWalk::M]
  end
  gpx = FakeWalk.gpx
  hand, home = FakeWalk.csv
  ring.each_with_index do |(lat, lon), i|
    ms = FakeWalk::START + 5_000_000 + i * 10_000
    gpx.sub!('</trkseg>', %(<trkpt lat="#{lat}" lon="#{lon}"><time>#{Time.at(ms / 1000).utc.iso8601}</time></trkpt>\n</trkseg>))
    hand << "#{ms},1,#{9000 + i},ok,-100,-101,800,1\n"
  end
  { 'g.gpx' => gpx, 'h.csv' => hand, 'o.csv' => home }.each { |n, t| File.write(File.join(dir, n), t) }
  home_arg = "--home=#{HOME.join(',')}"

  test('自分用の地図') do
    _, success, html = map(dir, home_arg)
    ok success
    d = data(html)
    same HOME, d['home']
    same %w[lost ok oneway], d['points'].map { |p| p['status'] }.uniq.sort
    ok d['points'].any? { |p| p['dist'] < 50 }
    ok html.include?('国土地理院')
    ok !html.include?('__DATA__')
  end

  test('共有用: 家、軌跡、時刻、連番、名前が入らず、半径内の点もない') do
    message, success, html = map(dir, home_arg, '--public')
    ok success, message
    d = data(html)
    same %w[points public radius summary], d.keys.sort
    same %w[dist home lat lon status tab5], d['points'].flat_map(&:keys).uniq.sort
    d['points'].each { |p| ok RangeLog.distance(*HOME, p['lat'], p['lon']) > 500 }
    HOME.each { |v| ok !html.include?(v.to_s), "家の座標 #{v} が入っている" }
    pairs = html.scan(/-?\d+\.\d{3,}/).map(&:to_f)
    ok pairs.each_cons(2).none? { |a, b| [[a, b], [b, a]].any? { |c| c[0].abs < 90 && RangeLog.distance(*HOME, *c) < 500 } }
    ['SECRETNAME', dir, '2026-', FakeWalk::START.to_s[0, 6]].each { |s| ok !html.include?(s), "#{s} が入っている" }
    ok !html.include?(File.read(File.join(dir, 'logs/public-secret')))
  end

  test('共有用: 距離から求まるのは基準点で、家ではない。作り直しても基準点は同じ') do
    decoy = RangeLog.decoy(HOME, 500.0, File.read(File.join(dir, 'logs/public-secret')))
    shift = RangeLog.distance(*HOME, *decoy)
    2.times do
      _, _, html = map(dir, home_arg, '--public')
      found = trilaterate(data(html)['points'])
      near 0, RangeLog.distance(*decoy, *found), 5 # 攻撃自体は正しく動いている
      near shift, RangeLog.distance(*HOME, *found), 5
    end
    ok shift < 500
  end

  test('共有用: 半径を変えられる') do
    _, _, html = map(dir, home_arg, '--public', '--radius', '700')
    d = data(html)
    ok d['points'].any?
    d['points'].each { |p| ok RangeLog.distance(*HOME, p['lat'], p['lon']) > 700 }
  end

  test('共有用: 家の位置がなければ作らない。全部消えるときも作らない') do
    File.delete(File.join(dir, 'out.html'))
    [['--public'], [home_arg, '--public', '--radius', '50000'], [home_arg, '--public', '--radius', '0']].each do |args|
      _, success, html = map(dir, *args)
      ok !success && html.nil?
    end
  end
end

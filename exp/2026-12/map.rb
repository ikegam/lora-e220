# 距離試験の記録とGPXから、地図とグラフのHTMLを1つ作る。
# 使い方: ruby map.rb GPX HANDHELD_CSV [HOME_CSV] [オプション]
require 'fileutils'
require 'json'
require 'optparse'
require 'securerandom'
require_relative 'lib/range_log'

opt = { radius: 500.0, log_dir: File.join(__dir__, '../../logs') }
parser = OptionParser.new do |o|
  o.banner = '使い方: ruby map.rb GPX HANDHELD_CSV [HOME_CSV] [オプション]'
  o.on('--home LAT,LON', '家の位置。省略すると logs/home.txt、なければGPXの最初の点') { |v| opt[:home] = v }
  o.on('--max-gap SEC', Float, 'GPXの点がこの秒数より空いたら位置を推定しない (標準 30)') { |v| opt[:max_gap] = v }
  o.on('--offset SEC', Float, '持ち歩き側の時刻に足す秒数') { |v| opt[:offset] = v }
  o.on('--public', '共有用。家の周辺と時刻を除く (家の位置の指定が必要)') { opt[:public] = true }
  o.on('--radius M', Float, '共有用で家から必ず除く半径 (標準 500)') { |v| opt[:radius] = v }
  o.on('-o', '--output FILE', '出力先 (標準 maps/range.html か maps/range-public.html)') { |v| opt[:out] = v }
  o.on('--log-dir DIR', 'home.txt と public-secret の場所 (標準 logs)') { |v| opt[:log_dir] = v }
end

def parse_home(text)
  lat, lon, *rest = text.split(',').map { |v| Float(v.strip, exception: false) }
  abort '家の位置は「緯度,経度」で指定してください' unless lat&.between?(-90, 90) && lon&.between?(-180, 180) && rest.empty?
  [lat, lon]
end

# 共有用のずらし方を決める乱数。消すと次から別のずらし方になるので、残しておく
def public_secret(dir)
  path = File.join(dir, 'public-secret')
  FileUtils.mkdir_p(dir)
  File.write(path, SecureRandom.hex(32), perm: 0o600) unless File.size?(path)
  File.read(path)
end

begin
  parser.parse!
  abort parser.help unless ARGV.size.between?(2, 3)
  gpx, handheld_csv, home_csv = ARGV
  fixes = RangeLog.read_gpx(gpx)
  abort 'GPXに、時刻の付いた点がありません' if fixes.empty?
  handheld = RangeLog.read_csv(handheld_csv, %w[unix_ms time_synced seq result rssi_tab5_dbm rssi_home_dbm])
  home_rows = home_csv ? RangeLog.read_csv(home_csv, %w[unix_ms event seq rssi_home_dbm]) : []
rescue OptionParser::ParseError, ArgumentError, SystemCallError => e
  abort "エラー: #{e.message}"
end

home_file = File.join(opt[:log_dir], 'home.txt')
home_text = opt[:home] || (File.read(home_file) if File.exist?(home_file))
abort '--public には家の位置が必要です (--home か logs/home.txt)' if opt[:public] && !home_text
abort '--radius は100以上にしてください' if opt[:radius] < 100
warn '家の位置の指定がないので、GPXの最初の点を家とします' unless home_text
home = home_text ? parse_home(home_text) : [fixes[0].lat, fixes[0].lon]

points, skipped = RangeLog.join(fixes, handheld, home_rows, offset_s: opt[:offset],
                                max_gap_ms: ((opt[:max_gap] || RangeLog::MAX_GAP_MS / 1000) * 1000).round)
warn "使わなかった行: 時計合わせ前 #{skipped[:unsynced]}、位置不明 #{skipped[:no_position]}"

if opt[:public]
  if [fixes.first, fixes.last].none? { |f| RangeLog.distance(*home, f.lat, f.lon) <= opt[:radius] }
    warn '注意: GPXの始点も終点も家から離れています。家の位置が正しいか確認してください'
  end
  total = points.size
  points = RangeLog.publish(points, home, opt[:radius], public_secret(opt[:log_dir]))
  warn "共有用: #{total}点のうち#{total - points.size}点を除きました"
else
  points = RangeLog.with_distance(points, home)
end
abort '地図に出せる点がありません' if points.empty?

# 共有用には、家の位置、軌跡、時刻、連番、除いた数を入れない
data = {
  public: opt[:public] || false,
  radius: (opt[:radius].round if opt[:public]),
  home: (home unless opt[:public]),
  track: (fixes.map { |f| [f.lat.round(6), f.lon.round(6)] } unless opt[:public]),
  summary: RangeLog.summary(points),
  points: points.map do |p|
    row = { lat: p.lat.round(6), lon: p.lon.round(6), status: p.status, tab5: p.rssi_tab5, home: p.rssi_home, dist: p.dist.round }
    opt[:public] ? row : row.merge(seq: p.seq, ms: p.ms)
  end
}.compact

out = opt[:out] || File.join(__dir__, '../../maps', opt[:public] ? 'range-public.html' : 'range.html')
FileUtils.mkdir_p(File.dirname(out))
json = JSON.generate(data).gsub('<', '\u003c')
File.write(out, File.read(File.join(__dir__, 'lib', 'map_template.html')).sub('"__DATA__"') { json })
s = data[:summary]
furthest = s[:furthest] ? "#{s[:furthest].round}m" : 'なし'
puts "#{out}: #{s[:total]}点、往復成功 #{s[:ok]}、最も遠い成功 #{furthest}"

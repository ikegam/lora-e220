# 距離試験の記録の読み込み、GPXとの結合、共有用の加工。
require 'openssl'
require 'time'

module RangeLog
  MAX_GAP_MS = 30_000        # GPXの点の間がこれより空いたら、位置を推定しない
  MATCH_MS = 10_000          # 持ち歩き側と家の記録を、同じpingとみなす時刻の差
  EARTH_M = 6_371_000.0
  BAND_STEPS = [50, 100, 250, 500, 1000, 2500, 5000, 10_000].freeze

  Fix = Struct.new(:ms, :lat, :lon)
  # status: ok = 往復成功 / oneway = 行きだけ届いた / lost = 不達
  Point = Struct.new(:ms, :seq, :lat, :lon, :status, :rssi_tab5, :rssi_home, :dist, keyword_init: true)

  module_function

  # GPXの <trkpt> を時刻順に。時刻のない点は使わない
  def read_gpx(path)
    xml = File.read(path, encoding: 'UTF-8').scrub.gsub(/<!--.*?-->/m, '')
    fixes = xml.scan(%r{<(?:\w+:)?trkpt\b([^>]*[^>/])>(.*?)</(?:\w+:)?trkpt>}m).filter_map do |attrs, body|
      lat, lon = %w[lat lon].map { |k| Float(attrs[/\b#{k}\s*=\s*["']([^"']+)["']/, 1] || '', exception: false) }
      time = body[%r{<(?:\w+:)?time>\s*(.*?)\s*</}m, 1]
      next unless lat && lon && time
      time += 'Z' unless time.match?(/(Z|[+-]\d\d:?\d\d)\z/i)
      Fix.new((Time.iso8601(time).to_r * 1000).to_i, lat, lon)
    end
    fixes.sort_by(&:ms)
  end

  # ヘッダー付きCSV。列数が合わない行 (書きかけ) と、2度目以降のヘッダーは捨てる
  def read_csv(path, required)
    lines = File.read(path, encoding: 'UTF-8').scrub.delete_prefix("\uFEFF").lines(chomp: true)
    names = (lines.shift || '').split(',', -1).map(&:strip)
    missing = required - names
    raise ArgumentError, "#{path}: 列がありません: #{missing.join(', ')}" if missing.any?
    lines.map { |l| l.split(',', -1).map(&:strip) }
         .select { |v| v.size == names.size && v != names }
         .map { |v| names.zip(v).to_h }
         .select { |r| int(r['unix_ms']) && int(r['seq']) || r['event'] }
  end

  def int(text) = Integer(text || '', 10, exception: false)

  # 時刻 ms の位置。前後の点の間を直線で補間する。わからなければ nil
  def locate(fixes, ms, max_gap_ms: MAX_GAP_MS)
    i = fixes.bsearch_index { |f| f.ms >= ms } or return
    b = fixes[i]
    return [b.lat, b.lon] if b.ms == ms
    return if i.zero?
    a = fixes[i - 1]
    return if b.ms - a.ms > max_gap_ms
    k = (ms - a.ms).fdiv(b.ms - a.ms)
    [a.lat + (b.lat - a.lat) * k, a.lon + (b.lon - a.lon) * k]
  end

  # 戻り値: [Pointの配列, 使わなかった行数 {unsynced:, no_position:}]
  # offset_s は持ち歩き側の時刻に足す秒数。指定したら、時計合わせ前の行も使う
  def join(fixes, handheld, home_rows = [], offset_s: nil, max_gap_ms: MAX_GAP_MS)
    skipped = { unsynced: 0, no_position: 0 }
    heard = home_rows.select { |r| r['event'] == 'ping' }.group_by { |r| int(r['seq']) }
    points = handheld.filter_map do |r|
      next if r["result"] == "busy" # 混雑のため電波を出していない。不達ではない
      if r['time_synced'] != '1' && offset_s.nil?
        skipped[:unsynced] += 1
        next
      end
      ms = int(r['unix_ms']) + ((offset_s || 0) * 1000).round
      lat, lon = locate(fixes, ms, max_gap_ms:)
      unless lat
        skipped[:no_position] += 1
        next
      end
      home = heard.fetch(int(r['seq']), []).min_by { |h| (int(h['unix_ms']) - ms).abs }
      home = nil if home && (int(home['unix_ms']) - ms).abs > MATCH_MS
      status = r['result'] == 'ok' ? :ok : home ? :oneway : :lost
      Point.new(ms:, seq: int(r['seq']), lat:, lon:, status:,
                rssi_tab5: (int(r['rssi_tab5_dbm']) if status == :ok),
                rssi_home: int(r['rssi_home_dbm']) || (home && int(home['rssi_home_dbm'])))
    end
    [points, skipped]
  end

  def distance(lat1, lon1, lat2, lon2)
    p1, p2, dlat, dlon = [lat1, lat2, lat2 - lat1, lon2 - lon1].map { |d| d * Math::PI / 180 }
    h = Math.sin(dlat / 2)**2 + Math.cos(p1) * Math.cos(p2) * Math.sin(dlon / 2)**2
    2 * EARTH_M * Math.asin(Math.sqrt([h, 1].min))
  end

  def with_distance(points, center)
    points.map { |p| p.dup.tap { |q| q.dist = distance(*center, p.lat, p.lon) } }
  end

  def summary(points)
    return { total: 0, ok: 0, furthest: nil, step: BAND_STEPS[0], bands: [] } if points.empty?
    max = points.map(&:dist).max
    step = BAND_STEPS.find { |s| max / s < 10 } || BAND_STEPS.last
    bands = points.group_by { |p| (p.dist / step).floor }.sort.map do |i, ps|
      { from: i * step, to: (i + 1) * step, total: ps.size, ok: ps.count { |p| p.status == :ok } }
    end
    { total: points.size, ok: points.count { |p| p.status == :ok },
      furthest: points.select { |p| p.status == :ok }.map(&:dist).max, step:, bands: }
  end

  # 共有用の基準点。家から最大 radius ずらす。
  # 消す範囲を「家」中心にすると、穴の形や距離から家が求まる。そこで基準点を中心に 2*radius を消す。
  # 家から radius 以内は必ず消え、家は基準点から radius 以内のどこか、としかわからない。
  # ずらし方は secret と radius で決まる。毎回変えると、何枚も重ねて家を絞り込めてしまう。
  def decoy(home, radius, secret)
    a, b = OpenSSL::HMAC.digest('SHA256', secret, radius.to_f.to_s).unpack('L>2').map { |v| v.fdiv(2**32) }
    r = radius * Math.sqrt(a)
    dlat = r * Math.cos(2 * Math::PI * b) / EARTH_M * 180 / Math::PI
    dlon = r * Math.sin(2 * Math::PI * b) / EARTH_M * 180 / Math::PI / Math.cos(home[0] * Math::PI / 180)
    [home[0] + dlat, home[1] + dlon]
  end

  # 共有してよい点だけを、時刻と連番を除き、基準点からの距離を付けて返す
  def publish(points, home, radius, secret)
    center = decoy(home, radius, secret)
    kept = with_distance(points, center).select do |p|
      p.dist > 2 * radius && distance(*home, p.lat, p.lon) > radius
    end
    kept.each { |p| p.ms = p.seq = nil }.sort_by { |p| [p.lat, p.lon] }
  end
end

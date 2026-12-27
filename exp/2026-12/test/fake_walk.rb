# 作りものの散歩。場所はギニア湾の海の上で、実在の試験とは関係ない
module FakeWalk
  HOME = [1.234567, 2.345678].freeze
  START = 1_767_225_600_000 # 2026-01-01T00:00:00Z
  M = 180 / Math::PI / 6_371_000

  module_function

  # 家から東へ秒速2m、北へ少し曲がりながら進む。戻り値は [緯度, 経度]
  def at(sec, home = HOME)
    [home[0] + 200 * Math.sin(sec / 300.0) * M, home[1] + 2 * sec * M / Math.cos(home[0] * Math::PI / 180)]
  end

  # 10秒ごとのGPX。gap の秒の間は記録がない
  def gpx(seconds: 1500, gap: 600...700, home: HOME)
    points = (0..seconds).step(10).reject { |s| gap.cover?(s) }.map do |s|
      lat, lon = at(s, home)
      time = Time.at(START / 1000 + s).utc.strftime('%Y-%m-%dT%H:%M:%SZ')
      format('<trkpt lat="%.7f" lon="%.7f"><ele>1</ele><time>%s</time></trkpt>', lat, lon, time)
    end
    "<?xml version=\"1.0\"?>\n<gpx><trk><name>SECRETNAME</name><trkseg>\n#{points.join("\n")}\n</trkseg></trk></gpx>\n"
  end

  # 5秒ごとのping。遠いほど弱く、届きにくい。戻り値は [持ち歩き側, 家側] のCSV
  def csv(seconds: 1500, random: Random.new(1))
    hand = ["unix_ms,time_synced,seq,result,rssi_tab5_dbm,rssi_home_dbm,rtt_ms,home_count"]
    home = ["unix_ms,event,from,seq,rssi_home_dbm,home_count"]
    count = 0
    (2..seconds).step(5).with_index(1) do |s, seq|
      ms = START + s * 1000
      rssi = -45 - 27 * Math.log10(2 * s / 10.0 + 1)
      up, down = Array.new(2) { (rssi + random.rand(-7.0..7.0)).round }
      heard = up > -108
      home << "#{ms + 400},ping,3,#{seq},#{up},#{count += 1}" if heard
      hand << (heard && down > -108 ? "#{ms},1,#{seq},ok,#{down},#{up},812,#{count}" : "#{ms},1,#{seq},lost,,,,")
    end
    [hand, home].map { |l| l.join("\n") + "\n" }
  end
end

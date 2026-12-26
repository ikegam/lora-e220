# 距離試験の家側の「聞き役」。受けたpingとメッセージを受信機ごとに記録するだけで、送信はしない。
# 1台目の応答は home.rb が担当する。通常モード、Strict Mode。
# 使い方: ruby listen.rb PORT... (例: ruby listen.rb /dev/ttyUSB1 /dev/ttyUSB3)
# 記録: logs/listen-YYYYMMDD.csv (unix_ms,port,kind,from,to,seq,rssi_dbm)。Ctrl-Cで終了。
require 'fileutils'
require_relative 'lib/strict_frame'

LOGS = File.join(__dir__, 'logs')
HEADER = "unix_ms,port,kind,from,to,seq,rssi_dbm\n"
abort '使い方: ruby listen.rb PORT...' if ARGV.empty?
$stdout.sync = true
FileUtils.mkdir_p(LOGS)
lock = Mutex.new

ARGV.map do |port|
  Thread.new do
    E220.open(port, E220::NORMAL_BAUD) do |dongle|
      puts "#{port}: 聞いています"
      decoder = StrictDecoder.new
      loop do
        bytes = dongle.read(1, decoder.pending? ? 0.05 : 0.5)
        found = bytes.empty? ? decoder.idle : decoder.feed(bytes + dongle.read_now)
        found.each do |item, rssi|
          next unless item.respond_to?(:seq)
          now = Time.now
          lock.synchronize do
            File.open(File.join(LOGS, now.strftime('listen-%Y%m%d.csv')), 'a') do |f|
              f.write(f.size.zero? ? HEADER : '', [(now.to_r * 1000).to_i, port, item.kind, item.from, item.to, item.seq, rssi].join(','), "\n")
            end
            puts "#{now.strftime('%H:%M:%S')} #{File.basename(port)} #{item.kind} ##{item.seq} #{item.from}→#{item.to} #{rssi}dBm"
          end
        end
      end
    end
  rescue SystemCallError, IOError => e
    puts "#{port}: 使えません (#{e.class})。2秒後につなぎ直します"
    sleep 2
    retry
  end
end.each(&:join)

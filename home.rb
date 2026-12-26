# 距離試験の家側。pingを受けたら、受信強度と時刻を入れたpongを返す (通常モード、DIP ON・ON)。
# 使い方: ruby home.rb PORT HOME_ADDR [LOG_DIR]
# 記録: logs/home-YYYYMMDD.csv (列は docs/log-format.md)。Ctrl-Cで終了。
# 環境ノイズ (C0 C1 C2 C3) は問い合わせない。受信中のデータが失われるため。
require 'fileutils'
require_relative 'lib/lora_packet'

class Home
  CHANNEL = 0
  QUIET = 0.05   # これだけ途切れたら、パケットの終わりとみなす (秒)
  RETRY = 2      # つなぎ直しの間隔 (秒)
  HEADER = 'unix_ms,event,from,seq,rssi_home_dbm,home_count'

  def initialize(port, address, log_dir)
    @port, @address, @log_dir = port, address, log_dir
    @count = 0
  end

  def run
    event('start', "開始: #{@port} アドレス#{@address}")
    loop do
      connect_and_serve
    rescue SystemCallError, IOError => e
      event('disconnect', "ドングルを使えません (#{e.class})。#{RETRY}秒ごとにつなぎ直します") unless @waiting
      @waiting = true
      sleep RETRY
    end
  rescue Interrupt
    event('stop', "終了: 受けたping #{@count}個")
  end

  private

  def connect_and_serve
    E220.open(@port, E220::NORMAL_BAUD) do |dongle|
      @waiting = false
      event('connect', '接続しました。pingを待っています')
      decoder = LoraDecoder.new
      loop do
        bytes = dongle.read(1, decoder.pending? ? QUIET : 1)
        found = bytes.empty? ? decoder.idle : decoder.feed(bytes + dongle.read_now)
        found.each { |item, rssi| receive(dongle, item, rssi) }
      end
    end
  end

  def receive(dongle, item, rssi)
    return event('data', "ほかのデータ #{item.bytesize}バイト: #{E220.hex(item[0, 24])}") if item.is_a?(String)
    unless item.kind == :ping && item.to == @address
      return event('other', "自分あてのpingではない: #{item.kind} #{item.from}→#{item.to} ##{item.seq}", item, rssi)
    end

    @count = (@count + 1) & 0xFFFF
    pong = LoraPacket.new(kind: :pong, from: @address, to: item.from, seq: item.seq,
                          unix: Time.now.to_i, home_rssi: rssi, home_count: @count)
    # 返信が先、記録は後。書けなかったpingも記録は残す
    begin
      dongle.send_to(item.from, CHANNEL, pong.encode)
      sent = true
    ensure
      event('ping', "ping ##{item.seq} #{item.from}から #{rssi || '?'}dBm 累計#{@count}", item, rssi)
    end
    event('pong', "pong ##{item.seq} #{item.from}へ", item, rssi) if sent
  end

  def event(name, text, packet = nil, rssi = nil)
    now = Time.now
    path = File.join(@log_dir, now.strftime('home-%Y%m%d.csv'))
    FileUtils.mkdir_p(@log_dir)
    row = [(now.to_r * 1000).to_i, name, packet&.from, packet&.seq, rssi, (@count if packet)].join(',')
    File.open(path, 'a') { |f| f.write(f.size.zero? ? "#{HEADER}\n" : '', row, "\n") }
    puts "#{now.strftime('%H:%M:%S')} #{text}"
  end
end

if $PROGRAM_NAME == __FILE__
  $stdout.sync = true
  address = Integer(ARGV[1], 10, exception: false) if ARGV[1]
  abort '使い方: ruby home.rb PORT HOME_ADDR(0-255) [LOG_DIR]' unless address&.between?(0, 255)
  trap('TERM') { Process.kill('INT', $$) }
  Home.new(ARGV[0], address, ARGV[2] || File.join(__dir__, 'logs')).run
end

# 距離試験の家側。pingを受けたら、受信強度と時刻を入れたpongを返す (通常モード、DIP ON・ON)。
# 文字メッセージも受けて表示する。1行打ってEnterを押すと、最後に受信した相手に送る。
# 使い方: ruby home.rb PORT HOME_ADDR [LOG_DIR] [--compat]
# ドングルはStrict Mode (strict.rb PORT on 60) が前提。元の設定のドングルなら --compat を付ける。
# 記録: logs/home-YYYYMMDD.csv (列は docs/log-format.md)。Ctrl-Cで終了。
# 環境ノイズ (C0 C1 C2 C3) は問い合わせない。受信中のデータが失われるため。
require 'fileutils'
require_relative 'lib/lora_packet'
require_relative 'lib/lora_chat'
require_relative 'lib/strict_frame'

class Home
  CHANNEL = 0
  QUIET = 0.05   # これだけ途切れたら、パケットの終わりとみなす (秒)
  WAIT = 0.2     # 受信がないときに、送るものを確かめる間隔 (秒)
  CHECK = 1.0    # 送ってから、混雑でやめていないか確かめるまで (秒)。送信が終わり、次のpingはまだ来ないころ
  RETRY = 2      # つなぎ直しの間隔 (秒)
  HEADER = 'unix_ms,event,from,seq,rssi_home_dbm,home_count'

  def initialize(port, address, log_dir, strict: true)
    @port, @address, @log_dir, @strict = port, address, log_dir, strict
    @count = 0
    @chat = LoraChat.new(address)
    @typed = Queue.new
  end

  def run
    event('start', "開始: #{@port} アドレス#{@address}")
    read_typed_lines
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
      decoder = @strict ? StrictDecoder.new : LoraDecoder.new
      @check = nil
      loop do
        bytes = dongle.read(1, decoder.pending? ? QUIET : WAIT)
        found = bytes.empty? ? decoder.idle : decoder.feed(bytes + dongle.read_now)
        found.each { |item, rssi| receive(dongle, item, rssi) }
        next if decoder.pending?
        chat(dongle)
        check_busy(dongle)
      end
    end
  end

  # 混雑で送信をやめたかどうか (状態レジスタ A1) を問い合わせる。受信中に聞くとデータが失われる
  def check_busy(dongle)
    return unless @check && E220.now >= @check
    @check = nil
    dongle.write(E220.unhex('ffffc1a101'))
  end

  def status(dongle, item)
    return unless item.register == 0xA1 && item.values[0] & 0b100 != 0
    dongle.write(E220.unhex('fffff0a1')) # 印を消す
    event('busy', '混雑のため、モデムが送信をやめました')
  end

  # 入力が閉じていたり、バックグラウンドで読めなかったりしたら、受信だけ続ける
  def read_typed_lines
    trap('TTIN', 'IGNORE') # 既定では、バックグラウンドで入力を読むと全体が止まる
    Thread.new do
      $stdin.set_encoding(Encoding::UTF_8)
      while (line = $stdin.gets)
        @typed << line
      end
    rescue SystemCallError, IOError
      nil
    end
  end

  def chat(dongle)
    until @typed.empty?
      @chat.say(@typed.pop)
      puts 'まだだれからも受信していません。受信したら送ります' unless @chat.peer
    end
    lost = @chat.timeout(E220.now)
    if lost
      event('text_lost', "届きませんでした: #{lost.text}", lost)
      keep('lost', lost.to, nil, lost.text)
    end
    return unless (message = @chat.next_message(E220.now))
    # ackを待つ間は状態を問い合わせない。届かなければ再送するので、混雑の確認もいらない
    @check = nil
    dongle.send_to(message.to, CHANNEL, message.encode)
    event('text_sent', "#{message.to}へ送信 ##{message.seq}: #{message.text}", message)
  end

  def receive(dongle, item, rssi)
    return status(dongle, item) if item.is_a?(StrictStatus)
    return event('data', "ほかのデータ #{item.bytesize}バイト: #{E220.hex(item[0, 24])}") if item.is_a?(String)
    return other(item, rssi) unless item.to == @address

    case item.kind
    when :ping then ping(dongle, item, rssi)
    when :text then text(dongle, item, rssi)
    when :text_ack
      delivered = @chat.ack(item)
      if delivered
        event('text_ok', "届きました ##{item.seq}: #{delivered.text}", item, rssi)
        keep('out', item.from, rssi, delivered.text)
      end
    else other(item, rssi)
    end
  end

  def other(item, rssi)
    event('other', "自分あてのpingではない: #{item.kind} #{item.from}→#{item.to} ##{item.seq}", item, rssi)
  end

  def ping(dongle, item, rssi)
    @count = (@count + 1) & 0xFFFF
    @chat.heard(item.from, E220.now, ping: true)
    # 返信が先、記録は後。書けなかったpingも記録は残す
    begin
      answer(dongle, :pong, item, rssi, @count)
      sent = true
    ensure
      event('ping', "ping ##{item.seq} #{item.from}から #{rssi || '?'}dBm 累計#{@count}", item, rssi)
    end
    event('pong', "pong ##{item.seq} #{item.from}へ", item, rssi) if sent
  end

  # 重複していてもackは返す。前のackが届かなかったとわかるため
  def text(dongle, item, rssi)
    @chat.heard(item.from, E220.now)
    answer(dongle, :text_ack, item, rssi, 0)
  ensure
    shown = item.text.gsub(/[[:cntrl:]]/, '.') # 端末の制御に使われないようにする
    if @chat.new?(item)
      event('text', "★ #{item.from}から #{rssi || '?'}dBm: #{shown}", item, rssi)
      keep('in', item.from, rssi, shown)
    else
      event('text_again', "再送を受信 ##{item.seq}", item, rssi)
    end
  end

  def answer(dongle, kind, item, rssi, count)
    packet = LoraPacket.new(kind:, from: @address, to: item.from, seq: item.seq,
                            unix: Time.now.to_i, home_rssi: rssi, home_count: count)
    dongle.send_to(item.from, CHANNEL, packet.encode)
    @check = E220.now + CHECK if @strict
  end

  # メッセージの本文。watch.rb が表示する。1行に unix_ms、向き、相手、RSSI、本文をタブ区切りで書く
  def keep(direction, peer, rssi, text)
    now = Time.now
    row = [(now.to_r * 1000).to_i, direction, peer, rssi, text.gsub(/[[:cntrl:]]/, '.')].join("\t")
    File.write(File.join(@log_dir, now.strftime('messages-%Y%m%d.tsv')), "#{row}\n", mode: 'a')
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
  compat = ARGV.delete('--compat')
  address = Integer(ARGV[1], 10, exception: false) if ARGV[1]
  abort '使い方: ruby home.rb PORT HOME_ADDR(0-255) [LOG_DIR] [--compat]' unless address&.between?(0, 255)
  trap('TERM') { Process.kill('INT', $$) }
  Home.new(ARGV[0], address, ARGV[2] || File.join(__dir__, 'logs'), strict: !compat).run
end

# 距離試験の家側。pingを受けたら、受信強度と時刻を入れたpongを返す (通常モード、DIP ON・ON)。
# 文字メッセージも受けて表示する。1行打ってEnterを押すと、最後に受信した相手に送る。
# 使い方: ruby home.rb PORT HOME_ADDR [LOG_DIR] [--compat]
# lora0 が動いているPCでは、PORTは $XDG_RUNTIME_DIR/lora0-raw (exp/13)。このとき文字メッセージはCoAPで送り、
# 届かなければ logs/outbox.tsv に預かって、相手が聞こえたら送る (exp/14)。--net 10.220.0 でネットワークを変えられる。
# ドングルはStrict Mode (setup/strict.rb PORT on 60) が前提。元の設定のドングルなら --compat を付ける。
# Tab5の速度測定にも答える。測定中はメッセージを送らない。
# 記録: logs/home-YYYYMMDD.csv (列は docs/log-format.md)。Ctrl-Cで終了。
# 環境ノイズ (C0 C1 C2 C3) は問い合わせない。受信中のデータが失われるため。
require 'fileutils'
require 'socket'
require_relative 'lib/lora_packet'
require_relative 'lib/lora_chat'
require_relative 'lib/strict_frame'
require_relative 'lib/lora_bench'
require_relative 'lib/mailbox'

class Home
  CHANNEL = 0
  QUIET = 0.05   # これだけ途切れたら、パケットの終わりとみなす (秒)
  WAIT = 0.2     # 受信がないときに、送るものを確かめる間隔 (秒)
  CHECK = 1.0    # 送ってから、混雑でやめていないか確かめるまで (秒)。送信が終わり、次のpingはまだ来ないころ
  RETRY = 2      # つなぎ直しの間隔 (秒)
  HEADER = 'unix_ms,event,from,seq,rssi_home_dbm,home_count'

  # net: lora0 のネットワーク (上位3バイト)。nil なら、文字メッセージもドングルから直接送る
  def initialize(port, address, log_dir, strict: true, net: nil)
    @port, @address, @log_dir, @strict = port, address, log_dir, strict
    @count = 0
    @chat = LoraChat.new(address)
    @typed = Queue.new
    @bench = LoraBench.new(address)
    @net = net
    @server = CoapServer.new
    @mail = Mailbox.new(log_dir) if net
  end

  def run
    event('start', "開始: #{@port} アドレス#{@address}")
    puts "預かっているメッセージ: #{@mail.size}通" if @mail&.size&.positive?
    read_typed_lines
    loop do
      connect_and_serve
    rescue SystemCallError, IOError => e
      event('disconnect', "ドングルを使えません (#{e.class})。#{RETRY}秒ごとにつなぎ直します") unless @waiting
      @waiting = true
      sleep RETRY
      keep_typed
    end
  rescue Interrupt
    keep_typed
    event('stop', "終了: 受けたping #{@count}個")
  end

  private

  def connect_and_serve
    E220.open(@port, E220::NORMAL_BAUD) do |dongle|
      @waiting = false
      event('connect', '接続しました。pingを待っています')
      decoder = @strict ? StrictDecoder.new : LoraDecoder.new
      @check = nil
      @bench.stop
      open_coap
      loop do
        wait = [WAIT, @bench.wait(E220.now)].compact.min
        bytes = dongle.read(1, decoder.pending? ? QUIET : wait)
        found = bytes.empty? ? decoder.idle : decoder.feed(bytes + dongle.read_now)
        found.each { |item, rssi| receive(dongle, item, rssi) }
        next if decoder.pending?
        next if bench(dongle)
        typed
        @socket ? mail : chat(dongle)
        check_busy(dongle)
      end
    end
  end

  def open_coap
    @socket&.close
    @socket = nil
    return unless @net
    @socket = UDPSocket.new.tap { |s| s.bind("#{@net}.#{@address}", Coap::PORT) }
    puts "CoAPを待っています: coap://#{@net}.#{@address}/msg"
  rescue SystemCallError => e
    @socket = nil
    puts "CoAPは使えません (#{e.class})。文字は従来の形式で送ります"
  end

  # CoAPの送受信と、預かっているメッセージ
  def mail
    while (bytes, from = @socket.recvfrom_nonblock(1500, exception: false)) && bytes != :wait_readable
      coap(bytes, from[3], from[1])
    end
    late = @mail.timeout(E220.now)
    event('text_wait', "返事がないので預かります ###{late.id & 0xFFFF}: #{late.text}") if late
    to, request, letter = @mail.next_request(E220.now)
    return unless to
    send_coap(request, "#{@net}.#{to}", Coap::PORT)
    event('text_sent', "#{to}へ送信 (CoAP) ###{letter.id & 0xFFFF}: #{letter.text}", numbered(to, letter.id))
  end

  def send_coap(bytes, host, port)
    @socket.send(bytes, 0, host, port)
  rescue SystemCallError => e
    puts "CoAPを送れません (#{e.class})"
  end

  def numbered(station, id) = LoraPacket.new(from: station, seq: (id & 0xFFFF if id))

  def coap(bytes, host, port)
    return unless host.start_with?("#{@net}.")
    station = host[/\d+\z/].to_i
    reply, post = @server.receive([host, port], bytes, E220.now)
    send_coap(reply, host, port) if reply
    @mail.heard(station, E220.now) if reply
    return delivered(station, bytes) unless reply || post
    return unless post
    id, written, text = post
    packet = numbered(station, id)
    return event('text_again', "再送を受信 (CoAP) ###{packet.seq}", packet) unless @mail.new?(station, text, id:)
    shown = Mailbox.dated(text, written, Time.now)
    event('text', "★ #{station}から (CoAP): #{shown}", packet)
    keep('in', station, nil, shown)
  end

  def delivered(station, bytes)
    result, letter = @mail.answer(station, bytes, E220.now)
    return unless result
    @mail.heard(station, E220.now)
    packet = numbered(station, letter.id)
    case result
    when :ok
      event('text_ok', "届きました ###{packet.seq}: #{letter.text}", packet)
      keep('out', station, nil, letter.text)
    when :refused
      event('text_lost', "断られました ###{packet.seq}: #{letter.text}", packet)
      keep('lost', station, nil, letter.text)
    else event('text_wait', "相手が受け付けないので預かります ###{packet.seq}: #{letter.text}", packet)
    end
  end

  # 速度測定の間は true。メッセージも状態の問い合わせも、測定のパケットを失わせるので止める
  def bench(dongle)
    packet = @bench.next_packet(E220.now)
    dongle.send_to(@bench.peer, CHANNEL, packet) if packet
    log_bench(@bench.finished(E220.now))
    @bench.active?
  end

  def log_bench(run)
    return unless run
    event('bench', "速度測定に答えました: #{run.from}から#{run.seq}個、#{run.sent}個を返送 #{run.rssi || '?'}dBm", run, run.rssi)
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

  # ドングルが使えない間や、終わるときに、打った文字を失わない
  def keep_typed
    @mail&.say(@typed.pop, Time.now.to_i) until @mail.nil? || @typed.empty?
  end

  def typed
    until @typed.empty?
      line = @typed.pop
      if @socket
        puts 'いっぱいなので預かれません' unless @mail.say(line, Time.now.to_i)
      else
        @chat.say(line)
      end
      puts 'まだだれからも受信していません。受信したら送ります' unless @chat.peer
    end
  end

  # lora0 がないときの送りかた。4回で届かなければあきらめる
  def chat(dongle)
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
    return if item.is_a?(String) && bench_data(dongle, item, rssi)
    return event('data', "ほかのデータ #{item.bytesize}バイト: #{E220.hex(item[0, 24])}") if item.is_a?(String)
    return other(item, rssi) unless item.to == @address
    log_bench(@bench.stop) if item.from == @bench.peer # ふだんの通信に戻った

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

  # 測定のパケットなら true。元の設定では、最後の1バイトがRSSI
  def bench_data(dongle, item, rssi)
    unless @strict
      rssi = E220.dbm(item.getbyte(-1))
      item = item[0...-1]
    end
    return false unless @bench.receive(item, rssi, E220.now, @chat.peer)
    @check = nil
    log_bench(@bench.replaced)
    bench(dongle)
    true
  end

  def other(item, rssi)
    event('other', "自分あてのpingではない: #{item.kind} #{item.from}→#{item.to} ##{item.seq}", item, rssi)
  end

  def ping(dongle, item, rssi)
    @count = (@count + 1) & 0xFFFF
    @chat.heard(item.from, E220.now, ping: true)
    @mail&.heard(item.from, E220.now, ping: true)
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
    @mail&.heard(item.from, E220.now)
    answer(dongle, :text_ack, item, rssi, 0)
  ensure
    shown = item.text.gsub(/[[:cntrl:]]/, ' ') # 端末の制御に使われないようにする
    if @mail ? @mail.new?(item.from, shown, seq: item.seq) : @chat.new?(item)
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
    # CoAPのメッセージは返事のすぐ後に来て、長さも決まらない。問い合わせると、届きかけのものが消える
    @check = E220.now + CHECK if @strict && !@socket && !@chat.waiting?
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
  net = ARGV.slice!(ARGV.index('--net'), 2)[1] if ARGV.include?('--net')
  address = Integer(ARGV[1], 10, exception: false) if ARGV[1]
  abort '使い方: ruby home.rb PORT HOME_ADDR(0-255) [LOG_DIR] [--compat] [--net 10.220.0]' unless address&.between?(0, 255)
  net ||= '10.220.0' if File.basename(ARGV[0]) == 'lora0-raw'
  trap('TERM') { Process.kill('INT', $$) }
  Home.new(ARGV[0], address, ARGV[2] || File.join(__dir__, 'logs'), strict: !compat, net:).run
end

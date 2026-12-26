# Strict Modeのドングル1台とのやり取り (通常モード、WORモード)。measure/wor.rb と measure/sf_overlap.rb が使う。
require_relative 'strict_frame'

class StrictLink
  TIMEOUT = 0b100 # 0xA1: 空き確認の時間切れで、送るのをやめた
  OVERFLOW = 0b10 # 0xA1: 送信バッファがあふれた
  attr_reader :port

  def initialize(port)
    @port = port
    @modem = E220.open(port, E220::NORMAL_BAUD)
    @decoder = StrictDecoder.new
  end

  def name = File.basename(port)
  def broadcast(data) = @modem.send_to(0xFFFF, 0, data)

  # 届いているものを全部。[データか状態の返事, RSSI] の配列
  def poll = @decoder.feed(@modem.read_now)

  def clear
    @modem.clear
    @decoder = StrictDecoder.new
  end

  # 状態レジスタ。返事がなければ nil。受信中に呼ぶと、受信中のデータが失われる
  def status(register, count = 1, timeout: 0.4)
    @modem.write(E220.bytes(0xFF, 0xFF, 0xC1, register, count))
    limit = E220.now + timeout
    while E220.now < limit
      poll.each { |item, _| return item.values if item.is_a?(StrictStatus) && item.register == register }
      sleep 0.001
    end
    nil
  end

  # 送信の印 (0xA1) を読んで消す。送信待ちの間は返事が遅れるので、長めに待つ
  def take_flags
    flags = status(0xA1, timeout: 2) or raise "#{name}: 状態の返事がない (DIPとStrict Modeを確認)"
    @modem.write(E220.unhex('fffff0a1'))
    sleep 0.05
    clear
    flags[0]
  end

  # links のどれかに data が届いた時刻 (秒) と RSSI。全部に届くか、limit 秒たつと戻る
  def self.arrivals(links, data, since, limit)
    seen = {}
    while seen.size < links.size && E220.now - since < limit
      links.each do |link|
        link.poll.each { |item, rssi| seen[link] ||= [E220.now - since, rssi] if item == data }
      end
      sleep 0.001
    end
    seen
  end
end

# 文字メッセージの家側: 送る順番と時期、再送、重複の判定。通信はしない。時刻は秒。
# 送る時期の決め方は docs/protocol.md。
require 'securerandom'
require_relative 'lora_packet'

class LoraChat
  TRIES = 4          # 最初の1回と再送3回
  ACK_TIMEOUT = 5.0  # SF9: 本文 約1.1秒 + ack 約0.5秒 + Tab5がpingの返事を待つ間 (最大2秒) と余裕
  GAP = 0.8          # 相手と自分の送信が終わるのを待つ時間
  JITTER = 0.8       # 相手の送信と重なり続けないように、ばらつかせる幅
  SLOT = 2.8         # pingからこの時間までに送れば、次のping (5秒後) に重ならない (SF9)
  SILENT = 6.0       # これだけpingが聞こえなければ、待たずに送る
  REMEMBER = 8       # 重複の判定に使う、受信ずみメッセージの数

  attr_reader :peer

  # 連番は乱数から始める。1からだと、起動しなおした後の新しいメッセージが重複に見える
  def initialize(address, seq: SecureRandom.random_number(0x10000), random: Random.new)
    @address, @seq, @random = address, seq, random
    @waiting, @seen = [], []
    @tries = 0
    @ready = 0
  end

  # 1行を、入る長さに分ける。制御文字は空白にする
  def self.split(line)
    parts = []
    line.scrub('?').gsub(/[[:cntrl:]]/, ' ').strip.each_char do |c|
      parts << +'' if parts.empty? || parts.last.bytesize + c.bytesize > LoraText::MAX
      parts.last << c
    end
    parts
  end

  # 打った1行を送信待ちに入れる
  def say(line) = @waiting.concat(LoraChat.split(line))

  # 自分あてのpingかメッセージを受けた。返信はこの直後に送られる
  def heard(from, now, ping: false)
    @peer = from
    @last_ping = now if ping
    @ready = now + GAP + @random.rand * JITTER
  end

  # 初めて受けたメッセージなら true
  def new?(message)
    return false if @seen.include?(message)
    @seen = [*@seen, message].last(REMEMBER)
    true
  end

  # いま送るべきパケット。なければ nil
  def next_message(now)
    return if @deadline || @waiting.empty? || peer.nil? || now < @ready
    since_ping = now - @last_ping if @last_ping
    return if since_ping&.between?(SLOT, SILENT)
    @current ||= LoraText.new(from: @address, to: peer, seq: @seq, text: @waiting.first)
    @tries += 1
    @deadline = now + ACK_TIMEOUT
    @current
  end

  # ackを待っているか
  def waiting? = !@deadline.nil?

  # ackが送信中のメッセージのものなら、そのメッセージを返す
  def ack(packet)
    return unless @current && [packet.from, packet.seq] == [@current.to, @current.seq]
    finish
  end

  # 再送を使い切ったら、そのメッセージを返す
  def timeout(now)
    return unless @deadline && now >= @deadline
    @deadline = nil
    @ready = now + @random.rand * JITTER
    finish if @tries >= TRIES
  end

  private

  def finish
    @waiting.shift
    @seq = (@seq + 1) & 0xFFFF
    @tries = 0
    @deadline = nil
    @current.tap { @current = nil }
  end
end

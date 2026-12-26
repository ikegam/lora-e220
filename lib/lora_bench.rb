# 速度測定の答える側 (docs/protocol.md の「速度測定」)。通信はしない。時刻は秒。
require_relative 'e220'

class LoraBench
  # from は相手、seq は受けた数、sent は送った数、rssi は中央値
  Run = Struct.new(:from, :seq, :sent, :rssi)

  MAX = 197
  QUIET = 12.0  # これだけ何も来なければ終わり。続けて2往復失われても、1回の測定とみなせる長さ
  MARGIN = 0.15 # UART、モデムの処理、送信後の休み (0.05秒) と余裕

  attr_reader :peer

  def initialize(address)
    @address = address
    stop
  end

  # SF9/125kHzで電波が出ている時間 (e220/src/radio.rs と同じ式)
  def self.airtime(size) = (47.25 + (8 * (size + 3) + 8).ceildiv(28) * 5) * 512 / 125_000.0

  def active? = !@peer.nil?

  # 測定のパケットなら true。default は、送信元の書かれていないLBSの相手
  def receive(data, rssi, now, default = nil)
    case data[0, 3]
    when 'LBE'.b
      from = data.getbyte(4) or return false
      return true if from == @address # 自分のパケットが戻ったもの。返すと往復し続ける
      # 番号が進んでいなければ、新しい測定
      renew(from) if from != @peer || @index.nil? || data.getbyte(3) <= @index
      @index = data.getbyte(3)
      @queue = [data]
    when 'LBS'.b
      return false unless data.bytesize.between?(5, 6)
      from = data.getbyte(5) || default
      return false if from.nil? || from == @address
      renew(from)
      size = data.getbyte(4).clamp(4, MAX)
      @queue = Array.new(data.getbyte(3)) { |i| "LBD#{i.chr}".b + E220.bytes(i ^ 0x55) * (size - 4) }
    when 'LBD'.b then return true
    else return false
    end
    @count += 1
    @rssis << rssi if rssi
    @heard = now
    true
  end

  # いま送るパケット。なければ nil
  def next_packet(now)
    return if @queue.empty? || now < @free
    packet = @queue.shift
    @free = now + LoraBench.airtime(packet.bytesize) + MARGIN
    @sent += 1
    @heard = @free
    packet
  end

  # 次に送るまでの秒数。送るものがなければ nil
  def wait(now) = @queue.empty? ? nil : [@free - now, 0.001].max

  # 時間切れで終わった測定
  def finished(now) = (stop if active? && @queue.empty? && now >= @heard + QUIET)

  # 新しい測定が始まったために終わった、前の測定
  def replaced = @replaced.tap { @replaced = nil }

  # 測定をやめて、結果を返す。測定中でなければ nil
  def stop
    run = Run.new(@peer, @count, @sent, (E220.median(@rssis).round if @rssis.any?)) if active?
    @peer = @index = @replaced = nil
    @count = @sent = 0
    @queue, @rssis = [], []
    @free = @heard = 0
    run
  end

  private

  def renew(from)
    @replaced = stop
    @peer = from
  end
end

# Strict Mode (ver2.0) の受信データの区切り。形式は exp/08-strict-mode.md。
# 長さ(1) 宛先(2) データ RSSI(1) XOR(1)。長さは、長さ自身を除いた残り全部のバイト数。
# 状態の返事も同じ形で、宛先のかわりに FF FF C1、レジスタ番号、個数が入る。
require_relative 'lora_packet'

StrictStatus = Struct.new(:register, :values)

class StrictDecoder
  MIN = 4 # 宛先2 + RSSI + XOR (データなし)

  def initialize = @buf = ''.b
  def pending? = !@buf.empty?
  def feed(bytes) = scan(false) { @buf << bytes }

  # 受信が途切れたら呼ぶ
  def idle = scan(true)

  def self.xor(str) = str.each_byte.reduce(0, :^)

  # 1つ分を組み立てる (試験用)
  def self.frame(address, data, rssi)
    body = E220.bytes(data.bytesize + 4, address >> 8, address & 255) + data + E220.bytes(rssi + 256)
    body + E220.bytes(xor(body))
  end

  private

  # LoraDecoder と同じ形 [パケットか生のバイト列, RSSI] で返す。状態の返事は [StrictStatus, nil]
  def scan(idle)
    yield if block_given?
    found = []
    junk = ''.b
    until @buf.empty?
      size = @buf.getbyte(0)
      frame = @buf.byteslice(0, size + 1)
      if size >= MIN && frame.bytesize == size + 1 && StrictDecoder.xor(frame).zero?
        found << [junk, nil] unless junk.empty?
        junk = ''.b
        found << item(frame)
        @buf = @buf.byteslice(size + 1..)
      elsif size >= MIN && frame.bytesize <= size && !idle
        break
      else
        junk << @buf.slice!(0, 1)
      end
    end
    found << [junk, nil] unless junk.empty?
    found
  end

  def item(frame)
    # 一斉送信も宛先は FFFF。3バイト目と長さが状態の返事の形に合うときだけ、状態とみなす
    if frame.byteslice(1, 3) == "\xFF\xFF\xC1".b && frame.bytesize >= 8 && frame.bytesize == 7 + frame.getbyte(5)
      return [StrictStatus.new(frame.getbyte(4), frame.byteslice(6...-1).bytes), nil]
    end
    data = frame.byteslice(3...-2)
    packet = LoraPacket.decode(data) if data.bytesize == LoraPacket::LEN
    packet ||= LoraText.decode(data) if LoraText.size(data) == data.bytesize
    rssi = frame.getbyte(-2)
    [packet || data, (E220.dbm(rssi) unless rssi.zero?)] # 0は、強すぎて測れないとき
  end
end

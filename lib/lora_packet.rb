# 距離試験の ping / pong パケット。形式は docs/protocol.md。
require_relative 'e220'

LoraPacket = Struct.new(:kind, :from, :to, :seq, :unix, :home_rssi, :home_count, keyword_init: true) do
  # home_rssi は dBm。測れなかったときは nil (電文では 0)
  def encode
    rssi = home_rssi ? home_rssi.clamp(-256, -1) + 256 : 0
    kind_byte = self.class::VERSION << 4 | self.class::KINDS.fetch(kind)
    body = self.class::MAGIC + E220.bytes(kind_byte, from, to) +
           [seq & 0xFFFF, unix || 0, rssi, (home_count || 0) & 0xFFFF].pack('nNCn')
    body + [self.class.crc16(body)].pack('n')
  end

  def self.crc16(str)
    str.each_byte.reduce(0xFFFF) do |crc, byte|
      8.times.reduce(crc ^ byte << 8) { |c, _| (c & 0x8000 == 0 ? c << 1 : c << 1 ^ 0x1021) & 0xFFFF }
    end
  end

  # 先頭が正しいパケットでなければ nil
  def self.decode(bytes)
    return if bytes.bytesize < self::LEN || !bytes.start_with?(self::MAGIC)
    head, from, to, seq, unix, rssi, count, crc = bytes.unpack('x2CCCnNCnn')
    kind = self::KINDS.key(head & 15)
    return unless kind && head >> 4 == self::VERSION && crc == crc16(bytes.byteslice(0, self::LEN - 2))
    new(kind:, from:, to:, seq:, unix:, home_rssi: (E220.dbm(rssi) if rssi != 0), home_count: count)
  end
end
LoraPacket::LEN = 16
LoraPacket::VERSION = 1
LoraPacket::MAGIC = 'LR'.b.freeze
LoraPacket::KINDS = { ping: 1, pong: 2 }.freeze

# 区切りのないUARTのバイト列からパケットを探す。
# パケットは [LoraPacket, RSSI(dBm) か nil]、それ以外のデータは [生のバイト列, nil] で返す。
class LoraDecoder
  MAX_RAW = 256 # モジュールの最大パケット 200 + RSSI より大きい値

  def initialize = @buf = ''.b
  def pending? = !@buf.empty?
  def feed(bytes) = scan(false) { @buf << bytes }

  # 受信が途切れたら呼ぶ。途中までのパケットはもう完成しない
  def idle = scan(true)

  private

  def scan(idle)
    yield if block_given?
    found = []
    pos = 0
    while pos < @buf.bytesize
      rest = @buf.byteslice(pos..)
      packet = LoraPacket.decode(rest)
      unless packet
        started = rest.start_with?(LoraPacket::MAGIC) || rest == LoraPacket::MAGIC[0]
        break if started && rest.bytesize < LoraPacket::LEN && !idle
        pos += 1
        next
      end
      rssi = rest.getbyte(LoraPacket::LEN)
      break if rssi.nil? && !idle
      # 'L' は -180dBm でありえない値。RSSIが欠けて、次のパケットが始まっている
      rssi = nil if rssi == LoraPacket::MAGIC.getbyte(0)
      found << [@buf.byteslice(0, pos), nil] if pos > 0
      found << [packet, rssi && E220.dbm(rssi)]
      @buf = @buf.byteslice(pos + LoraPacket::LEN + (rssi ? 1 : 0)..)
      pos = 0
    end
    found << [@buf.slice!(0, pos), nil] if pos > 0 && (idle || pos >= MAX_RAW)
    found
  end
end

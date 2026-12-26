# 距離試験の ping / pong と、文字メッセージのパケット。形式は docs/protocol.md。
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
LoraPacket::KINDS = { ping: 1, pong: 2, text_ack: 4 }.freeze

# 文字メッセージ。text は UTF-8 で1〜120バイト
LoraText = Struct.new(:from, :to, :seq, :text, keyword_init: true) do
  def kind = :text

  def encode
    raise ArgumentError, "長さが範囲外: #{text.bytesize}" unless text.bytesize.between?(1, self.class::MAX)
    body = self.class::HEAD + E220.bytes(from, to) + [seq & 0xFFFF, text.bytesize].pack('nC') + text.b
    body + [LoraPacket.crc16(body)].pack('n')
  end

  # 先頭が正しいパケットでなければ nil
  def self.decode(bytes)
    return unless bytes.start_with?(self::HEAD) && (size = size(bytes))&.positive? && bytes.bytesize >= size
    from, to, seq, length = bytes.unpack('x3CCnC')
    text = bytes.byteslice(8, length).force_encoding(Encoding::UTF_8)
    return unless text.valid_encoding? && bytes.unpack1("@#{size - 2}n") == LoraPacket.crc16(bytes.byteslice(0, size - 2))
    new(from:, to:, seq:, text:)
  end

  # HEAD で始まるパケット全体の長さ。まだわからなければ nil、ありえない長さなら 0
  def self.size(bytes)
    length = bytes.getbyte(7) or return
    length.between?(1, self::MAX) ? length + 10 : 0
  end
end
LoraText::MAX = 120
LoraText::HEAD = "LR\x13".b.freeze

# 区切りのないUARTのバイト列からパケットを探す。
# パケットは [LoraPacket か LoraText, RSSI(dBm) か nil]、それ以外のデータは [生のバイト列, nil] で返す。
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
      packet = LoraPacket.decode(rest) || LoraText.decode(rest)
      size = (LoraText.size(rest) if rest.start_with?(LoraText::HEAD)) || LoraPacket::LEN
      unless packet
        started = rest.start_with?(LoraPacket::MAGIC) || rest == LoraPacket::MAGIC[0]
        break if started && rest.bytesize < size && !idle
        pos += 1
        next
      end
      rssi = rest.getbyte(size)
      break if rssi.nil? && !idle
      # 'L' は -180dBm でありえない値。RSSIが欠けて、次のパケットが始まっている
      rssi = nil if rssi == LoraPacket::MAGIC.getbyte(0)
      found << [@buf.byteslice(0, pos), nil] if pos > 0
      found << [packet, rssi && E220.dbm(rssi)]
      @buf = @buf.byteslice(pos + size + (rssi ? 1 : 0)..)
      pos = 0
    end
    found << [@buf.slice!(0, pos), nil] if pos > 0 && (idle || pos >= MAX_RAW)
    found
  end
end

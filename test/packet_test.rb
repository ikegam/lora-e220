require_relative 'helper'
require_relative '../lib/lora_packet'

def ping(seq) = LoraPacket.new(kind: :ping, from: 3, to: 1, seq:, unix: 0, home_rssi: nil, home_count: 0)
def pong(seq) = LoraPacket.new(kind: :pong, from: 1, to: 3, seq:, unix: 1_798_254_000, home_rssi: -57, home_count: 7)
def air(packet, rssi) = packet.encode + E220.bytes(rssi)

# 分けて渡し、最後に途切れたことにする
def decode_all(*chunks)
  d = LoraDecoder.new
  chunks.flat_map { |c| d.feed(c) } + d.idle.tap { ok !d.pending? }
end

test('CRCの検査値') { same 0x29B1, LoraPacket.crc16('123456789') }

test('docs/protocol.md の例と一致する') do
  doc = File.join(ROOT, 'docs/protocol.md')
  ok File.exist?(doc), 'docs/protocol.md がない'
  found = File.read(doc).scan(/\b4c 52(?: \h\h){14}\b/i).map { |h| E220.unhex(h) }.uniq
  packets = found.filter_map { |b| LoraPacket.decode(b) }
  same %i[ping pong], packets.map(&:kind).uniq.sort
  packets.each { |p| ok found.include?(p.encode) }
  ok packets.include?(ping(1)), 'pingの例が違う'
  ok packets.include?(pong(1)), 'pongの例が違う'
end

test('往復') do
  no_rssi = pong(1).tap { |p| p.home_rssi = nil }
  [ping(0), ping(0xFFFF), pong(0x1234), no_rssi].each { |p| same p, LoraPacket.decode(p.encode) }
end

test('1ビットでも壊れたら受け付けない') do
  (0...128).each do |bit|
    b = pong(300).encode
    b.setbyte(bit / 8, b.getbyte(bit / 8) ^ 1 << bit % 8)
    same nil, LoraPacket.decode(b)
  end
end

test('ほかの版と種類は受け付けない') do
  [0x21, 0x13, 0x10].each do |kind|
    b = ping(1).encode[0, 14]
    b.setbyte(2, kind)
    same nil, LoraPacket.decode(b + [LoraPacket.crc16(b)].pack('n'))
  end
end

test('どこで分かれて届いても1個') do
  bytes = air(pong(9), 0xC0)
  (0..17).each { |i| same [[pong(9), -64]], decode_all(bytes[0, i], bytes[i..]) }
  same [[pong(9), -64]], decode_all(*bytes.chars)
end

test('続けて届いたパケット') do
  same [[ping(1), -64], [pong(2), -80]], decode_all(air(ping(1), 0xC0) + air(pong(2), 0xB0))
end

test('1バイト欠けても次のパケットを取り出す') do
  (0..16).each do |lost|
    first = air(ping(1), 0xC0)
    first.slice!(lost)
    got = decode_all(first + air(pong(2), 0xB0))
    same [pong(2), -80], got.last
    same 2, got.size
    same [ping(1), nil], got.first if lost == 16
  end
end

test('途中で切れたパケットは次を巻き込まない') do
  d = LoraDecoder.new
  same [], d.feed(ping(1).encode[0, 10])
  same [[ping(1).encode[0, 10], nil]], d.idle
  same [[ping(2), -64]], d.feed(air(ping(2), 0xC0))
end

test('ほかのデータはまとめて出る') do
  data = "HELLO LR and more\xC7".b
  same [[data, nil]], decode_all(data[0, 7], data[7..])
end

require_relative 'helper'
require_relative '../lib/lora_packet'

def ping(seq) = LoraPacket.new(kind: :ping, from: 3, to: 1, seq:, unix: 0, home_rssi: nil, home_count: 0)
def pong(seq) = LoraPacket.new(kind: :pong, from: 1, to: 3, seq:, unix: 1_798_254_000, home_rssi: -57, home_count: 7)
def ack(seq) = LoraPacket.new(kind: :text_ack, from: 1, to: 3, seq:, unix: 1_798_254_000, home_rssi: -57, home_count: 0)
def text(string, seq: 0xABCD) = LoraText.new(from: 3, to: 1, seq:, text: string)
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
  same %i[ping pong text_ack], packets.map(&:kind).uniq.sort
  packets.each { |p| ok found.include?(p.encode) }
  ok packets.include?(ping(1)), 'pingの例が違う'
  ok packets.include?(pong(1)), 'pongの例が違う'
  ok packets.include?(ack(0xABCD)), 'ackの例が違う'
  texts = File.read(doc).scan(/\b4c 52 13(?: \h\h)+\b/i).map { |h| E220.unhex(h) }
  same [text('公園')], texts.map { |b| LoraText.decode(b) }.uniq
  texts.each { |b| same b, text('公園').encode }
end

test('往復') do
  no_rssi = pong(1).tap { |p| p.home_rssi = nil }
  [ping(0), ping(0xFFFF), pong(0x1234), ack(5), no_rssi].each { |p| same p, LoraPacket.decode(p.encode) }
end

test('1ビットでも壊れたら受け付けない') do
  (0...128).each do |bit|
    b = pong(300).encode
    b.setbyte(bit / 8, b.getbyte(bit / 8) ^ 1 << bit % 8)
    same nil, LoraPacket.decode(b)
  end
end

test('ほかの版と種類は受け付けない') do
  [0x21, 0x13, 0x15, 0x10].each do |kind|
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

test('文字: 往復と、壊れたもの') do
  ['a', '公園の入口', 'x' * 120, 'あ' * 40].each { |s| same text(s), LoraText.decode(text(s).encode) }
  good = text('abc').encode
  (0...good.bytesize * 8).each do |bit|
    b = good.dup
    b.setbyte(bit / 8, b.getbyte(bit / 8) ^ 1 << bit % 8)
    same nil, LoraText.decode(b)
  end
  (0...good.bytesize).each { |i| same nil, LoraText.decode(good[0, i]) }
  ['', 'x' * 121].each { |s| ok((text(s).encode rescue true) == true) }
end

test('文字: ありえない長さとUTF-8でないものは、ほかのデータとして出る') do
  [[0, ''], [121, 'a' * 121], [2, "\xE5\x85"]].each do |length, body|
    b = LoraText::HEAD + E220.bytes(3, 1, 0, 1, length) + body.b
    b += [LoraPacket.crc16(b)].pack('n')
    same [[b, nil]], decode_all(b)
  end
end

test('文字: どこで分かれて届いても取り出す') do
  bytes = air(ping(1), 0xC0) + air(text('LR LR 公園'), 0xC0) + air(ack(2), 0xB0)
  want = [[ping(1), -64], [text('LR LR 公園'), -64], [ack(2), -80]]
  (0..bytes.bytesize).each { |i| same want, decode_all(bytes[0, i], bytes[i..]) }
  same [pong(2), -80], decode_all(text('hello, hello').encode[0, 12] + air(pong(2), 0xB0)).last
end

# Strict Mode の区切り
require_relative 'helper'
require_relative '../lib/strict_frame'

test('strict: 実機で受けたHELLOと状態の返事') do
  d = StrictDecoder.new
  same [['HELLO'.b, nil]], d.feed(E220.unhex('09000448454c4c4f004f'))
  same [[StrictStatus.new(0xA0, [0, 2, 0, 0x99, 0xFE]), nil]], d.feed(E220.unhex('0bffffc1a00500020099fe0a'))
  ok !d.pending?
end

test('strict: 1バイトずつ、連続、雑音の後でも区切れる') do
  ping = LoraPacket.new(kind: :ping, from: 3, to: 1, seq: 7, unix: 0)
  text = LoraText.new(from: 3, to: 1, seq: 8, text: 'こうえん')
  bytes = StrictDecoder.frame(1, ping.encode, -90) + StrictDecoder.frame(1, text.encode, -91)
  d = StrictDecoder.new
  same [[7, -90], [8, -91]], bytes.each_char.flat_map { |c| d.feed(c) }.map { |i, r| [i.seq, r] }
  found = d.feed("\x02\x01".b + bytes)
  same ["\x02\x01".b, 7, 8], [found[0][0], found[1][0].seq, found[2][0].seq]
  bad = bytes.dup.tap { |b| b.setbyte(10, b.getbyte(10) ^ 1) }
  seqs = (d.feed(bad) + d.idle).map(&:first).reject { |i| i.is_a?(String) }.map(&:seq)
  same [8], seqs
end

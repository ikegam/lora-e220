# Strict Mode の区切りと、home.rb の応答
require 'pty'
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

Dir.mktmpdir do |dir|
  master, slave = PTY.open
  slave.binmode.raw!
  master.binmode
  port = File.join(dir, 'port')
  File.symlink(slave.path, port) # 残ったとき、ほかの端末に再利用された /dev/pts/N を開かせない
  keys_in, keys = IO.pipe
  pid = spawn('ruby', File.join(ROOT, 'home.rb'), port, '1', dir, in: keys_in, out: File::NULL)
  begin
    test('strict: home.rbがpongを返し、あとで混雑を確かめて記録する') do
      sleep 0.7
      master.write(StrictDecoder.frame(1, LoraPacket.new(kind: :ping, from: 3, to: 1, seq: 5, unix: 0).encode, -80))
      out = ''.b
      limit = E220.now + 4
      while out.bytesize < 24 && E220.now < limit
        out << master.read_nonblock(64) if master.wait_readable(0.2)
      end
      pong = LoraPacket.decode(out[3..])
      same [:pong, 5, -80], [pong.kind, pong.seq, pong.home_rssi]
      same E220.unhex('ffffc1a101'), out[19..]
      body = E220.unhex('07ffffc1a10104')
      master.write(body + E220.bytes(StrictDecoder.xor(body)))
      ok master.wait_readable(2), '印を消していない'
      same E220.unhex('fffff0a1'), master.readpartial(16).b
      sleep 0.2
      ok File.read(Dir[File.join(dir, '*.csv')].first).include?(',busy,'), 'busyの記録がない'
    end
    test('strict: 文字を送ったら、ackを待つ間は状態を問い合わせない') do
      keys.puts 'a'
      master.write(StrictDecoder.frame(1, LoraPacket.new(kind: :ping, from: 3, to: 1, seq: 6, unix: 0).encode, -80))
      out = ''.b
      limit = E220.now + 3.5
      out << master.read_nonblock(64) if master.wait_readable(0.2) while E220.now < limit
      sent = out.index("LR\x13".b) or raise '文字を送っていない'
      ok !out.byteslice(sent..).include?(E220.unhex('ffffc1a1')), '状態を問い合わせた'
    end
  ensure
    Process.kill('TERM', pid)
    Process.wait(pid)
  end
end

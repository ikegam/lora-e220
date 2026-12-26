# 速度測定の答える側と、home.rb での動き
require 'pty'
require_relative 'helper'
require_relative '../lib/lora_bench'
require_relative '../lib/strict_frame'

def lbe(index, from: 3, run: 7, size: 197) = "LBE".b + E220.bytes(index, from, 0, run) + 'x'.b * (size - 7)

test('bench: 送信時間はRust側と同じ') do
  near 0.316, LoraBench.airtime(16), 0.001
  near 0.992, LoraBench.airtime(130), 0.001
end

test('bench: LBEはそのまま返す。自分のもの、短いもの、ほかのデータは返さない') do
  b = LoraBench.new(1)
  ok !b.receive('HELLO'.b, -80, 0) && !b.receive('LBE'.b, -80, 0) && !b.active?
  ok b.receive(lbe(0, from: 1), -80, 0) && !b.active?
  ok b.receive(lbe(0), -80, 0)
  same [3, lbe(0), nil], [b.peer, b.next_packet(0), b.next_packet(9)]
  ok b.receive(lbe(2), nil, 7)
  same lbe(2), b.next_packet(7)
  same nil, b.finished(19)
  same LoraBench::Run.new(3, 2, 2, -80), b.finished(22)
  same [nil, false], [b.finished(99), b.active?]
end

test('bench: 番号が戻ったら別の測定') do
  b = LoraBench.new(1)
  [0, 1, 0].each { |i| b.receive(lbe(i), -80, i) && b.next_packet(i * 3) }
  same 2, b.replaced.seq
  same [nil, 1], [b.replaced, b.stop.seq]
end

test('bench: LBSには送信時間をあけてLBDを送る') do
  b = LoraBench.new(1)
  ok !b.receive("LBS\x03\xC5".b, -80, 0), '相手がわからない'
  ok b.receive("LBS\x03\xC5".b, -80, 0, 3)
  first = b.next_packet(0)
  same ["LBD\x00\x55".b, 197], [first[0, 5], first.bytesize]
  same nil, b.next_packet(1.4)
  near 1.6, b.wait(0), 0.1
  same [1, 2], [2, 4].map { |t| b.next_packet(t).getbyte(3) }
  same [nil, nil], [b.next_packet(9), b.wait(9)]
  ok b.receive("LBS\x01\xFF\x05".b, -80, 20, 3)
  same [5, 197], [b.peer, b.next_packet(20).bytesize]
end

[true, false].each do |strict|
  Dir.mktmpdir do |dir|
    master, slave = PTY.open
    slave.binmode.raw!
    master.binmode
    port = File.join(dir, 'port')
    File.symlink(slave.path, port)
    keys_in, keys = IO.pipe
    options = strict ? [] : ['--compat']
    pid = spawn('ruby', File.join(ROOT, 'home.rb'), port, '1', dir, *options, in: keys_in, out: File::NULL)
    give = lambda do |data|
      master.write(strict ? StrictDecoder.frame(1, data, -90) : data + E220.bytes(0xA6))
    end
    ping = ->(seq) { give[LoraPacket.new(kind: :ping, from: 3, to: 1, seq:, unix: 0).encode] }
    collect = lambda do |seconds|
      out = ''.b
      limit = E220.now + seconds
      while (left = limit - E220.now) > 0
        out << master.read_nonblock(512) if master.wait_readable(left)
      end
      out
    end
    rows = -> { Dir[File.join(dir, '*.csv')].flat_map { |f| File.readlines(f, chomp: true) }.map { |l| l.split(',', -1) } }
    begin
      test("bench: home.rb (#{strict ? 'Strict' : 'compat'}) が測定に答え、終わったら元に戻る") do
        sleep 0.7
        ping[1]
        ok collect[0.4].include?("LR\x12".b), 'pongがない'
        keys.puts 'a' # 測定が終わるまで送らない
        2.times do |i|
          give[lbe(i)]
          # 状態の問い合わせ (pongの1秒後のはず) もメッセージも出さない
          same "\x00\x03\x00".b + lbe(i), collect[1.6]
        end
        same 0, rows.call.count { |r| %w[bench data].include?(r[1]) }
        ping[2]
        out = collect[2.0]
        ok out.start_with?("\x00\x03\x00LR\x12".b) && out.include?("LR\x13".b), 'pongとメッセージがない'
        same [%w[3 2 -90]], rows.call.select { |r| r[1] == 'bench' }.map { |r| r[2, 3] }
        same %w[1 2], rows.call.select { |r| r[1] == 'ping' }.map { |r| r[3] }
      end
      test("bench: home.rb (#{strict ? 'Strict' : 'compat'}) がLBSに続けて答える") do
        give["LBS\x03\x10\x03".b]
        found = collect[2.0].scan(/\x00\x03\x00LBD(.)/mn).flatten.map(&:ord)
        same [0, 1, 2], found
      end
    ensure
      Process.kill('KILL', pid)
      Process.wait(pid)
    end
  end
end

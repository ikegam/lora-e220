# home.rb を、本物のUDP (127.0.0.x) とpty (ドングルの代わり) につないで動かす
require 'pty'
require 'socket'
require_relative 'helper'
require_relative '../lib/strict_frame'
require_relative '../lib/coap'

Dir.mktmpdir do |dir|
  master, slave = PTY.open
  slave.binmode.raw!
  master.binmode
  File.symlink(slave.path, "#{dir}/port")
  logs = "#{dir}/logs"
  keys_in, keys = IO.pipe
  start = lambda do
    spawn('ruby', "#{ROOT}/home.rb", "#{dir}/port", '1', logs, '--net', '127.0.0', in: keys_in, out: ["#{dir}/out.txt", 'a'], err: %i[child out])
  end
  kept = -> { Dir["#{logs}/messages-*.tsv"].flat_map { |f| File.readlines(f, chomp: true) }.map { |l| l.split("\t", 5) } }
  tab5 = UDPSocket.new.tap { |s| s.bind('127.0.0.3', Coap::PORT) }
  receive = ->(seconds) { tab5.wait_readable(seconds) && Coap.decode(tab5.recv(1500)) }
  ping = lambda do |seq|
    data = LoraPacket.new(kind: :ping, from: 3, to: 1, seq:, unix: 0).encode
    master.write(StrictDecoder.frame(0xFFFF, data, -50))
  end
  pid = start.call
  begin
    test('home+CoAP: 受けて表示し、返事をする。従来の形式で来た同じものは出さない') do
      wait_for { File.exist?("#{dir}/out.txt") && File.read("#{dir}/out.txt").include?('CoAPを待っています') }
      written = Time.now.to_i - 3600
      2.times do |i|
        tab5.send(Coap.post('公園', mid: 5 + i, id: 0x1234ABCD, written:).encode, 0, '127.0.0.1', Coap::PORT)
        same ['2.04', 5 + i], receive[3].then { |m| [m.code, m.mid] }
      end
      text = LoraText.new(from: 3, to: 1, seq: 0xABCD, text: '公園').encode
      master.write(StrictDecoder.frame(1, text, -50))
      ok master.wait_readable(3), 'ackがない'
      master.readpartial(100)
      sleep 0.2
      same [['in', '3', "(#{Time.at(written).strftime('%H:%M')}に書いた) 公園"]], kept.call.map { |r| r.values_at(1, 2, 4) }
    end

    test('home+CoAP: 聞こえるまで預かり、再起動しても、順番に1度ずつ届ける') do
      keys.puts 'いち', 'に'
      wait_for { File.exist?("#{logs}/outbox.tsv") && File.readlines("#{logs}/outbox.tsv").size == 2 }
      same nil, receive[1.5] # 番号3のpingはまだ来ていない
      Process.kill('INT', pid)
      Process.wait(pid)
      pid = start.call
      wait_for { File.read("#{dir}/out.txt").include?('預かっているメッセージ: 2通') }
      got = []
      ping[1]
      2.times do
        m = receive[8] or raise '届かない'
        got << Coap.read_post(m)[2]
        tab5.send(Coap::Message.new(type: :ack, code: '2.04', mid: m.mid).encode, 0, '127.0.0.1', Coap::PORT)
      end
      same %w[いち に], got
      wait_for { File.empty?("#{logs}/outbox.tsv") }
      same nil, receive[0.5]
      same %w[いち に], kept.call.select { |r| r[1] == 'out' }.map(&:last)
    end

    test('home+CoAP: ドングルが抜けている間に打った文字も、終了しても残る') do
      File.unlink("#{dir}/port")
      [master, slave].each(&:close)
      wait_for { File.read("#{dir}/out.txt").include?('ドングルを使えません') }
      keys.puts 'さん'
      sleep 0.3
      Process.kill('INT', pid)
      Process.wait(pid)
      ok File.read("#{logs}/outbox.tsv").include?('さん'), '消えた'
      pid = start.call
    end
  ensure
    Process.kill('INT', pid)
    Process.wait(pid)
  end
end

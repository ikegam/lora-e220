# Rubyの電文 (lib/lora_packet.rb、lib/strict_frame.rb) と、Rustの e220 home が話せること。擬似端末を使い、電波は出ない
require 'pty'
require_relative 'helper'
require_relative '../lib/strict_frame'

crate = File.join(ROOT, 'e220')
system('cargo', 'build', '--quiet', chdir: crate) || abort('e220 を作れない')
target = ENV['CARGO_TARGET_DIR'] || File.join(crate, 'target')

[true, false].each do |strict|
  test("interop: #{strict ? 'Strict Mode' : '元の設定'}") do
    Dir.mktmpdir do |dir|
      master, slave = PTY.open
      slave.binmode.raw!
      master.binmode
      port = File.join(dir, 'port')
      File.symlink(slave.path, port) # 残ったとき、ほかの端末に再利用された /dev/pts/N を開かせない
      keys_in, keys = IO.pipe
      out = File.join(dir, 'out.txt')
      pid = spawn(File.join(target, 'debug/e220'), 'home', port, '--address', '1', '--logs', dir,
                  '--strict', strict ? 'on' : 'off', in: keys_in, out:, err: out)
      give = lambda do |packet|
        master.write(strict ? StrictDecoder.frame(1, packet.encode, -80) : packet.encode + E220.bytes(0xB0))
      end
      receive = lambda do
        loop do
          ok master.wait_readable(5), '返事がない'
          bytes = master.readpartial(200).b
          next if bytes == E220.unhex('ffffc1a005') # 混雑で送信をやめたかの問い合わせ
          same "\x00\x03\x00".b, bytes[0, 3]
          break bytes[3..]
        end
      end
      wait_for { File.read(out).include?('接続しました') }
      give[LoraPacket.new(kind: :ping, from: 3, to: 1, seq: 5, unix: 0)]
      pong = LoraPacket.decode(receive[])
      same [:pong, 1, 3, 5, -80, 1], [pong.kind, pong.from, pong.to, pong.seq, pong.home_rssi, pong.home_count]
      sleep 0.6
      give[LoraText.new(from: 3, to: 1, seq: 8, text: '公園')]
      ack = LoraPacket.decode(receive[])
      same [:text_ack, 8, -80], [ack.kind, ack.seq, ack.home_rssi]
      keys.puts 'おかえり'
      text = LoraText.decode(receive[])
      same [1, 3, 'おかえり'], [text.from, text.to, text.text]
      give[LoraPacket.new(kind: :text_ack, from: 3, to: 1, seq: text.seq, unix: 0)]
      wait_for { File.read(out).include?('届きました') }
    ensure
      Process.kill('TERM', pid)
      Process.wait(pid)
    end
  end
end

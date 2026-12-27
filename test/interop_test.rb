# Rubyの電文 (lib/lora_packet.rb、lib/strict_frame.rb) と、Rustの e220 ping と send が話せること。擬似端末を使い、電波は出ない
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
      give = lambda do |packet|
        master.write(strict ? StrictDecoder.frame(4, packet.encode, -80) : packet.encode + E220.bytes(0xB0))
      end
      receive = lambda do
        ok master.wait_readable(5), '何も送ってこない'
        bytes = master.readpartial(200).b
        same "\x00\x01\x00".b, bytes[0, 3]
        bytes[3..]
      end
      run = lambda do |*args, &answer|
        out = File.join(dir, 'out.txt')
        pid = spawn(File.join(target, 'debug/e220'), args[0], port, *args[1..], '--from', '4', '--to', '1',
                    '--strict', strict ? 'on' : 'off', out:, err: out)
        answer.call
        wait_for { Process.wait(pid, Process::WNOHANG) }
        ok $?.success?, File.read(out)
        File.read(out)
      ensure
        Process.kill('KILL', pid) if pid && $?&.pid != pid
      end
      shown = run.call('ping', '--count', '1') do
        ping = LoraPacket.decode(receive[])
        same [:ping, 4, 1, 1], [ping.kind, ping.from, ping.to, ping.seq]
        give[LoraPacket.new(kind: :pong, from: 1, to: 4, seq: 1, unix: 0, home_rssi: -70, home_count: 1)]
      end
      ok shown.include?('here -80 dBm, there -70 dBm'), shown
      run.call('send', '--text', '公園') do
        text = LoraText.decode(receive[])
        same [4, 1, '公園'], [text.from, text.to, text.text]
        give[LoraPacket.new(kind: :text_ack, from: 1, to: 4, seq: text.seq, unix: 0)]
      end
    end
  end
end

# 本物のドングルの代わりにpty (仮想端末) をつないで、home.rb を動かす
require 'pty'
require_relative 'helper'
require_relative '../lib/lora_packet'

def wait_for(seconds = 6)
  limit = E220.now + seconds
  until (value = yield)
    raise '時間切れ' if E220.now > limit
    sleep 0.02
  end
  value
end

Dir.mktmpdir do |dir|
  port, logs, out = %w[port logs out.txt].map { |n| File.join(dir, n) }
  plug = lambda do
    master, slave = PTY.open
    slave.binmode.raw!
    File.symlink(slave.path, port)
    [master.binmode, slave]
  end
  log = -> { Dir[File.join(logs, '*.csv')].sort.flat_map { |f| File.readlines(f, chomp: true) } }
  count = ->(event) { log.call.count { |l| l.split(',')[1] == event } }
  read = lambda do |io, size|
    buf = ''.b
    while buf.bytesize < size
      ok io.wait_readable(3), "#{size}バイト届くはずが#{buf.bytesize}バイト"
      buf << io.readpartial(size - buf.bytesize)
    end
    buf
  end
  ping = ->(seq, to: 1) { LoraPacket.new(kind: :ping, from: 3, to:, seq:, unix: 0).encode + E220.bytes(0xA6) }

  master, slave = plug.call
  pid = spawn('ruby', File.join(ROOT, 'home.rb'), port, '1', logs, out:, err: out)
  begin
    test('home: pingにpongを返す') do
      wait_for { count['connect'] == 1 }
      master.write(ping[258])
      reply = read[master, 19]
      same [0, 3, 0], reply.bytes.first(3)
      pong = LoraPacket.decode(reply[3..])
      same [:pong, 1, 3, 258, -90, 1], [pong.kind, pong.from, pong.to, pong.seq, pong.home_rssi, pong.home_count]
      near Time.now.to_i, pong.unix, 2
    end

    test('home: 雑音と壊れたパケットの後でも返す。自分あて以外には返さない') do
      broken = ping[259].tap { |b| b.setbyte(6, 99) }
      master.write("noise\xC0".b + broken + ping[260, to: 2] + ping[261])
      pong = LoraPacket.decode(read[master, 19][3..])
      same [261, 2], [pong.seq, pong.home_count]
      ok !master.wait_readable(0.3), '余分な送信がある'
    end

    test('home: 抜いて挿し直しても続く') do
      File.unlink(port)
      [master, slave].each(&:close)
      wait_for { count['disconnect'] == 1 }
      master, = plug.call
      wait_for { count['connect'] == 2 }
      master.write(ping[262])
      same 3, LoraPacket.decode(read[master, 19][3..]).home_count
    end

    test('home: Ctrl-Cできれいに終わり、記録が残る') do
      wait_for { count['pong'] == 3 }
      Process.kill('INT', pid)
      _, status = wait_for { Process.wait2(pid, Process::WNOHANG) }
      pid = nil
      ok status.success?
      ok !File.read(out).match?(/\.rb:\d/), File.read(out)
      same 1, log.call.grep(/\Aunix_ms,/).size
      same %w[258 261 262], log.call.map { |l| l.split(',') }.select { |v| v[1] == 'ping' }.map { |v| v[3] }
      same '-90', log.call.find { |l| l.include?(',ping,') }.split(',')[4]
      same [1, 1], [count['other'], count['stop']]
    end
  ensure
    Process.kill('KILL', pid) && Process.wait(pid) if pid
  end
end

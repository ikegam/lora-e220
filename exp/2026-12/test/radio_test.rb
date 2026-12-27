# measure/wor.rb、measure/sf_overlap.rb を、擬似端末につないだ偽のドングルで動かす。電波は出ない
require 'pty'
require 'open3'
require_relative 'helper'
require_relative '../lib/strict_frame'

# 偽のドングルと、その間の電波
class FakeAir
  Dongle = Struct.new(:mode, :sf, :link, :io, :slave, :flags, :level)
  AIRTIME = 0.45
  attr_reader :dongles

  # specs: [モード, SF, 受信側での強さ]
  def initialize(dir, specs, period: 0.5, survive: true)
    @period, @survive, @lock, @last = period, survive, Mutex.new, nil
    @dongles = specs.each_with_index.map do |(mode, sf, level), i|
      master, slave = PTY.open
      slave.binmode.raw!
      master.binmode
      link = File.join(dir, "port#{i}")
      File.symlink(slave.path, link) # 残ったとき、ほかの端末に再利用された /dev/pts/N を開かせない
      Dongle.new(mode, sf, link, master, slave, 0, level)
    end
    @threads = @dongles.map { |d| Thread.new { loop { command(d, d.io.readpartial(512).b) } } }
    @threads.each { |t| t.report_on_exception = false }
  end

  def links = @dongles.map(&:link)

  def close
    @threads.each(&:kill)
    @dongles.each { |d| d.io.close; d.slave.close }
  end

  private

  def reply(dongle, register, value)
    body = E220.bytes(7, 0xFF, 0xFF, 0xC1, register, 1, value)
    dongle.io.write(body + E220.bytes(StrictDecoder.xor(body)))
  end

  def command(dongle, bytes)
    return if dongle.mode == :sleep # WOR受信は、書いたものを捨てる
    case bytes.byteslice(0, 3)
    when "\xFF\xFF\xC1".b
      register = bytes.getbyte(3)
      value = register == 0xA1 ? dongle.flags : 0
      value = (E220.now < @last[:until] ? @last[:from].level : -110) + 256 if register == 0xA3 && @last
      reply(dongle, register, value)
    when "\xFF\xFF\xF0".b then dongle.flags = 0
    else transmit(dongle, bytes.byteslice(3..))
    end
  end

  def transmit(from, data)
    now = E220.now
    @lock.synchronize do
      if @last && now < @last[:until]
        return from.flags = 4 if now - @last[:at] > 0.03 # 空き確認で待ち、時間切れ
        @last[:alive] = @survive
      end
      air = { from:, at: now, until: now + AIRTIME + (from.mode == :wake ? @period : 0), alive: @last.nil? || now > @last[:until] || @survive }
      @last = air
      Thread.new do
        sleep air[:until] - now
        next unless air[:alive]
        @dongles.each do |d|
          next if d == from || d.sf != from.sf || (d.mode == :sleep && from.mode != :wake)
          d.io.write(StrictDecoder.frame(0xFFFF, data, -50))
        end
      end
    end
  end
end

def script(*args)
  out, status = Open3.capture2e('ruby', *args.map(&:to_s), chdir: ROOT)
  [out, status.success?]
end

def with_air(...)
  Dir.mktmpdir do |dir|
    air = FakeAir.new(dir, ...)
    yield air
  ensure
    air&.close
  end
end

test('wor: 役を自分で見つけ、届いた数と時間を出す') do
  with_air([[:normal, 9, -50], [:sleep, 9, -50], [:wake, 9, -50]]) do |air|
    out, good = script('measure/wor.rb', 500, '--seconds', 3, *air.links)
    ok good, out
    ok out.include?('WOR受信 port1、WOR送信 port2、通常 port0'), out
    ok out.match?(%r{^WOR送信: WOR受信へ ([1-9]\d*)/\1、9\d\dms}), out
    ok out.match?(%r{^通常送信: WOR受信へ 0/[1-9]}), out
    ok out.include?('から送る: 0/3'), out
    ok !out.include?('注意'), out
  end
end

test('wor: DIPが違えば止まる') do
  with_air([[:normal, 9, -50], [:sleep, 9, -50], [:normal, 9, -50]]) do |air|
    out, good = script('measure/wor.rb', 500, *air.links)
    ok !good && out.include?('WOR送信のドングルが見つからない'), out
  end
  with_air([[:normal, 9, -50]] * 3) do |air|
    out, good = script('measure/wor.rb', 500, *air.links)
    ok !good && out.include?('1台のはず'), out
  end
end

Thread.report_on_exception = false
test('sf_overlap: 重なったときだけ数え、待った方を区別する') do
  { [9, 'same', false] => 'そのうち届いた 0、失われた 4', [7, 'diff', true] => 'そのうち届いた 4、失われた 0' }.map do |(sf, mode, survive), want|
    Thread.new do
      with_air([[:normal, 9, -52], [:normal, 9, -50], [:normal, sf, -50]], survive:) do |air|
        out, good = script('measure/sf_overlap.rb', mode, *air.links, '--trials', 2, '--delays=-100,0,100')
        ok good, out
        ok out.include?('送信側 -52dBm、じゃま役 -50dBm、差 2dB。よい'), out
        ok out.include?('ずれ -100ms: じゃま役が待った、じゃま役が待った'), out
        ok out.include?('ずれ +100ms: 送信側が待った、送信側が待った'), out
        ok out.include?("重なった 4/8、#{want}"), out
        wrong, = script('measure/sf_overlap.rb', mode == 'same' ? 'diff' : 'same', *air.links)
        ok wrong.include?('じゃま役のSFが違う'), wrong
      end
    end
  end.each(&:value)
end

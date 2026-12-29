# line.rb A B: a silent audio line between two Unix sockets, s16le mono 48 kHz. Like a sound card, it gives
# each side 20 ms of sound every 20 ms: what the other side plays, or else silence.
require 'socket'
BLOCK = 1920
sides = ARGV.map { UNIXServer.new(_1) }.map(&:accept)
heard = ['', ''].map(&:b)
start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
(1..).each do |n|
  left = start + n * 0.02 - Process.clock_gettime(Process::CLOCK_MONOTONIC)
  sleep left if left > 0
  sides.each_with_index do |s, i|
    loop { heard[1 - i] << s.read_nonblock(65_536) }
  rescue IO::WaitReadable
  end
  sides.each_with_index { |s, i| s.write((heard[i].slice!(0, BLOCK) || '').ljust(BLOCK, "\0")) }
end

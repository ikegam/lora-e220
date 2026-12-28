# Types lines into the shell of commands.sh and measures each answer.
# usage: ruby ask.rb HOST PORT ROUNDS
require 'socket'
require 'timeout'
host, port, rounds = ARGV
$stdout.sync = true
now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }
t = now[]
s = Timeout.timeout(40) { TCPSocket.new(host, port.to_i) }
puts "connect\t#{(now[] - t).round(2)}"
rounds.to_i.times do
  %w[date up load disk bat].each do |line|
    t = now[]
    s.puts line
    answer = Timeout.timeout(40) { s.gets }
    puts [line, (now[] - t).round(2), answer&.strip].join("\t")
    sleep 2
  end
end
s.puts 'exit'

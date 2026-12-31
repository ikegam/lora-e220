# client.rb HOST BYTES TIMES: TCP to the server and back from it. One line each: direction, bytes, s, kbit/s, ok.
require 'socket'; require 'digest'; require 'timeout'
host, n, times = ARGV[0], ARGV[1].to_i, ARGV[2].to_i
now = -> { Process.clock_gettime Process::CLOCK_MONOTONIC }
d = Random.new(1).bytes(n)
times.times do
  [[7000, 'up'], [7001, 'down']].each do |port, way|
    t = now[]
    ok = begin
      Timeout.timeout(30) do
        c = TCPSocket.new(host, port)
        way == 'up' ? (c.write d; c.close_write; c.read == "#{n} #{Digest::MD5.hexdigest d}") : (c.puts n; c.read == d)
      end
    rescue StandardError => e then e.class end
    s = now[] - t
    puts [way, n, s.round(2), (n * 8 / s / 1000).round(1), ok].join("\t")
  end
end

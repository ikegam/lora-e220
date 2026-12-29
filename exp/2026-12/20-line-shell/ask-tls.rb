# ask.rb through TLS with a shared key. usage: ruby ask-tls.rb HOST PORT KEYFILE ROUNDS
require 'open3'
require 'timeout'
host, port, key, rounds = ARGV
$stdout.sync = true
now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }
t = now[]
command = %w[openssl s_client -quiet -tls1_3 -groups X25519 -ciphersuites TLS_CHACHA20_POLY1305_SHA256 -connect] + ["#{host}:#{port}", '-psk', File.read(key).strip]
Open3.popen2(*command, err: File::NULL) do |to, from, _|
  first = true
  rounds.to_i.times do
    %w[date up load disk bat].each do |line|
      t = now[] unless first
      to.puts line
      to.flush
      answer = Timeout.timeout(90) { from.gets } or abort 'closed'
      puts [first ? "connect and #{line}" : line, (now[] - t).round(2), answer.strip].join("\t")
      first = false
      sleep 2
    end
  end
  to.puts 'exit'
end

# TCP with 600 random bytes from this PC to a second one (PEER, by ssh) over the radio, and its
# checksum back, with one adjustment of pipeattach off at a time on both sides.
# bin/ holds pipeattach 4f28309 with off.patch, built with OFF= (full), w (nowait),
# s (noshort), r (norepeat) and wsr (none).
require 'socket'; require 'timeout'; require 'digest'; require 'time'
$stdout.sync = true
ROUNDS = (ARGV[0] || 4).to_i
LIMIT = 45
S = ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=5', 'PEER']
UNIT = 'pipeattach@lora0'
conf = ->(dir) { "[Service]\nExecStart=\nExecStart=#{dir}/cur ${PORT} %i $OPTIONS\n" }
D = '/run/user/1000/systemd/user/pipeattach@lora0.service.d'
undo = "rm -f #{D}/90-test.conf; systemctl --user daemon-reload; systemctl --user restart #{UNIT}"
here = __dir__
system("mkdir -p #{D}"); File.write("#{D}/90-test.conf", conf[here]); system('systemctl --user daemon-reload')
IO.popen([*S, "mkdir -p #{D}; cat > #{D}/90-test.conf; systemctl --user daemon-reload; " \
  "systemd-run --user -q --unit=pa-undo --on-active=2700 sh -c '#{undo}'; " \
  "systemd-run --user -q --unit=pa-srv socat TCP-LISTEN:53317,reuseaddr,fork,range=10.220.0.0/24 SYSTEM:'sha256sum | cut -c1-16'"], 'w') { _1 << conf['$HOME/pa-test'] }
puts %w[at round variant ping_s connect_s total_s resent ok].join("\t")
begin
  ROUNDS.times do |round|
    %w[full full-mss128 nowait noshort norepeat none].shuffle(random: Random.new(round)).each do |v|
      bin = v.sub('-mss128', '')
      t = Thread.new { system(*S, "ln -sfn bin/#{bin} pa-test/cur; systemctl --user restart #{UNIT}") }
      system("ln -sfn bin/#{bin} #{here}/cur; systemctl --user restart #{UNIT}"); t.join
      sleep 2.5
      ping = `ping -c 1 -W 5 10.220.0.2`[/time=([\d.]+)/, 1]&.then { (_1.to_f / 1000).round(2) }
      sleep 1
      data = Random.bytes(600)
      begin
        s = Socket.new(:INET, :STREAM)
        s.setsockopt(Socket::IPPROTO_TCP, Socket::TCP_MAXSEG, 128) if v.end_with?('mss128')
        at = Time.now; now = -> { (Time.now - at).round(1) }
        connect = total = reply = nil
        begin
          Timeout.timeout(LIMIT) do
            s.connect(Addrinfo.tcp('10.220.0.2', 53317)); connect = now[]
            s.write(data); s.close_write; reply = s.read; total = now[]
          end
        rescue Timeout::Error, SystemCallError => e
          reply = e.class.name
        end
        resent = s.getsockopt(Socket::IPPROTO_TCP, 11).data.unpack1('@100L') rescue nil
        s.setsockopt(Socket::Option.linger(true, 0)) rescue nil
        ok = reply&.strip == Digest::SHA256.hexdigest(data)[0, 16]
        puts [at.strftime('%H:%M:%S'), round + 1, v, ping, connect, ok ? total : nil, resent, ok ? 'ok' : reply.to_s[0, 30]].map { _1.nil? ? '-' : _1 }.join("\t")
      ensure
        s&.close
      end
      sleep 2
    end
  end
ensure
  system(undo)
  system(*S, "systemctl --user stop pa-srv pa-undo.timer; #{undo}")
  puts 'end'
end

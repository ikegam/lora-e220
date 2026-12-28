#!/usr/bin/env ruby
# Shows the beacons that pipeattach@lora0 has logged, and new ones as they come:
# time heard, from, value, time sent, dBm. No port has to be open for this.
#   ruby heard.rb [SINCE]          e.g. "-10min"; default: from now on
#   systemd-inhibit --what=sleep:idle:handle-lid-switch ruby heard.rb | tee FILE.tsv
$stdout.sync = true
puts %w[heard from value sent rssi_dbm].join("\t")
IO.popen(['journalctl', '--user', '-u', 'pipeattach@lora0', '-f', '-o', 'short-unix', '--no-pager',
          *(ARGV[0] ? ['--since', ARGV[0], '-n', 'all'] : ['-n', '0'])]).each_line do |line|
  at, dbm, hex = line.match(/\A(\d+\.\d+) .*rx: \d+ bytes, (.+?),? ?(?:dBm, )?(\h{40,})\s*\z/)&.captures
  next unless hex
  # KISS: undo the two escapes; then C0 00, 4 bytes of flags, and IP.
  data = [hex].pack('H*').gsub("\xDB\xDC".b, "\xC0".b).gsub("\xDB\xDD".b, "\xDB".b)
  ip = data.byteslice(6..) or next
  next unless ip.getbyte(9) == 17 && ip.byteslice(22, 2) == [5009].pack('n')
  value, sent = ip.byteslice(28..).scan(/\d+/)
  show = ->(t) { Time.at(t.to_f).strftime('%m-%d %H:%M:%S') }
  puts [show[at], ip.byteslice(12, 4).unpack('C4').join('.'), value, show[sent], dbm].join("\t")
end

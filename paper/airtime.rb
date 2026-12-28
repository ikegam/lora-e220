# Time on air of the E220, for the figures: usage: ruby airtime.rb DATA_DIR
# Same formula as e220/src/radio.rs: datasheet formula, coding rate 4/5, 125 kHz.
dir = ARGV.fetch(0)
PREAMBLE = { 7 => 60, 9 => 35 }.freeze # symbols, worked out from the module's datasheet
def airtime(sf, bytes, hidden: 3, ldro: true)
  bits = 8 * (bytes + hidden) + 16 + 28 - 4 * sf
  symbols = PREAMBLE[sf] + 12.25 + (bits.fdiv(4 * (sf - (ldro ? 2 : 0)))).ceil * 5
  symbols * (1 << sf) / 125.0
end
median = ->(a) { a.sort.then { |s| (s[(s.size - 1) / 2] + s[s.size / 2]) / 2.0 } }

steps = File.readlines(File.join(dir, 'stairs.tsv')).reject { |l| l.start_with?('#') }.map { |l| l.split.map(&:to_f) }
File.open(File.join(dir, 'model.tsv'), 'w') do |f|
  f.puts '# sf, bytes, with LDRO (ms), without (ms); each with its best hidden bytes and fixed delay'
  [7, 9].each do |sf|
    measured = steps.select { |s| s[3] == sf }.flat_map { |a, b, t| (a.to_i..b.to_i).map { |n| [n, t] } }
    fits = [true, false].map do |ldro|
      (0..8).map do |hidden|
        gaps = measured.map { |n, t| t - airtime(sf, n, hidden:, ldro:) }
        delay = median.(gaps)
        [gaps.sum { |g| (g - delay).abs }, hidden, delay, ldro]
      end.min
    end
    fits.each { |e, h, d, l| warn format('SF%d LDRO %-5s hidden %d, fixed %.1f ms, mean error %.2f ms', sf, l, h, d, e / measured.size) }
    measured.each do |n, _|
      f.puts [sf, n, *fits.map { |_, hidden, delay, ldro| (airtime(sf, n, hidden:, ldro:) + delay).round(2) }].join("\t")
    end
    f.puts "\n"
  end
end

# What UDP adds to its data: KISS frame 3, flags and type 4, IP and UDP 28; the
# short form 9 (short.rs in pipeattach); L6 = 5 bytes + IPHC 2, UDP 7 (RFC 6282)
File.open(File.join(dir, 'overhead.tsv'), 'w') do |f|
  f.puts '# UDP data (bytes), KISS (ms), short form (ms), L6 (ms), at SF9'
  (0..150).each { |n| f.puts [n, airtime(9, n + 35).round(1), airtime(9, n + 9).round(1), airtime(9, n + 14).round(1)].join("\t") }
end

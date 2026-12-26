# Does a Strict Mode dongle wait for a free channel? A busy dongle sends a long packet, the sender starts during it,
# and a third dongle listens. Status registers A1 (timeout flag) and A2 (postponed count) are read from the sender.
# usage: ruby measure/carrier_sense.rb SENDER_PORT BUSY_PORT WITNESS_PORT [TRIALS]   (normal mode; sender in Strict Mode;
#        stop e220 home first, the witness port must be free)
require_relative '../lib/e220'
sp, bp, wp, trials = ARGV
s, b, w = [sp, bp, wp].map { |p| E220.open(p, E220::NORMAL_BAUD) }
sleep 0.3
# A dongle that is waiting to send may answer late, so keep asking for a while.
state = lambda do
  t0 = E220.now
  loop do
    s.clear
    s.write(E220.unhex('ffffc1a102'))
    r = s.read(9, 0.4)                  # size, FF FF C1 A1 02, A1, A2, checksum
    i = r.index("\xC1\xA1\x02".b)
    late = E220.now - t0
    if i && r.bytesize >= i + 5
      puts format('  (status answered after %.1f s)', late) if late > 0.4
      break [r.getbyte(i + 3), r.getbyte(i + 4)]
    end
    abort 'no status reply for 7 s (Strict Mode on?)' if late > 7
  end
end
[['free', nil], ['busy', 0.15]].each do |name, wait|
  puts name
  Integer(trials || '5').times do
    s.write(E220.unhex('fffff0a1')) # clear the flags
    sleep 0.1
    _, n0 = state.call
    long = E220.random(190)
    short = E220.random(20)
    w.clear
    t0 = E220.now
    if wait
      b.send_to(0xFFFF, 0, long)
      sleep wait
    end
    t = E220.now
    s.send_to(0xFFFF, 0, short)
    buf = ''.b
    seen = {}
    while E220.now - t0 < 1.8
      buf << w.read_now
      { long: long, short: short }.each { |k, d| seen[k] ||= E220.now if buf.include?(d) }
      sleep 0.001
    end
    flags, n1 = state.call
    arrived = seen[:short] ? "arrived #{((seen[:short] - t) * 1000).round} ms after write" : 'LOST'
    puts "  short #{arrived}; long #{wait ? (seen[:long] ? "ok at #{((seen[:long] - t0) * 1000).round} ms" : 'LOST') : '-'};" \
         " postponed #{(n1 - n0) % 256}; timeout flag #{flags[2]}, overflow #{flags[1]}"
  end
end

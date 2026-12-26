# Find start offsets where jammer and victim really overlap, and whether the victim packet survives.
# usage: measure/overlap.rb TX_PORT RX_PORT RX_ADDR JAM_PORT [DELAYS_MS,comma] [TRIALS]
# Jammer writes 197 bytes at t=0, victim writes 50 bytes at t=delay. The receiver logs packets and polls ambient RSSI.
# Verdict per trial:
#   OVERLAP-OK    victim arrived on time and the jammer was not delayed
#   OVERLAP-LOST  victim never arrived and nothing was on air after the jammer's normal end
#   JAM-WAITED    victim arrived on time, jammer finished late or not at all in the window
#   TX-WAITED     signal seen after the jammer's normal end (the victim, sent late)
#   UNCLEAR       anything else
require_relative '../lib/e220'

$stdout.sync = true
tx_port, rx_port, jam_port = ARGV.fetch(0), ARGV.fetch(1), ARGV.fetch(3)
DST = Integer(ARGV.fetch(2), 10)
DELAYS = (ARGV[4] || '6,10,12,14,18').split(',').map { |x| Integer(x, 10) }
TRIALS = Integer(ARGV[5] || '4', 10)
POLL = E220.unhex('c0c1c2c30001')
REPLY = /\xc1\x00\x01(.)/mn
# at: body arrival (s), rssi: of the body, last: last loud time (s), peak: dBm
Seen = Struct.new(:at, :rssi, :last, :peak)

# Polling RSSI while a packet is arriving loses the packet, so polling starts at 400 ms,
# after an on-time victim is in. A late victim is seen as RSSI after the jammer's end.
def watch(rx, t0, duration, body)
  buf = ''.b
  arrivals = [] # [total bytes, time]
  next_poll = 0.4
  while (now = E220.now - t0) < duration
    if now >= next_poll
      rx.write(POLL)
      next_poll = now + 0.1
    end
    data = rx.read_now
    unless data.empty?
      buf << data
      arrivals << [buf.bytesize, now]
    end
    sleep 0.002
  end
  analyze(buf, arrivals, body)
end

def analyze(buf, arrivals, body)
  time_of = ->(count) { arrivals.find { |total, _| total >= count }[1] }
  seen = Seen.new
  packet = 0...0
  start = body && buf.index(body)
  if start && buf.bytesize > start + body.bytesize
    stop = start + body.bytesize + 1 # the RSSI byte follows the body
    packet = start...stop
    seen.at = time_of.(stop)
    seen.rssi = E220.dbm(buf.getbyte(stop - 1))
  end
  replies = 0
  pos = 0
  while (m = REPLY.match(buf, pos))
    pos = m.end(0)
    next if packet.cover?(m.begin(0))
    replies += 1
    level = E220.dbm(m[1].getbyte(0))
    next unless level > -80
    seen.last = time_of.(pos)
    seen.peak = [seen.peak || -999, level].max
  end
  abort "only #{replies} RSSI replies: measurement invalid" if replies < 10
  seen
end

def go(tx, rx, jam, i, delay, jamming: true)
  rx.clear
  t0 = E220.now
  jam.send_to(0x99, 0, E220.random(197)) if jamming
  if delay
    body = E220.bytes(i) + E220.random(49).tr("\xc1".b, "\xc2".b)
    nil while E220.now - t0 < delay / 1000.0 # busy wait: sleep is not exact enough
    tx.send_to(DST, 0, body)
  end
  seen = watch(rx, t0, 2.6, body)
  sleep 0.3
  seen
end

def verdict(seen, delay, jam_end)
  late = seen.last && seen.last - jam_end
  normal_end = late && late.abs < 0.1
  if seen.at && seen.at - delay / 1000.0 < 0.35
    normal_end ? 'OVERLAP-OK' : 'JAM-WAITED'
  elsif normal_end then 'OVERLAP-LOST'
  elsif late && late >= 0.1 && late < 0.4 then 'TX-WAITED'
  else 'UNCLEAR'
  end
end

def ms(seconds) = seconds ? (seconds * 1000).round : '-'

E220.open(tx_port, E220::NORMAL_BAUD) do |tx|
  E220.open(rx_port, E220::NORMAL_BAUD) do |rx|
    E220.open(jam_port, E220::NORMAL_BAUD) do |jam|
      sleep 0.3
      ref = Array.new(3) { go(tx, rx, jam, 0, nil) }
      jam_end = E220.median(ref.filter_map(&:last))
      puts "jam only: end #{ms(jam_end)} ms, peak #{ref[0].peak || 'None'} dBm"
      control = Array.new(4) { |i| go(tx, rx, jam, i, 14, jamming: false) }
      puts "control, no jammer: #{control.count(&:at)}/4 arrived, rssi #{control[0].rssi || 'None'}"
      DELAYS.each do |delay|
        out = Array.new(TRIALS) do |i|
          seen = go(tx, rx, jam, i, delay)
          "#{verdict(seen, delay, jam_end)}(at #{ms(seen.at)}, rssi #{seen.rssi || 'None'}, end #{ms(seen.last)})"
        end
        puts "delay #{delay}ms: #{out.join(' ')}"
      end
    end
  end
end

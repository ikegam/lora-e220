# Two-way link test between two E220s in normal mode (DIP ON/ON).
# usage: measure/link_test.rb PORT_A ADDR_A PORT_B ADDR_B [COUNT] [SIZE]
# Reports delivery, latency (UART in -> UART out) and RSSI.
require_relative '../lib/e220'

$stdout.sync = true
port_a, port_b = ARGV.fetch(0), ARGV.fetch(2)
addr_a, addr_b = Integer(ARGV.fetch(1), 10), Integer(ARGV.fetch(3), 10)
COUNT = Integer(ARGV[4] || '10', 10)
SIZE = Integer(ARGV[5] || '20', 10)
CH = 0
TIMEOUT = 3

def noise(s)
  r = s.ask(E220.unhex('c0c1c2c30002'), 5, TIMEOUT)
  r.bytesize == 5 && r.getbyte(0) == 0xC1 ? E220.dbm(r.getbyte(3)) : 'None'
end

def run(tx, rx, dst, name)
  lat, rssi = [], []
  COUNT.times do |i|
    body = E220.bytes(i) + E220.random(SIZE - 1)
    rx.clear
    t = E220.now
    tx.send_to(dst, CH, body)
    tx.drain
    r = rx.read(SIZE + 1, TIMEOUT)
    dt = E220.now - t
    if r.bytesize == SIZE + 1 && r.start_with?(body)
      lat << dt * 1000
      rssi << E220.dbm(r.getbyte(-1))
    else
      puts "  ##{i}: got #{r.bytesize} bytes #{E220.hex(r)}"
    end
    sleep 0.15
  end
  stats = format('latency median %.0f ms, RSSI median %s dBm', E220.median(lat), E220.median(rssi)) if lat.any?
  puts "#{name}: #{lat.size}/#{COUNT} #{stats}"
end

E220.open(port_a, E220::NORMAL_BAUD) do |a|
  E220.open(port_b, E220::NORMAL_BAUD) do |b|
    sleep 0.2
    puts "ambient noise dBm: #{noise(a)} #{noise(b)}"
    run(a, b, addr_b, "#{addr_a}->#{addr_b}")
    run(b, a, addr_a, "#{addr_b}->#{addr_a}")
  end
end

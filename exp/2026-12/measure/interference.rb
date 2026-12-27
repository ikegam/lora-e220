# Same-channel interference and channel-offset tests. All dongles in normal mode (DIP ON/ON).
# usage: measure/interference.rb jam|offset TX_PORT RX_PORT RX_ADDR [JAM_PORT]
# jam: jammer (other SF) sends 197 bytes; victim sends 50 bytes alone / at the same instant / 200 ms later.
require_relative '../lib/e220'

$stdout.sync = true
mode, tx_port, rx_port = ARGV.fetch(0), ARGV.fetch(1), ARGV.fetch(2)
DST = Integer(ARGV.fetch(3), 10)
Result = Struct.new(:ok, :ms, :rssi)

def trial(tx, rx, i, ch: 0, jam: nil, delay: 0, wait: 1.0)
  body = E220.bytes(i) + E220.random(49)
  rx.clear
  jam&.send_to(0x99, 0, E220.random(197)) # address 0x99: nobody listens
  sleep delay if delay > 0
  t = E220.now
  tx.send_to(DST, ch, body)
  buf = rx.read(51, wait)
  ms = (E220.now - t) * 1000
  full = buf.bytesize == 51
  Result.new(full && buf.start_with?(body), ms, full ? E220.dbm(buf.getbyte(-1)) : nil)
end

def show(name, results)
  good = results.select(&:ok)
  line = "#{name}: #{good.size}/#{results.size}"
  if good.any?
    ms = good.map(&:ms)
    line += format('  ms min/med/max %.0f/%.0f/%.0f', ms.min, E220.median(ms), ms.max)
    line += "  RSSI #{E220.median(good.map(&:rssi))}"
  end
  puts line
end

def series(count)
  Array.new(count) do |i|
    result = yield i
    sleep 0.15
    result
  end
end

def offset_test(tx, rx)
  [0, 1, 2, 3, 5, 10].each do |ch|
    show("TX CH#{ch}, RX CH0", series(8) { |i| trial(tx, rx, i, ch: ch) })
  end
end

def jam_test(tx, rx, jam)
  show('no jammer   ', series(10) { |i| trial(tx, rx, i) })
  { 'same instant' => 0, '200 ms later' => 0.2 }.each do |name, delay|
    results = Array.new(10) do |i|
      t = E220.now
      result = trial(tx, rx, i, jam: jam, delay: delay, wait: 2.2)
      sleep [0, 2.6 - (E220.now - t)].max
      result
    end
    show(name, results)
  end
end

E220.open(tx_port, E220::NORMAL_BAUD) do |tx|
  E220.open(rx_port, E220::NORMAL_BAUD) do |rx|
    sleep 0.3
    if mode == 'offset'
      offset_test(tx, rx)
    else
      E220.open(ARGV.fetch(4), E220::NORMAL_BAUD) do |jam|
        sleep 0.3
        jam_test(tx, rx, jam)
      end
    end
  end
end

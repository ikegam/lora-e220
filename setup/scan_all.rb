# Back up each E220 as it is plugged in (config mode). Read-only.
# Stops after 4 attachments or 30 min (units 1-2 already done).
require 'json'
require_relative '../lib/e220'

$stdout.sync = true

# USB position and device number: changes every time a dongle is plugged in.
def key(port)
  dir = File.realpath("/sys/class/tty/#{File.basename(port)}/device")
  dir = File.dirname(dir) until dir == '/' || File.exist?("#{dir}/devnum")
  [File.basename(dir), File.read("#{dir}/devnum").strip]
end

read = E220.unhex('c10008')
seen = { 'done1' => 1, 'done2' => 2 }
limit = E220.now + 1800
while E220.now < limit && seen.size < 4
  E220.ports.each do |port|
    begin
      k = key(port)
      next if seen.key?(k)
      regs = version = nil
      E220.open(port, E220::CONFIG_BAUD) do |s|
        sleep 0.2
        regs = s.ask(read, 11, 0.7)
        version = s.ask(E220.unhex('c10801'), 4, 0.7) if regs.bytesize == 11 && regs.start_with?(read)
      end
      next unless version
    rescue SystemCallError, IOError
      next
    end
    n = seen.size + 1
    seen[k] = { order: n, usb: k, port: port, registers: E220.hex(regs[3..]), version_reply: E220.hex(version) }
    json = JSON.generate(seen[k])
    File.write(File.join(__dir__, "../backup", Time.now.strftime("scan-%Y%m%d-%H%M%S-#{n}.json")), json)
    puts json
  end
  sleep 2
end
puts "DONE #{seen.size}"

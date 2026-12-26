# Wait for an E220 in config mode on any ttyUSB port, then save its registers. Never writes settings.
require 'json'
require_relative '../lib/e220'

$stdout.sync = true
read = E220.unhex('c10008')
limit = E220.now + 600
while E220.now < limit
  E220.ports.each do |port|
    begin
      r = E220.open(port, E220::CONFIG_BAUD) do |s|
        sleep 0.1
        s.ask(read, 11, 0.7)
      end
    rescue SystemCallError, IOError => e
      puts "#{port} #{e.message}"
      next
    end
    if r.bytesize == 11 && r.start_with?(read)
      file = File.join(__dir__, '../backup', Time.now.strftime('regs-%Y%m%d-%H%M%S.json'))
      File.write(file, JSON.generate({ port: port, registers: E220.hex(r[3..]) }))
      puts "FOUND #{port} #{E220.hex(r)} saved #{file}"
      exit
    end
    puts "unexpected #{port} #{E220.hex(r)}" unless r.empty?
  end
  sleep 3
end
puts 'TIMEOUT: no module in config mode'
exit 1

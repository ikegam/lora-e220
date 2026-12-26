# List address and settings of every connected E220 in config mode. Read-only.
require_relative '../lib/e220'

read = E220.unhex('c10006')
E220.ports.each do |port|
  E220.open(port, E220::CONFIG_BAUD) do |s|
    sleep 0.2
    r = s.ask(read, 9, 1)
    if r.bytesize == 9 && r.start_with?(read)
      puts "#{port} address=#{r.getbyte(3) * 256 + r.getbyte(4)} regs=#{E220.hex(r[3..])}"
    else
      puts "#{port} no config reply (#{E220.hex(r)})"
    end
  end
end

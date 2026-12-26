# Does DTR/RTS drive M0/M1? With DIP OFF/OFF, config replies should vanish when a wired line goes low. Read-only.
# usage: ruby measure/probe_lines.rb   (exp/00)
require_relative '../lib/e220'

def flag(value) = value ? 'True' : 'False'

E220.ports.each do |port|
  E220.open(port, E220::CONFIG_BAUD) do |s|
    [false, true].product([false, true]) do |dtr, rts|
      s.set_lines(dtr: dtr, rts: rts)
      sleep 0.3
      r = s.ask(E220.unhex('c10006'), 9, 0.6)
      reply = r.empty? ? '-' : E220.hex(r)
      inputs = %i[cts dsr cd ri].map { |name| "#{name.upcase}=#{flag(s.line?(name))}" }.join(' ')
      puts format('%s DTR=%-5s RTS=%-5s reply=%-28s %s', port, flag(dtr), flag(rts), reply, inputs)
    end
  end
end

# Counts what comes and answers with the count and an MD5 (port 7000), or sends that many bytes (port 7001).
require 'socket'; require 'digest'
Thread.report_on_exception = false
a = Thread.new { s = TCPServer.new('::', 7000); loop { c = s.accept; Thread.new { d = c.read; c.write "#{d.size} #{Digest::MD5.hexdigest d}"; c.close } } }
s = TCPServer.new('::', 7001); loop { c = s.accept; Thread.new { n = c.gets.to_i; c.write Random.new(1).bytes(n); c.close } }

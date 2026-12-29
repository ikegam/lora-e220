require 'socket'; require 'digest'
s=TCPServer.new('10.9.0.1',5000); loop{c=s.accept; Thread.new{ (c.write(Digest::SHA256.digest(c.read)[0,8]); c.close) rescue nil}}

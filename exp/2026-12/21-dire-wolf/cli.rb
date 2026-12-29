require 'socket'; require 'timeout'; require 'digest'
id,baud,runs,size,limit=ARGV
runs.to_i.times{|r| d=Random.bytes(size.to_i); t=Time.now; c=nil; res=nil; re='-'
 begin Timeout.timeout(limit.to_i){ s=TCPSocket.new('10.9.0.1',5000); c=(Time.now-t).round(1); s.write d; s.close_write; a=s.read
  re=s.getsockopt(6,11).data.unpack('C8L*')[31] rescue '-'; res= a==Digest::SHA256.digest(d)[0,8] ? 'ok' : 'bad'}
 rescue => e then res=e.class end
 puts [id,baud,r+1,c||'-',(Time.now-t).round(1),re,res].join("\t"); $stdout.flush; sleep 3}

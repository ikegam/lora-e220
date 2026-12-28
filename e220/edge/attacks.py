from harness import *
def udp(n,port=5683,host='10.220.0.1',fam=socket.AF_INET):
    s=socket.socket(fam,socket.SOCK_DGRAM); s.connect((host,port)); s.settimeout(2.5); return s
def t_listen():
    a=Air(); p=net(a)            # nobody answers
    s=udp(0); s.send(b'x'*500); u=l2('ping 1 5 1000'); pp=subprocess.Popen('ping -c 9 -i 0.5 10.220.0.1; ping -c 3 -s 400 10.220.0.1',shell=True,stdout=subprocess.DEVNULL)
    time.sleep(3.9); L=l2('listen'); t=time.time()+.05
    for k in range(3): a.give(lr(1,1,2,k),1+k); a.give(b'LBS\x05\x50\x01',2+k)
    time.sleep(11); b=a.since(t); say(not b,f'transmissions while listening: {[(round(e[0]-t,2),e[2][:6]) for e in b]}'); p.kill()
def t_listen6():
    a=Air(friendly); p=net(a); sh('ping -c1 -W3 10.220.0.1')
    s=udp(0,host='fd0a:dc00:e220::ff:fe00:1',fam=socket.AF_INET6); s.send(b'y'*1000); time.sleep(.6); L=l2('listen'); t=time.time()+.05
    time.sleep(8); b=a.since(t); say(not b,f'pieces after listen began: {len(b)}'); p.kill()
def t_flood():
    a=Air(); p=net(a); a.give(lr(1,1,2,1)); time.sleep(.5); n0=len(a.since(0,b'LR'))
    f=l2('watch'); f.setblocking(False); stop=time.time()+5
    def fl():
        while time.time()<stop:
            try: f.send(b'x'*65536)
            except BlockingIOError: pass
            except OSError: return
    [threading.Thread(target=fl,daemon=True).start() for _ in range(2)]
    time.sleep(.5); t=time.time(); a.give(lr(1,1,2,2)); time.sleep(3.5); r=a.since(t,b'LR'); say(n0==1 and r and r[0][0]-t<.5,f'pong during a flood after {round(r[0][0]-t,2) if r else None} s'); p.kill()
def t_many():
    a=Air(); resource.setrlimit(resource.RLIMIT_NOFILE,(256,4096)); p=net(a); resource.setrlimit(resource.RLIMIT_NOFILE,(4096,4096))
    c=[]
    for i in range(600):
        s=socket.socket(socket.AF_UNIX); s.settimeout(.2)
        try: s.connect(D+'/l2'); c.append(s)
        except OSError: break
    c0=cpu(p); t=time.time(); time.sleep(3); c1=cpu(p)-c0; a.give(lr(1,1,2,2)); time.sleep(1)
    say(p.poll() is None and c1<.6,f'{len(c)} idle connections: CPU {c1/3*100:.0f}%'); say(bool(a.since(t,b'LR')),'pong with these'); [s.close() for s in c]; time.sleep(.5)
    s=l2('nonsense'); s.settimeout(2);
    try: r=s.recv(99)
    except OSError as e: r=e
    say(r==b'error bad request\n',f'new request afterwards: {r}'); p.kill()
def t_starve():
    a=Air(); p=net(a); k=[l2(f'ping {n} 60 1000') for n in(1,3,4,5)]; b=l2('beacon 9 2000 1'); time.sleep(1); t=time.time()
    s=udp(0,port=5000)
    def feed():
        while time.time()<t+22:
            try: s.send(b'hello')
            except OSError: pass
            time.sleep(1)
    feed(); n=len(a.since(t,b'LI'))+len(a.since(t,b'LC')); v=len([e for e in a.since(t) if e[2][:1]==b'V']); g=len(a.since(t,b'LR'))
    say(n>=3 and v>=3,f'22 s with 4 lorapings to absent stations: IP {n}, beacons {v}, pings {g}'); p.kill()
class Coap:
    def __init__(s): s.gets=0; s.val=b'one'; s.obs=0
    def __call__(s,a,to,d):
        friendly(a,to,d)
        if d[:2]!=b'LC' : return
        body=d[4:-2]; form=d[3]; ports=body[:2] if form&1 else b''; c=body[len(ports):]
        if len(c)<4 or c[1]==0: return
        code=c[1]; tkl=c[0]&15; tok=c[4:4+tkl]
        if code==1: s.gets+=1; rep=bytes([0x60|tkl,0x45])+c[2:4]+tok+b'\xff'+s.val
        else: s.val=b'two'; rep=bytes([0x60|tkl,0x44])+c[2:4]+tok
        r=b'LC\x01'+(bytes([2])+ports if ports else b'\0')+rep; a.give(r+crc(r),.35)
def t_cache():
    c=Coap(); a=Air(c); p=net(a); s=udp(0); i=[10]
    def q(code,opts=b'\xb6status',body=b''):
        i[0]+=1; s.send(bytes([0x41,code])+struct.pack('>H',i[0])+b'T'+opts+(b'\xff'+body if body else b''))
        try: return s.recv(200)
        except OSError as e: return repr(e).encode()
    r=[q(1)[-3:],q(1)[-3:]]; n=c.gets; w=q(3,body=b'two')[:2]; r.append(q(1)[-3:]); say(r==[b'one',b'one',b'two'] and n==1,f'GET GET PUT GET: {r}, asked {c.gets}')
    q(1,b'\x60\x56status'); n=c.gets; q(1,b'\x60\x56status'); say(c.gets==n+1,f'GET with Observe reaches the station each time: {c.gets-n}'); p.kill()
def t_size():
    a=Air(friendly); p=net(a); sh('ping -c1 -W3 10.220.0.1'); n=len(a.tx)
    for host,fam,size in(('10.220.0.1',socket.AF_INET,542),('10.220.0.1',socket.AF_INET,1000),('10.220.0.1',socket.AF_INET,3000),('fd0a:dc00:e220::ff:fe00:1',socket.AF_INET6,1232),('fd0a:dc00:e220::ff:fe00:1',socket.AF_INET6,1300),('fd0a:dc00:e220::ff:fe00:1',socket.AF_INET6,1400),('fd0a:dc00:e220::ff:fe00:1',socket.AF_INET6,3000)):
        s=udp(0,host=host,fam=fam); t=time.time(); e=''
        try: s.send(b'z'*size); s.recv(9)
        except OSError as x: e=type(x).__name__+' '+str(x)
        dt=time.time()-t; time.sleep(0.2); k=len(a.since(t)); fits=size in(542,1232)
        say((k>0)==fits and (fits or dt<1),f'{"v6" if fam==socket.AF_INET6 else "v4"} UDP {size}: {k} on air, {e} after {dt:.1f} s'); time.sleep(7 if size==1232 else 2 if fits else 0)
    p.kill()
def t_fuzz():
    a=Air(); p=net(a); random.seed(7); ok=[lr(1,1,2,5),lr(2,1,2,5),lr(4,1,2,5),b'LBE\x05\x01'+bytes(40),b'V\x96\x80\xce\0\0']
    for k in range(2500):
        r=random.random()
        if r<.3: d=os.urandom(random.randrange(0,199))
        elif r<.6:
            d=bytearray(random.choice(ok)); d[random.randrange(len(d))]=random.randrange(256); d=bytes(d[:random.randrange(1,len(d)+1)])
        else:
            h=random.choice([b'LI\x01',b'LC\x01',b'L6\x01',b'LR\x13\x01\x02',b'LR\x11\x01\x02']); d=h+os.urandom(random.randrange(0,120)); d+=crc(d)
        if random.random()<.1: a.raw(d[:80]); time.sleep(.002)
        else: a.raw(fr(b'\0\2'+d[:196]+b'\xc8'))
        if k%40==0: time.sleep(.12)
        if p.poll() is not None: break
    time.sleep(14); t=time.time(); a.give(lr(1,1,2,77)); time.sleep(2); r=[e for e in a.since(t,b'LR') if e[2][5:7]==b'\0\x4d']
    say(p.poll() is None and bool(r),f'after {k+1} broken packets: running {p.poll() is None}, answers {bool(r)}'); p.kill()
def t_spoof():
    a=Air(); p=net(a); t=time.time(); w=l2('watch')
    for i,f in enumerate((0,255,2)): a.give(lr(1,f,2,i),i*1.0)
    time.sleep(4); b=a.since(t,b'LR'); say(not b,f'answers to pings from 0, 255 and our own number: {[e[2][4] for e in b]}')
    t=time.time();
    for i,f in enumerate((0,255)): a.give(b'LBS\x02\x50'+bytes([f]),i*1.0)
    time.sleep(4); b=a.since(t,b'LB'); say(not b,f'throughput answers to 0 and 255: {len(b)}'); p.kill()
def t_mute():
    a=Air(); p=net(a); a.mute=True; b=l2('beacon 9 1000 1'); time.sleep(6); v=[e for e in a.tx if e[2][:1]==b'V']; say(len(v)>=3,f'modem that never tells its status: {len(v)} beacons in 6 s'); a.mute=False
    b.close(); a.peer=lambda a,to,d: d[:1]==b'V' and setattr(a,'flags',4); t=time.time(); b=l2('beacon 9 1000 50'); b.settimeout(1); time.sleep(5); r=b.recv(4000).decode().split('\n'); say(bool(r[0]) and not any(x.startswith('sent') for x in r),f'channel always busy: {r[:3]}'); b.close()
    a.peer=None; a.flags=0; t=time.time(); a.give(lr(1,1,2,9)); time.sleep(1.5); say(bool(a.since(t,b'LR')),'answers a ping afterwards'); p.kill()
def t_restart():
    a=Air(); p=net(a); p.kill(); p.wait(); say(os.path.exists(D+'/l2'),'socket left by a killed one'); p=net(a); time.sleep(.5); q=subprocess.run([E,'net',a.p,'--address','2','--l2',D+'/l2'],capture_output=True,text=True,timeout=5); say(q.returncode!=0 and os.path.exists(D+'/l2'),f'second one: {q.stderr.strip()[:90]}')
    t=time.time(); a.give(lr(1,1,2,9)); time.sleep(1); say(p.poll() is None and bool(a.since(t,b'LR')),'the first still answers'); p.terminate(); p.wait(); say(not os.path.exists(D+'/l2'),'socket removed at the end')
def t_burst():
    a=Air(friendly); p=net(a); t=time.time(); c=cpu(p); r=sh('ping -f -c 300 -W 6 10.220.0.1 | tail -3; ping -c 3 -i .2 -W 6 10.220.0.9 | tail -2'); n=len(a.since(t)); time.sleep(3); say(n<40,f'ping -f 300: {n} on air, CPU {cpu(p)-c:.1f} s; '+r.stdout.split('\n')[0]); p.kill()
def t_ipflood():
    a=Air(friendly); p=net(a); sh('ping -c1 -W3 10.220.0.1'); b=l2('beacon 9 2000 1'); k=l2('ping 1 60 3000'); t=time.time(); s=udp(0,port=5000)
    while time.time()<t+22:
        try: s.send(b'x'*400)
        except OSError: pass
        time.sleep(.02)
    v=len([e for e in a.since(t) if e[2][:1]==b'V']); g=len(a.since(t,b'LR')); n=len(a.since(t,b'LI')); say(v>=3 and g>=3 and n>=6,f'UDP flood for 22 s: beacons {v}, pings {g}, IP pieces {n}')
    q=[e[2][:5] for e in a.since(t)]; bad=[i for i in range(1,len(q)) if q[i-1][:2]==b'LI' and not q[i-1][4]&128 and q[i][:2]!=b'LI']; say(not bad,f'nothing of ours between the pieces of one packet: {len(bad)}'); p.kill()
def t_unplug():
    a=Air(); p=net(a); b=l2('beacon 9 1000 1'); time.sleep(1.2); a.run=False; time.sleep(.1); os.close(a.s); os.close(a.m); t=time.time()
    try: p.wait(4)
    except subprocess.TimeoutExpired: pass
    say(p.poll() not in(None,0),f'modem pulled out while sending: ended with {p.poll()} after {time.time()-t:.1f} s'); say(not os.path.exists(D+'/l2'),'socket removed')
def t_pair():
    import signal
    A=Air(); B=type('x',(),{})(); m,sl=pty.openpty();
    def ab(a,to,d):
        if to in(1,65535): two.give(d,.05+len(d)*.0065)
    def ba(a,to,d):
        if to in(2,65535): A.give(d,.05+len(d)*.0065)
    old=D; A.peer=ab; globals()['D']; import harness as h; h.D=old+'/b'; os.makedirs(h.D,exist_ok=True); two=Air(ba); h.D=old
    p=net(A); c='''ip link set lo up; ip tuntap add lora0 mode tun; ip addr add 10.220.0.1/24 dev lora0; ip -6 addr add fd0a:dc00:e220::ff:fe00:1/64 dev lora0 nodad; ip link set lora0 up; ip route change 10.220.0.0/24 dev lora0 mtu 570 src 10.220.0.1; %s net %s --address 1 --l2 %s/b/l2 > %s/b/net.log 2>&1 & sleep .3; exec python3 -c "
import socket,threading
def serve(f,h):
    s=socket.create_server((h,5000),family=f)
    while True:
        c,_=s.accept(); n=b''
        while len(n)<3000:
            r=c.recv(4000)
            if not r: break
            n+=r
        import hashlib; c.sendall(hashlib.md5(n).digest()); c.close()
threading.Thread(target=serve,args=(socket.AF_INET,'0.0.0.0')).start(); serve(socket.AF_INET6,'fd0a:dc00:e220::ff:fe00:1')"''' % (E,two.p,old,old)
    q=subprocess.Popen(['unshare','-n','bash','-c',c]); time.sleep(1.2); import hashlib; d=random.randbytes(3000)
    six=NAME=='pair6'; t=time.time(); s=socket.socket(socket.AF_INET6 if six else socket.AF_INET); s.settimeout(45)
    try: s.connect(('fd0a:dc00:e220::ff:fe00:1' if six else '10.220.0.1',5000)); s.sendall(d); r=s.recv(16)
    except OSError as e: r=e
    say(r==hashlib.md5(d).digest(),f'3000 bytes over TCP: {"same" if r==hashlib.md5(d).digest() else r} after {time.time()-t:.0f} s, {len(A.tx)}+{len(two.tx)} packets'); q.kill(); p.kill()
t_pair6=t_pair
globals()['t_'+NAME]()
os._exit(0)

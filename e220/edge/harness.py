import os,pty,tty,select,time,sys,threading,subprocess,socket,struct,random,resource
E=sys.argv[1]; NAME=sys.argv[2]; D=sys.argv[3]+'/'+NAME; os.makedirs(D,exist_ok=True)
x=lambda b:__import__('functools').reduce(lambda a,c:a^c,b,0)
fr=lambda b:bytes([len(b)+1])+b+bytes([x(bytes([len(b)+1])+b)])
def crc(d):
    c=0xffff
    for b in d:
        c^=b<<8
        for _ in range(8): c=(c<<1^0x1021 if c&0x8000 else c<<1)&0xffff
    return struct.pack('>H',c)
def lr(kind,fro,to,seq,count=0xCA02,rssi=200):
    b=b'LR'+bytes([0x10|kind,fro,to])+struct.pack('>HIBH',seq,int(time.time()),rssi if kind!=1 else 0,count); return b+crc(b)
class Air:
    def __init__(s,peer=None):
        s.m,s.s=pty.openpty(); tty.setraw(s.s); os.set_blocking(s.m,False); s.p=D+'/modem'
        if os.path.lexists(s.p): os.unlink(s.p)
        os.symlink(os.ttyname(s.s),s.p); s.tx=[]; s.peer=peer; s.flags=0; s.mute=False; s.q=[]; s.t0=time.time(); s.run=True
        threading.Thread(target=s.loop,daemon=True).start()
    def give(s,data,delay=0,rssi=200): s.q.append((time.time()+delay,b'\0\2\0'[:2]+data+bytes([rssi])))
    def raw(s,b):
        try: os.write(s.m,b)
        except BlockingIOError: pass
    def loop(s):
        while s.run:
            r,_,_=select.select([s.m],[],[],0.005); now=time.time()
            for e in [e for e in s.q if e[0]<=now]: s.q.remove(e); s.raw(fr(e[1]))
            if not r: continue
            try: d=os.read(s.m,1024)
            except OSError: continue
            if d[:3]==b'\xff\xff\xc1':
                if not s.mute: s.raw(fr(d+bytes([0,s.flags,0,146,199])[:d[4]]))
                continue
            if d[:3]==b'\xff\xff\xf0':
                s.flags=0
                if not s.mute: s.raw(fr(d+b'\0'))
                continue
            data=d[3:]; s.tx.append((now,d[0]<<8|d[1],data))
            if s.peer: s.peer(s,d[0]<<8|d[1],data)
    def since(s,t,kind=None): return [e for e in s.tx if e[0]>=t and (kind is None or e[2][:2]==kind)]
def friendly(a,to,d,station=1):
    "answers pings of ours, and CoAP over LC"
    if d[:2]==b'LR' and d[2]&15==1 and d[4] in(station,255): a.give(lr(2,station,2,struct.unpack('>H',d[5:7])[0]),.35)
def sh(c): return subprocess.run(c,shell=True,capture_output=True,text=True)
def net(a,extra=()):
    sh('ip link set lo up; ip tuntap add lora0 mode tun; ip addr add 10.220.0.2/24 dev lora0; ip -6 addr add fd0a:dc00:e220::ff:fe00:2/64 dev lora0 nodad; ip link set lora0 up; ip route change 10.220.0.0/24 dev lora0 mtu 570 src 10.220.0.2')
    p=subprocess.Popen([E,'net',a.p,'--address','2','--l2',D+'/l2',*extra],stdout=open(D+'/net.log','a'),stderr=subprocess.STDOUT)
    for _ in range(100):
        if os.path.exists(D+'/l2'): break
        time.sleep(.05)
    time.sleep(.3); return p
def l2(req):
    s=socket.socket(socket.AF_UNIX); s.connect(D+'/l2'); s.sendall(req.encode()+b'\n'); return s
def cpu(p):
    f=open(f'/proc/{p.pid}/stat').read().rsplit(')',1)[1].split(); return (int(f[11])+int(f[12]))/100
def say(ok,what): print(f'{"ok  " if ok else "BAD "} {NAME}: {what}',flush=True)

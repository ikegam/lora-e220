"""Same-channel interference and channel-offset tests. All dongles in normal mode (DIP ON/ON).
usage: interference.py jam|offset TX_PORT RX_PORT RX_ADDR [JAM_PORT]
jam: jammer (other SF) sends 197 bytes; victim sends 50 bytes alone / at the same instant / 200 ms later."""
import os, statistics as st, sys, time, serial
mode, ptx, prx, dst = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
def op(p): return serial.Serial(p, 115200, timeout=0.05)
def trial(tx, rx, i, ch=0, jam=None, delay=0, wait=1.0):
    body = bytes([i]) + os.urandom(49)
    rx.reset_input_buffer()
    if jam: jam.write(bytes([0, 0x99, 0]) + os.urandom(197))   # address 0x99: nobody listens
    if delay: time.sleep(delay)
    t = time.perf_counter(); tx.write(bytes([0, dst, ch]) + body)
    buf = b''
    while len(buf) < 51 and time.perf_counter() - t < wait: buf += rx.read(51 - len(buf))
    dt = (time.perf_counter() - t) * 1000
    return (buf[:-1] == body, dt, buf[-1] - 256 if len(buf) == 51 else None)
def show(name, rs):
    good = [r for r in rs if r[0]]
    s = f'{name}: {len(good)}/{len(rs)}'
    if good: s += f'  ms min/med/max {min(r[1] for r in good):.0f}/{st.median(r[1] for r in good):.0f}/{max(r[1] for r in good):.0f}  RSSI {st.median(r[2] for r in good)}'
    print(s, flush=True)
with op(ptx) as tx, op(prx) as rx:
    time.sleep(0.3)
    if mode == 'offset':
        for ch in (0, 1, 2, 3, 5, 10):
            show(f'TX CH{ch}, RX CH0', [(trial(tx, rx, i, ch), time.sleep(0.15))[0] for i in range(8)])
    else:
        with op(sys.argv[5]) as jam:
            time.sleep(0.3)
            show('no jammer   ', [(trial(tx, rx, i), time.sleep(0.15))[0] for i in range(10)])
            for name, d in (('same instant', 0), ('200 ms later', 0.2)):
                rs = []
                for i in range(10):
                    t = time.perf_counter(); rs.append(trial(tx, rx, i, jam=jam, delay=d, wait=2.2))
                    time.sleep(max(0, 2.6 - (time.perf_counter() - t)))
                show(name, rs)

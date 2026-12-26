"""Find start offsets where jammer and victim really overlap. usage: overlap.py TX_PORT RX_PORT RX_ADDR JAM_PORT
After the victim packet arrives, the receiver's ambient RSSI is polled to find when the jammer goes silent.
Jam end = time from the jammer's UART write. Overlap => same end as jammer alone; deferral => later."""
import os, statistics as st, sys, time, serial
dst = int(sys.argv[3])
op = lambda p: serial.Serial(p, 115200, timeout=0.05)
def noise(s):
    s.write(bytes.fromhex('c0c1c2c30001')); r = s.read(4)
    return r[3] - 256 if len(r) == 4 and r[:3] == b'\xc1\x00\x01' else None
def go(tx, rx, jam, i, delay):
    rx.reset_input_buffer(); t0 = time.perf_counter()
    jam.write(bytes([0, 0x99, 0]) + os.urandom(197))
    got = lat = None
    if delay is not None:
        while time.perf_counter() - t0 < delay / 1000: pass
        body = bytes([i]) + os.urandom(49); t = time.perf_counter()
        tx.write(bytes([0, dst, 0]) + body); buf = b''
        while len(buf) < 51 and time.perf_counter() - t < 0.4: buf += rx.read(51 - len(buf))
        got = buf[:-1] == body; lat = (time.perf_counter() - t) * 1000
    else: time.sleep(0.3)
    last, peak = None, None
    while time.perf_counter() - t0 < 1.95:
        n = noise(rx)
        if n is not None and n > -80: last = (time.perf_counter() - t0) * 1000; peak = max(peak or -999, n)
        time.sleep(0.005)
    return got, lat, last, peak
with op(sys.argv[1]) as tx, op(sys.argv[2]) as rx, op(sys.argv[4]) as jam:
    time.sleep(0.3)
    for d in (None, 0, 6, 10, 12, 14, 18, 24):
        rs = [go(tx, rx, jam, i, d) for i in range(4)]
        f = lambda v: '-' if v is None else f'{v:.0f}'
        print('jam only ' if d is None else f'delay {d:2}ms', ' | '.join(f'{"" if r[0] is None else "OK " if r[0] else "NG "}lat {f(r[1])} jamend {f(r[2])} {f(r[3])}dBm' for r in rs), flush=True)

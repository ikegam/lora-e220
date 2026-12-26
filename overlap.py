"""Find start offsets where jammer and victim really overlap, and whether the victim packet survives.
usage: overlap.py TX_PORT RX_PORT RX_ADDR JAM_PORT [DELAYS_MS,comma] [TRIALS]
Jammer writes 197 bytes at t=0, victim writes 50 bytes at t=delay. The receiver logs packets and polls ambient RSSI.
Verdict per trial:
  OVERLAP-OK    victim arrived on time and the jammer was not delayed
  OVERLAP-LOST  victim never arrived and nothing was on air after the jammer's normal end
  JAM-WAITED    victim arrived on time, jammer finished late or not at all in the window
  TX-WAITED     signal seen after the jammer's normal end (the victim, sent late)
  UNCLEAR       anything else"""
import os, re, statistics as st, sys, time, serial
dst = int(sys.argv[3])
DELAYS = [int(x) for x in sys.argv[5].split(',')] if len(sys.argv) > 5 else [6, 10, 12, 14, 18]
N = int(sys.argv[6]) if len(sys.argv) > 6 else 4
op = lambda p: serial.Serial(p, 115200, timeout=0)
POLL = bytes.fromhex('c0c1c2c30001')
def watch(rx, t0, until, body=None):
    """Return (body arrival s, body RSSI, last loud time s, peak dBm). Polling RSSI while a packet is arriving loses the packet,
    so polling starts at 400 ms, after an on-time victim is in. A late victim is seen as RSSI after the jammer's end."""
    buf = b''; ends = []; nxt = 0.4
    while (now := time.perf_counter() - t0) < until:
        if now >= nxt: rx.write(POLL); nxt = now + 0.1
        if d := rx.read(512): buf += d; ends.append((len(buf), now))
        time.sleep(0.002)
    when = lambda i: next(t for n, t in ends if n >= i)
    at = rssi = last = peak = None
    k = buf.find(body) if body else -1
    if k >= 0 and len(buf) > k + len(body):
        at, rssi = when(k + len(body) + 1), buf[k + len(body)] - 256
        cut = (k, k + len(body) + 1)
    else: cut = (len(buf), len(buf))
    seen = 0
    for m in re.finditer(rb'\xc1\x00\x01(.)', buf, re.S):
        if cut[0] <= m.start() < cut[1]: continue
        seen += 1; v = m[1][0] - 256
        if v > -80: last, peak = when(m.end()), max(peak or -999, v)
    if seen < 10: raise SystemExit(f'only {seen} RSSI replies: measurement invalid')
    return at, rssi, last, peak
def go(tx, rx, jam, i, delay, jamming=True):
    rx.reset_input_buffer(); t0 = time.perf_counter(); body = None
    if jamming: jam.write(bytes([0, 0x99, 0]) + os.urandom(197))
    if delay is not None:
        body = bytes([i]) + os.urandom(49).replace(b'\xc1', b'\xc2')
        while time.perf_counter() - t0 < delay / 1000: pass
        tx.write(bytes([0, dst, 0]) + body)
    r = watch(rx, t0, 2.6, body)
    time.sleep(0.3)
    return r
with op(sys.argv[1]) as tx, op(sys.argv[2]) as rx, op(sys.argv[4]) as jam:
    time.sleep(0.3)
    ref = [go(tx, rx, jam, 0, None) for _ in range(3)]
    end = st.median(r[2] for r in ref if r[2]); print(f'jam only: end {end*1000:.0f} ms, peak {ref[0][3]} dBm', flush=True)
    ctl = [go(tx, rx, jam, i, 14, False) for i in range(4)]
    print(f'control, no jammer: {sum(r[0] is not None for r in ctl)}/4 arrived, rssi {ctl[0][1]}', flush=True)
    for d in DELAYS:
        out = []
        for i in range(N):
            at, rssi, last, peak = go(tx, rx, jam, i, d)
            ontime = at is not None and at - d / 1000 < 0.35
            v = ('OVERLAP-OK' if last and abs(last - end) < 0.1 else 'JAM-WAITED') if ontime else \
                'OVERLAP-LOST' if last and abs(last - end) < 0.1 else 'TX-WAITED' if last and 0.1 <= last - end < 0.4 else 'UNCLEAR'
            out.append(f'{v}(at {"-" if at is None else round(at*1000)}, rssi {rssi}, end {"-" if last is None else round(last*1000)})')
        print(f'delay {d}ms:', ' '.join(out), flush=True)

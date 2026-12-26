"""Two-way link test between two E220s in normal mode (DIP ON/ON).
usage: link_test.py PORT_A ADDR_A PORT_B ADDR_B [COUNT] [SIZE]
Reports delivery, latency (UART in -> UART out) and RSSI."""
import os, statistics as st, sys, time, serial
pa, aa, pb, ab = sys.argv[1], int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
count = int(sys.argv[5]) if len(sys.argv) > 5 else 10
size = int(sys.argv[6]) if len(sys.argv) > 6 else 20
CH = 0
def noise(s):
    s.reset_input_buffer(); s.write(bytes.fromhex('c0c1c2c30002')); r = s.read(5)
    return r[3] - 256 if len(r) == 5 and r[0] == 0xC1 else None
def run(tx, rx, dst, name):
    ok, lat, rssi = 0, [], []
    for i in range(count):
        body = bytes([i]) + os.urandom(size - 1)
        rx.reset_input_buffer(); t = time.perf_counter()
        tx.write(bytes([dst >> 8, dst & 255, CH]) + body); tx.flush()
        r = rx.read(size + 1); dt = time.perf_counter() - t
        if r[:-1] == body:
            ok += 1; lat.append(dt * 1000); rssi.append(r[-1] - 256)
        else: print(f'  #{i}: got {len(r)} bytes {r.hex(" ")}')
        time.sleep(0.15)
    print(f'{name}: {ok}/{count}', f'latency median {st.median(lat):.0f} ms, RSSI median {st.median(rssi)} dBm' if ok else '')
with serial.Serial(pa, 115200, timeout=3) as a, serial.Serial(pb, 115200, timeout=3) as b:
    time.sleep(0.2)
    print('ambient noise dBm:', noise(a), noise(b))
    run(a, b, ab, f'{aa}->{ab}'); run(b, a, aa, f'{ab}->{aa}')

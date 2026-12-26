"""List address and settings of every connected E220 in config mode. Read-only."""
import glob, time, serial
for p in sorted(glob.glob('/dev/ttyUSB*')):
    with serial.Serial(p, 9600, timeout=1) as s:
        time.sleep(0.2); s.reset_input_buffer()
        s.write(bytes.fromhex('c10006')); r = s.read(9)
        ok = len(r) == 9 and r[:3] == bytes.fromhex('c10006')
        print(p, f'address={r[3]*256+r[4]} regs={r[3:].hex(" ")}' if ok else f'no config reply ({r.hex(" ")})')

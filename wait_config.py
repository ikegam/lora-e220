"""Wait for an E220 in config mode on any ttyUSB port, then save its registers. Never writes settings."""
import glob, json, sys, time
import serial
end = time.time() + 600
while time.time() < end:
    for p in sorted(glob.glob('/dev/ttyUSB*')):
        try:
            with serial.Serial(p, 9600, timeout=0.7) as s:
                time.sleep(0.1); s.reset_input_buffer()
                s.write(bytes.fromhex('c10008')); s.flush()
                r = s.read(11)
        except (OSError, serial.SerialException) as e:
            print(p, e, flush=True); continue
        if len(r) == 11 and r[:3] == bytes.fromhex('c10008'):
            f = time.strftime('backup/regs-%Y%m%d-%H%M%S.json')
            json.dump({'port': p, 'registers': r[3:].hex(' ')}, open(f, 'w'))
            print('FOUND', p, r.hex(' '), 'saved', f); sys.exit(0)
        if r: print('unexpected', p, r.hex(' '), flush=True)
    time.sleep(3)
print('TIMEOUT: no module in config mode'); sys.exit(1)

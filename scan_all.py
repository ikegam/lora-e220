"""Back up each E220 as it is plugged in (config mode). Read-only. Stops after 4 attachments or 30 min (units 1-2 already done)."""
import glob, json, os, time
import serial
def key(p):
    d = os.path.realpath(f'/sys/class/tty/{os.path.basename(p)}/device')
    while d != '/' and not os.path.exists(d + '/devnum'): d = os.path.dirname(d)
    return os.path.basename(d), open(d + '/devnum').read().strip()
def ask(s, h, n):
    s.reset_input_buffer(); s.write(bytes.fromhex(h)); s.flush(); return s.read(n)
seen = {"done1": 1, "done2": 2}; end = time.time() + 1800
while time.time() < end and len(seen) < 4:
    for p in sorted(glob.glob('/dev/ttyUSB*')):
        try:
            k = key(p)
            if k in seen: continue
            with serial.Serial(p, 9600, timeout=0.7) as s:
                time.sleep(0.2)
                r = ask(s, 'c10008', 11)
                if len(r) != 11 or r[:3] != bytes.fromhex('c10008'): continue
                v = ask(s, 'c10801', 4)
        except (OSError, serial.SerialException): continue
        n = len(seen) + 1
        seen[k] = dict(order=n, usb=k, port=p, registers=r[3:].hex(' '), version_reply=v.hex(' '))
        json.dump(seen[k], open(time.strftime(f'backup/scan-%Y%m%d-%H%M%S-{n}.json'), 'w'))
        print(seen[k], flush=True)
    time.sleep(2)
print('DONE', len(seen))

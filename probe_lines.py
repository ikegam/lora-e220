"""Does DTR/RTS drive M0/M1? With DIP OFF/OFF, config replies should vanish when a wired line goes low. Read-only."""
import glob, time, serial
for p in sorted(glob.glob('/dev/ttyUSB*')):
    with serial.Serial(p, 9600, timeout=0.6) as s:
        for dtr in (False, True):
            for rts in (False, True):
                s.dtr, s.rts = dtr, rts; time.sleep(0.3); s.reset_input_buffer()
                s.write(bytes.fromhex('c10006')); r = s.read(9)
                print(p, f'DTR={dtr!s:5} RTS={rts!s:5} reply={r.hex(" ") or "-":28} CTS={s.cts} DSR={s.dsr} CD={s.cd} RI={s.ri}')

"""Write experiment settings to one E220 in config mode (DIP OFF/OFF) and verify.
usage: configure.py PORT ADDRESS [REG0hex] [CHANNEL]
REG0 default F0 = UART 115200, SF9/BW125. Encryption key registers are not touched."""
import sys, time, serial
port, addr = sys.argv[1], int(sys.argv[2])
reg0 = int(sys.argv[3], 16) if len(sys.argv) > 3 else 0xF0
ch = int(sys.argv[4]) if len(sys.argv) > 4 else 0
# 0x21: 200-byte packets, ambient RSSI on, 13 dBm / 0xC3: RSSI byte on, fixed addressing, WOR 2000 ms
want = bytes([addr >> 8, addr & 255, reg0, 0x21, ch, 0xC3])
with serial.Serial(port, 9600, timeout=1) as s:
    def ask(b, n):
        s.reset_input_buffer(); s.write(b); s.flush(); return s.read(n)
    time.sleep(0.2)
    before = ask(bytes.fromhex('c10006'), 9)
    if before[:3] != bytes.fromhex('c10006') or len(before) != 9:
        sys.exit(f'not in config mode: {before.hex(" ")!r}')
    print('before', before[3:].hex(' '))
    ask(bytes.fromhex('c00006') + want, 9); time.sleep(0.3)
    after = ask(bytes.fromhex('c10006'), 9)[3:]
    print('after ', after.hex(' '), 'OK' if after == want else 'MISMATCH')
    sys.exit(after != want)

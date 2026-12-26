// E220 over USB for the browser: CH340 through WebUSB, and the modem's Strict Mode frames.
// Register values for the CH340 follow the Linux driver (ch341.c). MIT, see LICENSE.

export class Ch340 {
  static filter = { vendorId: 0x1a86, productId: 0x7523 };
  constructor(device) { this.device = device; }

  async open(baud = 115200) {
    const d = this.device;
    await d.open();
    if (!d.configuration) await d.selectConfiguration(1);
    const itf = d.configuration.interfaces[0];
    await d.claimInterface(itf.interfaceNumber);
    const bulk = dir => itf.alternate.endpoints.find(e => e.type === 'bulk' && e.direction === dir);
    this.in = bulk('in'); this.out = bulk('out');
    this.version = (await this.#read(0x5f)).getUint8(0);
    await this.#write(0xa1, 0, 0);
    await this.#baud(baud);
    await this.#write(0x9a, 0x2518, 0x00c3);  // 8N1, receiver and transmitter on
    await this.#write(0xa1, 0x501f, 0xd90a);
    await this.#baud(baud);
    await this.#write(0xa4, 0xff9f, 0);       // DTR and RTS on (inverted)
  }

  async #baud(baud) {
    let factor = Math.floor(1532620800 / baud), divisor = 3;
    while (factor > 0xfff0 && divisor > 0) { factor >>= 3; divisor--; }
    factor = 0x10000 - factor;
    await this.#write(0x9a, 0x1312, (factor & 0xff00) | 0x80 | divisor);
    await this.#write(0x9a, 0x0f2c, factor & 0xff);
  }

  #setup(request, value, index) {
    return { requestType: 'vendor', recipient: 'device', request, value, index };
  }
  async #write(request, value, index) {
    const r = await this.device.controlTransferOut(this.#setup(request, value, index));
    if (r.status !== 'ok') throw new Error(`CH340 request ${request.toString(16)}: ${r.status}`);
  }
  async #read(request) {
    const r = await this.device.controlTransferIn(this.#setup(request, 0, 0), 2);
    if (r.status !== 'ok' || !r.data?.byteLength) throw new Error(`CH340 read ${request.toString(16)}: ${r.status}`);
    return r.data;
  }

  // One USB packet at a time, so that a full packet never waits for a short one.
  async receive() {
    const r = await this.device.transferIn(this.in.endpointNumber, this.in.packetSize);
    if (r.status === 'stall') { await this.device.clearHalt('in', this.in.endpointNumber); return new Uint8Array(); }
    return new Uint8Array(r.data.buffer, r.data.byteOffset, r.data.byteLength);
  }
  async send(bytes) {
    const r = await this.device.transferOut(this.out.endpointNumber, Uint8Array.from(bytes));
    if (r.status !== 'ok') throw new Error(`send: ${r.status}`);
  }
  close() { return this.device.close(); }
}

const xor = bytes => bytes.reduce((a, b) => a ^ b, 0);

// Strict Mode (0x09 = 6C): size, destination (2), data, RSSI, XOR. The size counts what follows it.
export class Frames {
  #buf = [];
  #last = 0;
  bad = 0;
  // Returns the complete frames. A pause means a new frame starts.
  push(bytes, now) {
    if (this.#buf.length && now - this.#last > 200) { this.bad++; this.#buf = []; }
    this.#last = now;
    this.#buf.push(...bytes);
    const found = [];
    while (this.#buf.length && this.#buf.length > this.#buf[0]) {
      const size = this.#buf[0] + 1;
      const f = this.#buf.slice(0, size);
      if (size < 6 || xor(f) !== 0) { this.bad++; this.#buf.shift(); continue; }
      this.#buf.splice(0, size);
      if (f[1] === 0xff && f[2] === 0xff && f[3] === 0xc1 && f[4] === 0xa0 && f[5] === 5 && size === 12) {
        found.push({ kind: 'status', noise: f[9] - 256, flags: [f[6], f[7], f[8]] });
      } else {
        found.push({ kind: 'packet', to: f[1] << 8 | f[2], data: f.slice(3, -2), rssi: f.at(-2) - 256 });
      }
    }
    return found;
  }
}

// Reads the status registers. Nothing goes on the air.
export const ASK_STATUS = [0xff, 0xff, 0xc1, 0xa0, 5];

export function crc16(bytes) {
  let c = 0xffff;
  for (const b of bytes) {
    c ^= b << 8;
    for (let i = 0; i < 8; i++) c = (c & 0x8000 ? c << 1 ^ 0x1021 : c << 1) & 0xffff;
  }
  return c;
}

// docs/protocol.md. Returns a description; texts come from the radio, so show them as text only.
export function describe(d) {
  const crcOk = d.length > 2 && crc16(d.slice(0, -2)) === (d.at(-2) << 8 | d.at(-1));
  if (d[0] === 0x4c && d[1] === 0x52 && crcOk) {
    const seq = d[5] << 8 | d[6], who = `${d[3]}番 → ${d[4]}番`;
    if (d[2] === 0x11 && d.length === 16) return { type: 'ping', text: `${who} ping #${seq}` };
    if (d[2] === 0x12 && d.length === 16) return { type: 'pong', text: `${who} 返事 #${seq}` };
    if (d[2] === 0x14 && d.length === 16) return { type: 'ack', text: `${who} 受け取りの確認` };
    if (d[2] === 0x13 && d.length === d[7] + 10) {
      const t = new TextDecoder().decode(Uint8Array.from(d.slice(8, -2))).replace(/\p{C}/gu, ' ');
      return { type: 'text', text: `${who} 「${t}」` };
    }
  }
  if (d[0] === 0x4c && d[1] === 0x49 && crcOk) return { type: 'ip', text: `${d[2]}番から IPパケット (${d.length}バイト)` };
  return { type: 'other', text: `${d.length}バイト: ${d.slice(0, 16).map(b => b.toString(16).padStart(2, '0')).join(' ')}` };
}

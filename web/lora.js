// The browser's part: USB or serial port, and the WebAssembly made from rust/. The modem and
// the CH340's settings are known only to the Rust side.
const ID = { vendorId: 0x1a86, productId: 0x7523 };
const TICK_MS = 50;
// Reads kept waiting at the USB chip. The browser fills them even while the page itself sleeps
// (another app in front); the chip alone keeps only about three beacons.
const READS = 64;

export async function load(url = new URL('e220.wasm', import.meta.url)) {
  // no-cache: asks whether it changed. An old one does not go with a new page.
  const bytes = await (await fetch(url, { cache: 'no-cache' })).arrayBuffer();
  return (await WebAssembly.instantiate(bytes)).instance.exports;
}

// Asks the user for a dongle. On a computer the system's own CH340 driver holds it, so go
// through its serial port. Android has no such driver: there the page drives the USB chip.
// (Android's navigator.serial is only for Bluetooth.) null if the browser can do neither.
export async function choose(nav = navigator) {
  const android = /Android/.test(nav.userAgent);
  if (nav.serial && !android) {
    return new SerialLink(await nav.serial.requestPort({ filters: [{ usbVendorId: ID.vendorId, usbProductId: ID.productId }] }));
  }
  return nav.usb ? new UsbLink(await nav.usb.requestDevice({ filters: [ID] })) : null;
}

export class SerialLink {
  constructor(port) { this.port = port; }
  async open() {
    await this.port.open({ baudRate: 115200 });
    this.reader = this.port.readable.getReader();
    this.writer = this.port.writable.getWriter();
  }
  async read() {
    const { value, done } = await this.reader.read();
    if (done) throw new Error('ポートが閉じました');
    return value;
  }
  write(bytes) { return this.writer.write(bytes); }
  async close() {
    await this.reader?.cancel().catch(() => {});
    this.reader?.releaseLock();
    this.writer?.releaseLock();
    await this.port.close();
  }
}

export class UsbLink {
  constructor(device) { this.device = device; this.reads = []; }
  async open(setup) {
    const d = this.device;
    await d.open();
    if (!d.configuration) await d.selectConfiguration(1);
    const itf = d.configuration.interfaces[0];
    await d.claimInterface(itf.interfaceNumber);
    const bulk = dir => itf.alternate.endpoints.find(e => e.type === 'bulk' && e.direction === dir);
    this.in = bulk('in');
    this.out = bulk('out');
    for (const [request, value, index] of setup) {
      const r = await d.controlTransferOut({ requestType: 'vendor', recipient: 'device', request, value, index });
      if (r.status !== 'ok') throw new Error(`CH340 ${request.toString(16)}: ${r.status}`);
    }
  }
  // One USB packet at a time, so that a full one never waits for a short one.
  async read() {
    while (this.reads.length < READS) {
      const read = this.device.transferIn(this.in.endpointNumber, this.in.packetSize);
      read.catch(() => {}); // told when its turn comes
      this.reads.push(read);
    }
    const r = await this.reads.shift();
    if (r.status === 'stall') { await this.device.clearHalt('in', this.in.endpointNumber); return new Uint8Array(); }
    return new Uint8Array(r.data.buffer, r.data.byteOffset, r.data.byteLength);
  }
  async write(bytes) {
    const r = await this.device.transferOut(this.out.endpointNumber, bytes);
    if (r.status !== 'ok') throw new Error(`USB: ${r.status}`);
  }
  close() { return this.device.close(); }
}

export class Dongle {
  constructor(link, rust) { this.link = link; this.rust = rust; }

  #buffer(n) { return new Uint8Array(this.rust.memory.buffer, this.rust.buffer(), n); }

  async open() {
    this.rust.start(Math.random() * 0x10000 >>> 0);
    const setup = [];
    for (let n; (n = this.rust.setup(setup.length));) setup.push([...new Uint16Array(this.#buffer(n).slice().buffer)]);
    await this.link.open(setup);
  }

  // Calls show(kind, text, level) for everything that comes in, until the dongle is gone.
  async run(show) {
    let stop;
    const failed = new Promise((_, reject) => { stop = reject; });
    const timer = setInterval(() => this.#step(show).catch(stop), TICK_MS);
    try {
      await Promise.race([failed, this.#receive(show)]);
    } finally { clearInterval(timer); }
  }

  // Sent within TICK_MS. False: too early for another one, or without our number.
  ping(to, seq) { return this.rust.ping(to, seq) === 1; }

  // To everyone, without an answer; the value is our number. False: as for ping.
  beacon(unix) { return this.rust.beacon(unix) === 1; }

  // This dongle's number. From then on Rust answers what is sent to it.
  me(n) { this.rust.set_me(n); }

  // A text; show() gets kind 6 when it is known what became of it.
  say(to, text) {
    const bytes = new TextEncoder().encode(text);
    if (bytes.length > 1024) return false;
    this.#buffer(bytes.length).set(bytes);
    return this.rust.say(to, bytes.length, Math.random() * 2 ** 32 >>> 0, Math.floor(Date.now() / 1000)) === 1;
  }

  async #receive(show) {
    for (;;) {
      const bytes = await this.link.read();
      for (let i = 0; i < bytes.length; i += 1024) {
        const part = bytes.subarray(i, i + 1024);
        this.#buffer(part.length).set(part);
        this.rust.arrived(performance.now(), part.length);
      }
      await this.#step(show);
    }
  }

  async #step(show) {
    for (let r; (r = this.rust.poll(performance.now()));) {
      show(r & 0xff, new TextDecoder().decode(this.#buffer(r >>> 8).slice()), this.rust.level());
    }
    for (let n; (n = this.rust.to_send());) await this.link.write(this.#buffer(n).slice());
  }

  close() { return this.link.close(); }
}

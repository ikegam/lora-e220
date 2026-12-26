// The browser's part: WebUSB and the WebAssembly made from rust/. The modem and the CH340's
// settings are known only to the Rust side.
export const FILTER = { vendorId: 0x1a86, productId: 0x7523 };
const TICK_MS = 50;

export async function load(url = new URL('e220.wasm', import.meta.url)) {
  const bytes = await (await fetch(url)).arrayBuffer();
  return (await WebAssembly.instantiate(bytes)).instance.exports;
}

export class Dongle {
  constructor(device, rust) { this.device = device; this.rust = rust; }

  #out(n) { return new Uint8Array(this.rust.memory.buffer, this.rust.buffer(), n); }

  async open() {
    const d = this.device;
    await d.open();
    if (!d.configuration) await d.selectConfiguration(1);
    const itf = d.configuration.interfaces[0];
    await d.claimInterface(itf.interfaceNumber);
    const bulk = dir => itf.alternate.endpoints.find(e => e.type === 'bulk' && e.direction === dir);
    this.in = bulk('in');
    this.out = bulk('out');
    this.rust.start();
    for (let i = 0, n; (n = this.rust.setup(i)); i++) {
      const [request, value, index] = new Uint16Array(this.#out(n).slice().buffer);
      const r = await d.controlTransferOut({ requestType: 'vendor', recipient: 'device', request, value, index });
      if (r.status !== 'ok') throw new Error(`CH340 ${request.toString(16)}: ${r.status}`);
    }
  }

  // Calls show(kind, text, level) for everything that comes in, until the dongle is gone.
  async run(show) {
    let stop;
    const failed = new Promise((_, reject) => { stop = reject; });
    const timer = setInterval(() => this.#step(show).catch(stop), TICK_MS);
    try {
      this.rust.ask_status(performance.now());
      await Promise.race([failed, this.#receive(show)]);
    } finally { clearInterval(timer); }
  }

  // One USB packet at a time, so that a full one never waits for a short one.
  async #receive(show) {
    for (;;) {
      const r = await this.device.transferIn(this.in.endpointNumber, this.in.packetSize);
      if (r.status === 'stall') { await this.device.clearHalt('in', this.in.endpointNumber); continue; }
      const bytes = new Uint8Array(r.data.buffer, r.data.byteOffset, r.data.byteLength);
      this.#out(bytes.length).set(bytes);
      this.rust.arrived(bytes.length);
      await this.#step(show);
    }
  }

  async #step(show) {
    for (let r; (r = this.rust.poll(performance.now()));) {
      show(r & 0xff, new TextDecoder().decode(this.#out(r >>> 8).slice()), this.rust.level());
    }
    for (let n; (n = this.rust.to_send());) {
      const r = await this.device.transferOut(this.out.endpointNumber, this.#out(n).slice());
      if (r.status !== 'ok') throw new Error(`USB: ${r.status}`);
    }
  }

  close() { return this.device.close(); }
}

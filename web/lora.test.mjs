// node --test web/  (after building e220.wasm). The packets themselves are tested in rust/.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { Dongle, UsbLink, SerialLink, choose } from './lora.js';

const hex = s => s.trim().split(/\s+/).map(x => parseInt(x, 16));
const frame = body => { const f = [body.length + 1, ...body]; return [...f, f.reduce((a, b) => a ^ b)]; };

test('from USB to the page', async () => {
  const rust = (await WebAssembly.instantiate(await readFile(new URL('e220.wasm', import.meta.url)))).instance.exports;
  const setup = [], sent = [];
  const bytes = [
    ...frame([0xff, 0xff, 0xc1, 0xa0, 5, 0, 0, 0, 0x88, 0xc7]),
    ...frame([0xff, 0xff, ...hex('4c 52 11 03 01 00 01 00 00 00 00 00 00 00 36 f0'), 0xc7]),
    ...frame([0xff, 0xff, ...hex('4c 52 13 03 01 ab cd 06 e5 85 ac e5 9c 92 4e 6a'), 0xa0]),
  ];
  const endpoints = ['in', 'out'].map(direction => ({ type: 'bulk', direction, endpointNumber: 2, packetSize: 32 }));
  const dongle = new Dongle(new UsbLink({
    open: async () => {}, claimInterface: async () => {},
    configuration: { interfaces: [{ interfaceNumber: 0, alternate: { endpoints } }] },
    controlTransferOut: async s => { setup.push([s.request, s.value, s.index]); return { status: 'ok' }; },
    transferOut: async (_, b) => { sent.push([...b]); return { status: 'ok' }; },
    transferIn: async (_, n) => {
      while (!sent.length) await new Promise(r => setTimeout(r, 5));
      if (!bytes.length) throw new Error('unplugged');
      return { status: 'ok', data: new DataView(Uint8Array.from(bytes.splice(0, n)).buffer) };
    },
  }), rust);
  await dongle.open();
  const shown = [];
  await assert.rejects(dongle.run((...s) => shown.push(s)), /unplugged/);
  assert.equal(setup.length, 7);
  assert.deepEqual(setup[1], [0x9a, 0x1312, 0xcc83]);
  assert.deepEqual(sent, [[0xff, 0xff, 0xc1, 0xa0, 5]]);
  assert.deepEqual(shown, [[2, '', -120], [1, '3番 → 1番 ping #1', -57], [1, '3番 → 1番 「公園」', -96]]);
});

test('serial port on computers, USB on Android', async () => {
  const usb = { requestDevice: async () => 'device' }, serial = { requestPort: async () => 'port' };
  assert.ok(await choose({ userAgent: 'X11; Linux', usb, serial }) instanceof SerialLink);
  assert.ok(await choose({ userAgent: 'Linux; Android 16', usb, serial }) instanceof UsbLink);
  assert.equal(await choose({ userAgent: 'iPhone' }), null);
});

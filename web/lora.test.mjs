// node --test web/  (after building e220.wasm). The packets themselves are tested in rust/.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { Dongle, UsbLink, SerialLink, choose } from './lora.js';
import { Beacons, Pings, Sender, csv } from './track.js';

const hex = s => s.trim().split(/\s+/).map(x => parseInt(x, 16));
const frame = body => { const f = [body.length + 1, ...body]; return [...f, f.reduce((a, b) => a ^ b)]; };

test('from USB to the page', async () => {
  const rust = (await WebAssembly.instantiate(await readFile(new URL('e220.wasm', import.meta.url)))).instance.exports;
  const setup = [], sent = [];
  const bytes = [
    ...frame([0xff, 0xff, 0xc1, 0xa0, 5, 0, 0, 0, 0x88, 0xc7]),
    ...frame([0xff, 0xff, ...hex('4c 52 11 03 01 00 01 00 00 00 00 00 00 00 36 f0'), 0xc7]),
    ...frame([0xff, 0xff, ...hex('4c 52 13 03 01 ab cd 06 e5 85 ac e5 9c 92 4e 6a'), 0xa0]),
    ...frame([0xff, 0xff, ...hex('56 96 12 34 0f 3d'), 0xc7]),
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
  assert.deepEqual(shown, [[2, '', -120], [1, '3番 → 1番 ping #1', -57], [1, '3番 → 1番 「公園」', -96], [4, '9 4660', -57]]);
});

test('serial port on computers, USB on Android', async () => {
  const usb = { requestDevice: async () => 'device' }, serial = { requestPort: async () => 'port' };
  assert.ok(await choose({ userAgent: 'X11; Linux', usb, serial }) instanceof SerialLink);
  assert.ok(await choose({ userAgent: 'Linux; Android 16', usb, serial }) instanceof UsbLink);
  assert.equal(await choose({ userAgent: 'iPhone' }), null);
});

test('how many beacons arrive', () => {
  const b = new Beacons();
  assert.equal(b.rate(0), null);
  for (let i = 0; i < 30; i++) b.add(i * 2000, (65530 + i) & 0xffff); // over the end of the numbers
  assert.deepEqual([b.received, b.missed, b.rate(58000)], [30, 0, 1]);
  b.add(58100, 23); // the same one again
  assert.equal(b.received, 30);
  assert.equal(b.rate(88000), 0.5); // half a minute of silence counts at once
  assert.equal(b.rate(200000), 0);
  b.add(78000, 33);
  assert.deepEqual([b.received, b.missed], [31, 9]);
  b.add(80000, 40000); // the sender was started again
  assert.deepEqual([b.received, b.missed], [32, 9]);
});

test('when to send a beacon', () => {
  const s = new Sender(() => 0.5);
  s.seq = 0xffff;
  assert.ok(s.due(0));
  assert.equal(s.done(1000), 0xffff);
  assert.ok(!s.due(2999) && s.due(3001));
  assert.deepEqual([s.done(3001), s.sent], [0, 2]);
});

test('the record as CSV', () => {
  const at = Date.UTC(2026, 11, 27, 5, 0, 0);
  assert.equal(csv([
    { at, kind: 'beacon', rssi: -101, value: 9, seq: 4660, lat: 35.5, lon: 139.5, accuracy: 8, fixAge: 1.2 },
    { at, kind: 'other', rssi: null, text: '3番 → 1番 「a","b」' },
  ]), 'unix_ms,time,kind,rssi_dbm,value,seq,lat,lon,accuracy_m,fix_age_s,text,peer,rtt_ms,there_rssi_dbm\n'
    + `${at},2026-12-27T05:00:00.000Z,beacon,-101,9,4660,35.5,139.5,8,1.2,,,,\n`
    + `${at},2026-12-27T05:00:00.000Z,other,,,,,,,,"3番 → 1番 「a"",""b」",,,\n`);
});

test('an answer belongs to its ping', () => {
  const p = new Pings();
  p.start(1000, 3, 2, 7);
  assert.equal(p.answer(2000, 2, 3, 6), null); // to an earlier one
  assert.equal(p.answer(2000, 1, 3, 7), null); // from someone else
  assert.equal(p.answer(2000, 2, 4, 7), null); // to someone else
  assert.equal(p.missed(4999), null);
  assert.equal(p.answer(2700.4, 2, 3, 7), 1700);
  assert.equal(p.answer(2800, 2, 3, 7), null); // only once
  p.start(6000, 3, 2, 8);
  assert.equal(p.missed(10000).seq, 8);
  assert.equal(p.missed(10001), null);
  assert.deepEqual([p.answered, p.sent], [1, 2]);
});

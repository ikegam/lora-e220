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
    // Station 3's "5 7" to everyone on port 5009, without a checksum
    ...frame([0xff, 0xff, ...hex('81 03 ff 9c 40 13 91 00 00 35 20 37'), 0xa0]),
  ];
  const endpoints = ['in', 'out'].map(direction => ({ type: 'bulk', direction, endpointNumber: 2, packetSize: 32 }));
  let asked; // the modem answers after the page has written, and reads end in their order
  const answered = new Promise(r => { asked = r; });
  const dongle = new Dongle(new UsbLink({
    open: async () => {}, claimInterface: async () => {},
    configuration: { interfaces: [{ interfaceNumber: 0, alternate: { endpoints } }] },
    controlTransferOut: async s => { setup.push([s.request, s.value, s.index]); return { status: 'ok' }; },
    transferOut: async (_, b) => { sent.push([...b]); asked(); return { status: 'ok' }; },
    transferIn: async (_, n) => {
      await answered;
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
  assert.deepEqual(shown, [[2, '', -120], [1, '3番 → 1番 ping', -57], [4, '3 5 7', -96]]);
});

test('what arrives while the page sleeps is kept, in order', async () => {
  const waiting = [];
  const link = new UsbLink({ transferIn: () => new Promise((yes, no) => waiting.push({ yes, no })) });
  link.in = { endpointNumber: 2, packetSize: 32 };
  const first = link.read();
  assert.equal(waiting.length, 64);
  waiting.slice(0, 40).forEach((w, i) => w.yes({ status: 'ok', data: new DataView(Uint8Array.of(i).buffer) }));
  waiting.slice(40).forEach(w => w.no(new Error('unplugged')));
  const got = [...await first];
  for (let i = 1; i < 40; i++) got.push(...await link.read());
  assert.deepEqual(got, [...Array(40).keys()]);
  await assert.rejects(link.read(), /unplugged/);
});

test('serial port on computers, USB on Android', async () => {
  const usb = { requestDevice: async () => 'device' }, serial = { requestPort: async () => 'port' };
  assert.ok(await choose({ userAgent: 'X11; Linux', usb, serial }) instanceof SerialLink);
  assert.ok(await choose({ userAgent: 'Linux; Android 16', usb, serial }) instanceof UsbLink);
  assert.equal(await choose({ userAgent: 'iPhone' }), null);
});

test('beacons are counted by station', () => {
  const b = new Beacons();
  assert.deepEqual(b.list(0), []);
  assert.equal(b.add(0, 4, 9, -58), true);
  assert.equal(b.add(4000, 4, 9, -60), false);
  assert.equal(b.add(5000, 3, 5, -118), true);
  assert.equal(b.add(64_000, 4, 9, -61), true); // after a minute of silence
  const show = now => b.list(now).map(s => [s.from, s.value, s.count, s.age, s.rssi, s.minute]);
  assert.deepEqual(show(64_500), [[4, 9, 3, 500, -61, 1], [3, 5, 1, 59_500, -118, 1]]);
  assert.deepEqual(show(200_000).map(s => s[5]), [0, 0]);
});

test('when to send a beacon', () => {
  const s = new Sender(() => 0.5);
  assert.ok(s.due(0));
  s.done(1000);
  assert.ok(!s.due(4999) && s.due(5001));
  assert.equal(s.sent, 1);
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
  p.start(1000, 2, 7);
  assert.equal(p.answer(2000, 2, 6), null); // to an earlier one
  assert.equal(p.answer(2000, 1, 7), null); // from someone else
  assert.equal(p.missed(4999), null);
  assert.equal(p.answer(2700.4, 2, 7), 1700);
  assert.equal(p.answer(2800, 2, 7), null); // only once
  p.start(6000, 2, 8);
  assert.equal(p.missed(10000).seq, 8);
  assert.equal(p.missed(10001), null);
  assert.deepEqual([p.answered, p.sent], [1, 2]);
});

// node --test web/
import test from 'node:test';
import assert from 'node:assert/strict';
import { Ch340, Frames, ASK_STATUS, crc16, describe } from './lora.js';

const hex = s => s.trim().split(/\s+/).map(x => parseInt(x, 16));
const frame = body => { const f = [body.length + 1, ...body]; return [...f, f.reduce((a, b) => a ^ b)]; };
// From docs/protocol.md
const PING = hex('4c 52 11 03 01 00 01 00 00 00 00 00 00 00 36 f0');
const TEXT = hex('4c 52 13 03 01 ab cd 06 e5 85 ac e5 9c 92 4e 6a');
const received = d => frame([0xff, 0xff, ...d, 0xc7]);

test('crc', () => assert.equal(crc16([...'123456789'].map(c => c.charCodeAt())), 0x29b1));

test('describes packets', () => {
  assert.equal(describe(PING).text, '3番 → 1番 ping #1');
  assert.equal(describe(TEXT).text, '3番 → 1番 「公園」');
  assert.equal(describe([...PING.slice(0, -1), 0]).type, 'other');
  assert.equal(describe([]).type, 'other');
});

test('frames in any pieces, and after garbage', () => {
  const bytes = [...received(PING), ...received(TEXT)];
  for (let n = 1; n <= bytes.length; n++) {
    const f = new Frames(), got = [];
    for (let i = 0; i < bytes.length; i += n) got.push(...f.push(bytes.slice(i, i + n), i));
    assert.deepEqual(got.map(g => [g.to, g.rssi, g.data]), [[0xffff, -57, PING], [0xffff, -57, TEXT]]);
  }
  const f = new Frames();
  assert.equal(f.push([0x40, 1, 2], 0).length, 0);
  assert.equal(f.push(received(PING), 1000).length, 1);
  assert.equal(f.bad, 1);
});

test('status reply', () => {
  const [s] = new Frames().push(frame([0xff, 0xff, 0xc1, 0xa0, 5, 0, 0, 9, 0x88, 0xc7]), 0);
  assert.deepEqual(s, { kind: 'status', noise: -120, flags: [0, 0, 9] });
});

test('sets up the CH340 for 115200 baud', async () => {
  const out = [];
  const endpoints = [['in', 2], ['out', 2]].map(([direction, endpointNumber]) => ({ type: 'bulk', direction, endpointNumber, packetSize: 32 }));
  const port = new Ch340({
    open: async () => {}, claimInterface: async () => {},
    configuration: { interfaces: [{ interfaceNumber: 0, alternate: { endpoints } }] },
    controlTransferIn: async () => ({ status: 'ok', data: new DataView(new ArrayBuffer(2)) }),
    controlTransferOut: async s => { out.push([s.request, s.value, s.index]); return { status: 'ok' }; },
    transferOut: async (_, b) => { out.push([...b]); return { status: 'ok' }; },
  });
  await port.open();
  await port.send(ASK_STATUS);
  assert.ok(out.some(o => o.join() === [0x9a, 0x1312, 0xcc83].join()));
  assert.deepEqual(out.at(-1), ASK_STATUS);
});

// What a walk needs: how many beacons arrive, where the phone is, and a record that outlives
// the page. The record holds positions, so it stays in this browser (IndexedDB).

const WINDOW_MS = 60_000;
export const NEWS_MS = 60_000;

// Beacons by who sends them with which value. How often they are sent differs, so this counts
// and doesn't give a share.
export class Beacons {
  stations = new Map(); // "from value" -> { from, value, count, at, rssi, times }

  // True if it is news: the first one, or the first after a long silence.
  add(at, from, value, rssi) {
    const key = `${from} ${value}`;
    const s = this.stations.get(key) ?? { from, value, count: 0, at: -Infinity, times: [] };
    const news = at - s.at >= NEWS_MS;
    this.stations.set(key, { ...s, count: s.count + 1, at, rssi, times: [...s.times, at].filter(t => t > at - WINDOW_MS) });
    return news;
  }

  // For the screen, the one heard first on top.
  list(now) {
    return [...this.stations.values()].map(s => ({ ...s, age: now - s.at, minute: s.times.filter(t => t > now - WINDOW_MS).length }));
  }
}

// When to send a beacon: every 4 s on average, give or take 10%, so that two senders don't
// always meet.
const PERIOD_MS = 4000;
export class Sender {
  sent = 0;
  #next = 0;
  constructor(random = Math.random) { this.random = random; }

  due(now) { return now >= this.#next; }
  done(now) {
    this.sent++;
    this.#next = now + PERIOD_MS * (0.9 + 0.2 * this.random());
  }
}

const COLUMNS = {
  unix_ms: r => r.at, time: r => new Date(r.at).toISOString(), kind: r => r.kind, rssi_dbm: r => r.rssi,
  value: r => r.value, seq: r => r.seq, lat: r => r.lat, lon: r => r.lon,
  accuracy_m: r => r.accuracy, fix_age_s: r => r.fixAge, text: r => r.text,
  peer: r => r.peer, rtt_ms: r => r.rtt, there_rssi_dbm: r => r.there,
};
const cell = v => /[",\n]/.test(v ??= '') ? `"${v.replaceAll('"', '""')}"` : v;

// Pings, one at a time.
export class Pings {
  static ANSWER_MS = 4000;
  sent = 0;
  answered = 0;
  waiting = null; // { at, peer, seq }
  #seq = Math.floor(Math.random() * 0x10000);

  next() { return this.#seq = (this.#seq + 1) & 0xffff; }
  start(at, peer, seq) { this.sent++; this.waiting = { at, peer, seq }; }
  // The round trip in ms if this is the answer we wait for.
  answer(at, from, seq) {
    const w = this.waiting;
    if (!w || w.peer !== from || w.seq !== seq) return null;
    this.answered++;
    this.waiting = null;
    return Math.round(at - w.at);
  }
  // The ping that got no answer, once.
  missed(now) {
    const w = this.waiting;
    if (!w || now - w.at < Pings.ANSWER_MS) return null;
    this.waiting = null;
    return w;
  }
}

export function csv(rows) {
  const lines = rows.map(r => Object.values(COLUMNS).map(f => cell(f(r))).join(','));
  return [Object.keys(COLUMNS).join(','), ...lines, ''].join('\n');
}

const done = request => new Promise((resolve, reject) => {
  request.onsuccess = () => resolve(request.result);
  request.onerror = () => reject(request.error);
});

export class Store {
  static async open() {
    const request = indexedDB.open('lora-e220', 1);
    request.onupgradeneeded = () => request.result.createObjectStore('rows', { autoIncrement: true });
    const store = new Store();
    store.db = await done(request);
    return store;
  }
  #rows(mode) { return this.db.transaction('rows', mode).objectStore('rows'); }
  add(row) { return done(this.#rows('readwrite').add(row)); }
  all() { return done(this.#rows('readonly').getAll()); }
  count() { return done(this.#rows('readonly').count()); }
  clear() { return done(this.#rows('readwrite').clear()); }
}

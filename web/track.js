// What a walk needs: how many beacons arrive, where the phone is, and a record that outlives
// the page. The record holds positions, so it stays in this browser (IndexedDB).

// `e220 beacon send`: one every 2 s on average, give or take 10%.
const PERIOD_MS = 2000, SHORTEST_MS = 1500, WINDOW_MS = 60_000;

export class Beacons {
  received = 0;
  missed = 0; // known only when the next one arrives
  last = null;
  #first = 0;
  #times = [];

  add(now, seq) {
    if (this.last) {
      const step = (seq - this.last.seq) & 0xffff;
      if (step === 0) return;
      // More than can have been sent since: the sender was started again, with other numbers.
      if (step <= (now - this.last.at) / SHORTEST_MS + 3) this.missed += step - 1;
    } else this.#first = now;
    this.received++;
    this.last = { at: now, seq };
    this.#times.push(now);
  }

  // Share of the last minute's beacons that arrived, silence included. null before the first.
  rate(now) {
    if (!this.last) return null;
    this.#times = this.#times.filter(t => t > now - WINDOW_MS);
    const time = Math.min(WINDOW_MS, now - this.#first + PERIOD_MS);
    return Math.min(1, this.#times.length * PERIOD_MS / time);
  }
}

// When to send which beacon, as `e220 beacon send` does.
export class Sender {
  sent = 0;
  seq = Math.floor(Math.random() * 0x10000);
  #next = 0;
  constructor(random = Math.random) { this.random = random; }

  due(now) { return now >= this.#next; }
  done(now) {
    this.sent++;
    this.#next = now + PERIOD_MS * (0.9 + 0.2 * this.random());
    const seq = this.seq;
    this.seq = (seq + 1) & 0xffff;
    return seq;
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
  start(at, me, peer, seq) { this.sent++; this.waiting = { at, me, peer, seq }; }
  // The round trip in ms if this is the answer we wait for.
  answer(at, from, to, seq) {
    const w = this.waiting;
    if (!w || w.peer !== from || w.me !== to || w.seq !== seq) return null;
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

//! What `net` does itself on the radio, below IP: it answers pings, as a
//! kernel answers ARP, and sends pings and beacons for `e220 loraping`.
//!
//! That asks over a Unix socket, one line for one job, which ends when either
//! side hangs up:
//!
//! ```text
//! ping TO COUNT EVERY_MS      pong N MS HERE THERE | lost N | busy N  (dBm, 0: unknown)
//! beacon VALUE EVERY_MS SEQ   sent SEQ UNIX_MS, or busy, refused, unknown
//! listen                      heard UNIX_MS RSSI HEX | damaged UNIX_MS HEX | noise UNIX_MS DBM
//! watch                       ping FROM SEQ RSSI COUNT | text FROM SEQ RSSI HEX |
//!                             bench FROM RECEIVED SENT RSSI
//! ```
//!
//! Text packets are confirmed only while someone watches, who gets them. While
//! someone listens, this station sends nothing at all: it would be deaf
//! meanwhile.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use e220::beacon::{Beacon, MAX};
use e220::protocol::{EVERYONE, Kind, Packet, SHORT_KNOWN, SIX_KNOWN, Text, turn_ms};
use e220::{Frame, BROADCAST};

use super::bench::Run;
use crate::beacon::interval;
use crate::logs::unix_ms;
use crate::{hex, level, random, unix, Result};

/// An answer that couldn't go out by then would come too late.
const ANSWER_AGE_MS: u64 = 1500;
/// For the answer to our ping. The other side may be sending.
pub const WAIT_MS: u64 = 3000;
/// Each question about the noise loses the packet that is arriving just then:
/// about 1 in 200 at this pace.
const ASK_MS: u64 = 60_000;
/// Right after a beacon none can be lost, so then more often.
const ASK_AFTER_BEACON_MS: u64 = 10_000;
/// All that a client may say.
const REQUEST_MAX: usize = 100;
/// More at a time are turned away: each takes a file and a look per round.
const MAX_CLIENTS: usize = 32;

/// Something to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Pong,
    Ping(u32),
    Beacon(u32),
    /// Our own, to this station.
    Probe(u8),
}

#[derive(Debug)]
enum Job {
    /// `done` of `count` pings were sent; `first` is the number of the first.
    Ping { to: u8, count: u16, every: u64, first: u16, done: u16, next: u64, waiting: Option<u64>, asking: bool },
    /// `sending`: since this Unix time, until the modem tells the result.
    Beacon { value: u8, every: u64, seq: u16, next: u64, sending: Option<u64> },
    Listen,
    Watch,
}

struct Client {
    id: u32,
    stream: UnixStream,
    request: Vec<u8>,
    job: Option<Job>,
    gone: bool,
}

impl Client {
    fn tell(&mut self, line: String) {
        // One that doesn't read can't hold up the radio.
        self.gone |= self.stream.write_all(format!("{line}\n").as_bytes()).is_err();
    }

    fn read(&mut self, now: u64) {
        let mut buf = [0; 256];
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => self.gone = true,
                Ok(n) => {
                    self.request.extend(&buf[..n]);
                    let end = self.request.iter().position(|&b| b == b'\n');
                    if let Some(end) = end.filter(|_| self.job.is_none()) {
                        let line = String::from_utf8_lossy(&self.request[..end]).into_owned();
                        self.job = parse(&line, now);
                    }
                    // One who goes on talking would keep us from the radio.
                    if self.job.is_none() && end.is_some() || self.request.len() > REQUEST_MAX {
                        self.tell("error bad request".into());
                        self.gone = true;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(_) => self.gone = true,
            }
            if self.gone {
                return;
            }
        }
    }
}

fn parse(line: &str, now: u64) -> Option<Job> {
    let mut words = line.split(' ');
    let kind = words.next()?;
    let n = words.map(|w| w.parse().ok()).collect::<Option<Vec<u32>>>()?;
    let short = |n: u32| u16::try_from(n).ok();
    match (kind, &n[..]) {
        ("ping", &[to @ 1..=254, count @ 1..=65535, every @ 1000..=3_600_000]) => Some(Job::Ping {
            to: to as u8,
            count: short(count)?,
            every: every as u64,
            first: random() as u16,
            done: 0,
            next: now,
            waiting: None,
            asking: false,
        }),
        ("beacon", &[value, every @ 1000..=3_600_000, seq]) if value <= MAX as u32 => {
            Some(Job::Beacon { value: value as u8, every: every as u64, seq: short(seq)?, next: now, sending: None })
        }
        ("listen", []) => Some(Job::Listen),
        ("watch", []) => Some(Job::Watch),
        _ => None,
    }
}

pub struct L2 {
    me: u8,
    socket: Option<(UnixListener, PathBuf)>,
    clients: Vec<Client>,
    /// When to send each, in that order.
    pongs: VecDeque<(u64, Packet)>,
    /// Pings received.
    count: u16,
    last_id: u32,
    /// When to ask for the noise, for those who listen, and when that was.
    ask_at: u64,
    asked_at: Option<u64>,
}

impl L2 {
    pub fn new(me: u8, path: Option<String>) -> Result<Self> {
        let open = |path: String| -> Result<_> {
            let path = PathBuf::from(path);
            // One left behind by an earlier run: nobody answers there.
            if UnixStream::connect(&path).is_err_and(|e| e.kind() == ErrorKind::ConnectionRefused) {
                std::fs::remove_file(&path)?;
            }
            let listener = UnixListener::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            listener.set_nonblocking(true)?;
            Ok((listener, path))
        };
        let socket = path.map(open).transpose()?;
        Ok(Self { me, socket, clients: vec![], pongs: VecDeque::new(), count: 0, last_id: 0, ask_at: 0, asked_at: None })
    }

    pub fn fds(&self) -> impl Iterator<Item = RawFd> + '_ {
        let listener = self.socket.iter().map(|s| s.0.as_raw_fd());
        listener.chain(self.clients.iter().map(|c| c.stream.as_raw_fd()))
    }

    /// Takes new requests, and forgets who has hung up.
    pub fn serve(&mut self, now: u64) {
        while let Some(Ok((stream, _))) = self.socket.as_ref().map(|s| s.0.accept()) {
            if stream.set_nonblocking(true).is_ok() {
                self.last_id += 1;
                let mut c = Client { id: self.last_id, stream, request: vec![], job: None, gone: false };
                if self.clients.len() < MAX_CLIENTS {
                    self.clients.push(c);
                } else {
                    c.tell("error too many connections".into());
                }
            }
        }
        self.clients.iter_mut().for_each(|c| c.read(now));
        self.clients.retain(|c| !c.gone);
        if self.listening() {
            self.pongs.clear();
            for c in self.clients.iter_mut().filter(|c| matches!(c.job, Some(Job::Ping { .. } | Job::Beacon { .. }))) {
                c.tell("error someone listens, so nothing is sent".into());
                c.gone = true;
            }
            self.clients.retain(|c| !c.gone);
        }
        self.pongs.retain(|p| now < p.0 + ANSWER_AGE_MS);
    }

    pub fn listening(&self) -> bool {
        self.clients.iter().any(|c| matches!(c.job, Some(Job::Listen)))
    }

    fn tell_listeners(&mut self, line: &str) {
        for c in self.clients.iter_mut().filter(|c| matches!(c.job, Some(Job::Listen))) {
            c.tell(line.into());
        }
    }

    /// Everything that comes in, for those who listen.
    pub fn heard(&mut self, frame: &Frame, now: u64) {
        let at = unix_ms();
        match frame {
            Frame::Packet(p) => {
                self.tell_listeners(&format!("heard {at} {} {}", p.rssi.unwrap_or(0), hex(&p.data).replace(' ', "")));
                if Beacon::decode(&p.data).is_some() && self.asked_at.is_none_or(|a| now >= a + ASK_AFTER_BEACON_MS) {
                    self.ask_at = now;
                }
            }
            Frame::Damaged(b) => self.tell_listeners(&format!("damaged {at} {}", hex(b).replace(' ', ""))),
        }
    }

    /// Whether anyone is there to be told.
    fn tell_watchers(&mut self, line: &str) -> bool {
        let mut told = false;
        for c in self.clients.iter_mut().filter(|c| matches!(c.job, Some(Job::Watch))) {
            c.tell(line.into());
            told |= !c.gone;
        }
        told
    }

    /// A text packet. Repeats are confirmed, too: the first answer got lost.
    pub fn text(&mut self, t: &Text, rssi: Option<i16>, now: u64) {
        let line = format!("text {} {} {} {}", t.from, t.seq, rssi.unwrap_or(0), hex(t.text.as_bytes()).replace(' ', ""));
        if t.to == self.me && self.tell_watchers(&line) {
            let (from, to) = (self.me, t.from);
            let ack = Packet { kind: Kind::Ack, from, to, seq: t.seq, unix: 0, home_rssi: rssi, home_count: 0 };
            self.pongs.push_front((now, ack));
        }
    }

    /// A throughput test is over.
    pub fn bench(&mut self, r: &Run) {
        println!("throughput test from {}: {} received, {} sent, {}", r.from, r.received, r.sent, level(r.rssi));
        self.tell_watchers(&format!("bench {} {} {} {}", r.from, r.received, r.sent, r.rssi.unwrap_or(0)));
    }

    pub fn wants_noise(&self, now: u64) -> bool {
        self.listening() && now >= self.ask_at
    }

    pub fn noise_asked(&mut self, now: u64) {
        self.ask_at = now + ASK_MS;
        self.asked_at = Some(now);
    }

    pub fn noise(&mut self, dbm: i16) {
        self.tell_listeners(&format!("noise {} {dbm}", unix_ms()));
    }

    pub fn received(&mut self, p: &Packet, rssi: Option<i16>, now: u64) {
        let everyone = p.to == EVERYONE && p.kind == Kind::Ping;
        if p.to != self.me && !everyone {
            return;
        }
        match p.kind {
            Kind::Ping => {
                self.count = self.count.wrapping_add(1);
                println!("ping from {}, {}", p.from, level(rssi));
                let (from, to) = (self.me, p.from);
                // Old versions know only the first mark, and only as an answer.
                let known = [SHORT_KNOWN, SIX_KNOWN].contains(&p.home_count);
                let home_count = if known { p.home_count } else { self.count };
                let pong = Packet { kind: Kind::Pong, from, to, home_rssi: rssi, home_count, ..*p };
                let due = if everyone { now + turn_ms(self.me) } else { now };
                let at = self.pongs.partition_point(|p| p.0 <= due);
                self.pongs.insert(at, (due, pong));
                self.tell_watchers(&format!("ping {} {} {} {}", p.from, p.seq, rssi.unwrap_or(0), self.count));
            }
            Kind::Pong => {
                for c in &mut self.clients {
                    let Some(Job::Ping { to, first, done, waiting, asking, .. }) = &mut c.job else { continue };
                    if *to != p.from || first.wrapping_add(*done - (*done).min(1)) != p.seq {
                        continue;
                    }
                    if let Some(sent) = waiting.take() {
                        *asking = false;
                        let (n, there) = (*done, p.home_rssi.unwrap_or(0));
                        c.tell(format!("pong {n} {} {} {there}", now - sent, rssi.unwrap_or(0)));
                    }
                }
            }
            Kind::Ack => {}
        }
    }

    /// The next answer, with the address it goes to. These can't wait.
    pub fn answer(&self, now: u64) -> Option<(Item, u16, Vec<u8>)> {
        let (_, p) = self.pongs.front().filter(|p| now >= p.0)?;
        Some((Item::Pong, p.to as u16, Packet { unix: unix(), ..*p }.encode().to_vec()))
    }

    /// The next ping for a client: the one that is late the longest.
    pub fn client_ping(&self, now: u64) -> Option<(Item, u16, Vec<u8>)> {
        let due = self.clients.iter().filter_map(|c| match &c.job {
            Some(Job::Ping { to, count, first, done, next, waiting: None, .. }) if done < count && now >= *next => {
                Some((*next, c.id, *to, first.wrapping_add(*done)))
            }
            _ => None,
        });
        let (_, id, to, seq) = due.min()?;
        Some((Item::Ping(id), to as u16, self.ping(to, seq)))
    }

    pub fn ping(&self, to: u8, seq: u16) -> Vec<u8> {
        Packet { home_count: SIX_KNOWN, ..Packet::ping(self.me, to, seq, unix()) }.encode().to_vec()
    }

    /// The next beacon.
    pub fn beacon(&self, now: u64) -> Option<(Item, u16, Vec<u8>)> {
        let due = self.clients.iter().filter_map(|c| match c.job {
            Some(Job::Beacon { value, seq, next, sending: None, .. }) if now >= next => Some((next, c.id, value, seq)),
            _ => None,
        });
        let (_, id, value, seq) = due.min()?;
        Some((Item::Beacon(id), BROADCAST, Beacon { value, seq }.encode().to_vec()))
    }

    fn client(&mut self, id: u32) -> Option<&mut Client> {
        self.clients.iter_mut().find(|c| c.id == id)
    }

    /// The modem has taken it.
    pub fn sent(&mut self, item: Item, now: u64) {
        let id = match item {
            Item::Pong => {
                self.pongs.pop_front();
                return;
            }
            Item::Ping(id) | Item::Beacon(id) => id,
            Item::Probe(_) => return,
        };
        match self.client(id).and_then(|c| c.job.as_mut()) {
            Some(Job::Ping { every, done, next, waiting, .. }) => {
                *done += 1;
                *next = now + *every;
                *waiting = Some(now);
            }
            Some(Job::Beacon { every, next, sending, .. }) => {
                *next = now + interval(*every);
                *sending = Some(unix_ms());
            }
            Some(Job::Listen | Job::Watch) | None => {}
        }
    }

    /// What became of a beacon: sent, busy, refused or unknown.
    pub fn result(&mut self, id: u32, event: &str, now: u64) {
        let Some(c) = self.client(id) else { return };
        let Some(Job::Beacon { seq, next, sending, .. }) = &mut c.job else { return };
        let Some(at) = sending.take() else { return };
        let line = format!("{event} {seq} {at}");
        match event {
            "sent" | "unknown" => *seq = seq.wrapping_add(1),
            "busy" => *next = now + 200 + random() as u64 % 800,
            _ => {}
        }
        c.tell(line);
    }

    /// A ping without an answer. Was the channel too busy for it? Once for
    /// each; `no_answer` has to follow.
    pub fn unanswered(&mut self, now: u64) -> Option<u32> {
        self.clients.iter_mut().find_map(|c| match &mut c.job {
            Some(Job::Ping { waiting: Some(at), asking, .. }) if !*asking && now >= *at + WAIT_MS => {
                *asking = true;
                Some(c.id)
            }
            _ => None,
        })
    }

    pub fn no_answer(&mut self, id: u32, busy: bool) {
        let Some(c) = self.client(id) else { return };
        let Some(Job::Ping { done, waiting, asking, .. }) = &mut c.job else { return };
        *asking = false;
        if waiting.take().is_some() {
            let line = format!("{} {done}", if busy { "busy" } else { "lost" });
            c.tell(line);
        }
    }

    /// When there is something to do again.
    pub fn wake(&self) -> Option<u64> {
        let pong = self.pongs.front().map(|p| p.0);
        let of = |c: &Client| match &c.job {
            Some(Job::Ping { waiting: Some(at), .. }) => Some(at + WAIT_MS),
            _ => None,
        };
        let noise = self.listening().then_some(self.ask_at);
        self.clients.iter().filter_map(of).chain(noise).chain(pong).min()
    }

    /// When a ping or a beacon is due, which have to wait for their turn.
    pub fn next_due(&self) -> Option<u64> {
        let of = |c: &Client| match &c.job {
            Some(Job::Ping { count, done, next, waiting: None, .. }) if done < count => Some(*next),
            Some(Job::Beacon { next, sending: None, .. }) => Some(*next),
            _ => None,
        };
        self.clients.iter().filter_map(of).min()
    }
}

impl Drop for L2 {
    fn drop(&mut self) {
        if let Some((_, path)) = &self.socket {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn l2(name: &str) -> (L2, PathBuf) {
        let path = std::env::temp_dir().join(format!("e220-l2-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        (L2::new(2, Some(path.to_str().unwrap().into())).unwrap(), path)
    }

    fn ask(path: &PathBuf, line: &str) -> BufReader<UnixStream> {
        let mut s = UnixStream::connect(path).unwrap();
        writeln!(s, "{line}").unwrap();
        BufReader::new(s)
    }

    fn line(r: &mut BufReader<UnixStream>) -> String {
        let mut s = String::new();
        r.read_line(&mut s).unwrap();
        s.trim_end().into()
    }

    #[test]
    fn answers_by_itself() {
        let mut l2 = L2::new(2, None).unwrap();
        l2.received(&Packet::ping(3, 1, 7, 0), Some(-50), 0);
        assert!(l2.answer(0).is_none(), "not for us");
        l2.received(&Packet::ping(3, 2, 7, 0), Some(-50), 0);
        let (item, to, data) = l2.answer(0).unwrap();
        let p = Packet::decode(&data).unwrap();
        assert_eq!((item, to), (Item::Pong, 3));
        assert_eq!((p.kind, p.from, p.to, p.seq, p.home_rssi, p.home_count), (Kind::Pong, 2, 3, 7, Some(-50), 1));
        l2.sent(item, 10);
        assert!(l2.answer(10).is_none());
        l2.received(&Packet::ping(3, 2, 8, 0), None, 20);
        l2.serve(20 + ANSWER_AGE_MS);
        assert!(l2.answer(2000).is_none(), "too late");
    }

    #[test]
    fn pings_for_a_client() {
        let (mut l2, path) = l2("ping");
        let mut client = ask(&path, "ping 1 3 5000");
        l2.serve(100);
        let (item, to, data) = l2.client_ping(100).unwrap();
        let ping = Packet::decode(&data).unwrap();
        assert_eq!((to, ping.kind, ping.from, ping.to), (1, Kind::Ping, 2, 1));
        l2.sent(item, 100);
        let pong = Packet { kind: Kind::Pong, from: 1, to: 2, home_rssi: Some(-60), ..ping };
        l2.received(&Packet { seq: ping.seq.wrapping_sub(1), ..pong }, Some(-55), 500);
        l2.received(&Packet { from: 3, ..pong }, Some(-55), 500);
        l2.received(&pong, Some(-55), 800);
        l2.received(&pong, Some(-55), 900);
        assert_eq!(line(&mut client), "pong 1 700 -55 -60");

        assert!(l2.client_ping(5099).is_none());
        for (n, busy) in [(2, true), (3, false)] {
            let t = 5100 * n;
            let (item, _, _) = l2.client_ping(t).unwrap();
            l2.sent(item, t);
            assert_eq!(l2.unanswered(t + WAIT_MS - 1), None);
            let id = l2.unanswered(t + WAIT_MS).unwrap();
            assert_eq!(l2.unanswered(t + WAIT_MS), None, "asks once");
            l2.no_answer(id, busy);
            assert_eq!(line(&mut client), format!("{} {n}", if busy { "busy" } else { "lost" }));
        }
        assert!(l2.client_ping(100_000).is_none() && l2.wake().is_none() && l2.next_due().is_none(), "all sent");
        drop(client);
        l2.serve(100_000);
        assert!(l2.clients.is_empty());
        drop(l2);
        assert!(!path.exists());
    }

    #[test]
    fn beacons_until_the_client_hangs_up() {
        let (mut l2, path) = l2("beacon");
        let mut client = ask(&path, "beacon 9 2000 65535");
        l2.serve(0);
        for (event, seq) in [("busy", 65535), ("sent", 65535), ("unknown", 0), ("sent", 1)] {
            let t = l2.next_due().unwrap();
            let (item, to, data) = l2.beacon(t).unwrap();
            assert_eq!((to, Beacon::decode(&data)), (BROADCAST, Some(Beacon { value: 9, seq })));
            l2.sent(item, t);
            assert!(l2.beacon(t + 60_000).is_none(), "one at a time");
            let Item::Beacon(id) = item else { panic!() };
            l2.result(id, event, t);
            assert!(line(&mut client).starts_with(&format!("{event} {seq} ")));
        }
        drop(client);
        l2.serve(0);
        assert!(l2.beacon(u64::MAX).is_none());
    }

    #[test]
    fn silent_while_someone_listens() {
        let (mut l2, path) = l2("listen");
        let mut beacon = ask(&path, "beacon 9 2000 5");
        let mut client = ask(&path, "listen");
        l2.received(&Packet::ping(3, 2, 7, 0), Some(-50), 0);
        l2.serve(0);
        assert!(l2.answer(0).is_none() && l2.client_ping(0).is_none() && l2.beacon(0).is_none());
        assert!(line(&mut beacon).starts_with("error someone listens"));
        assert!(l2.wants_noise(0));
        l2.noise_asked(0);
        assert!(!l2.wants_noise(ASK_MS - 1));
        l2.noise(-104);
        assert!(line(&mut client).ends_with(" -104"));
        let data = Beacon { value: 9, seq: 1 }.encode().to_vec();
        l2.heard(&Frame::Packet(e220::Packet { to: None, data, rssi: Some(-130) }), ASK_AFTER_BEACON_MS);
        assert!(line(&mut client).contains(" -130 56960001"));
        assert!(l2.wants_noise(ASK_AFTER_BEACON_MS));
        drop(client);
        l2.serve(0);
        assert!(!l2.listening());
    }

    #[test]
    fn tells_who_watches() {
        let (mut l2, path) = l2("watch");
        let text = Text { from: 3, to: 2, seq: 7, text: "あ".into() };
        l2.text(&text, Some(-60), 0);
        assert!(l2.answer(0).is_none(), "nobody would get it");
        let mut client = ask(&path, "watch");
        l2.serve(0);
        l2.received(&Packet::ping(3, 2, 6, 0), Some(-50), 0);
        l2.received(&Packet::ping(3, 1, 9, 0), Some(-50), 0);
        l2.sent(Item::Pong, 0);
        l2.text(&Text { to: 1, ..text.clone() }, None, 0);
        l2.text(&text, Some(-60), 0);
        l2.bench(&Run { from: 3, received: 2, sent: 1, rssi: None });
        let ack = Packet::decode(&l2.answer(0).unwrap().2).unwrap();
        assert_eq!((ack.kind, ack.from, ack.to, ack.seq, ack.home_rssi), (Kind::Ack, 2, 3, 7, Some(-60)));
        let want = ["ping 3 6 -50 1", "text 3 7 -60 e38182", "bench 3 2 1 0"];
        assert_eq!(want, [(); 3].map(|_| line(&mut client)));
    }

    #[test]
    fn bad_requests() {
        let (mut l2, path) = l2("bad");
        for text in ["", "ping 0 1 5000", "ping 1 1 10", "ping 1", "beacon 16 2000 0", "beacon 1 2000 65536", "x 1"] {
            let mut client = ask(&path, text);
            l2.serve(0);
            assert_eq!(line(&mut client), "error bad request", "{text}");
            assert!(l2.clients.is_empty());
        }
    }

    #[test]
    fn those_who_ask_too_much() {
        let (mut l2, path) = l2("much");
        let mut talks = UnixStream::connect(&path).unwrap();
        talks.write_all(b"watch\n").unwrap();
        l2.serve(0);
        assert_eq!(l2.clients.len(), 1);
        talks.write_all(&[b'x'; 5000]).unwrap();
        l2.serve(0);
        assert_eq!(l2.clients.len(), 0);

        let mut all: Vec<_> = (0..=MAX_CLIENTS).map(|_| ask(&path, "watch")).collect();
        l2.serve(0);
        assert_eq!(l2.clients.len(), MAX_CLIENTS);
        assert_eq!(line(all.last_mut().unwrap()), "error too many connections");
    }

    #[test]
    fn the_longest_wait_goes_first() {
        let (mut l2, path) = l2("order");
        let _one = ask(&path, "ping 1 9 1000");
        l2.serve(0);
        let _three = ask(&path, "ping 3 9 1000");
        l2.serve(10);
        let (item, to, _) = l2.client_ping(20).unwrap();
        assert_eq!(to, 1);
        l2.sent(item, 20);
        let Item::Ping(id) = item else { panic!() };
        l2.no_answer(id, false);
        assert_eq!(l2.client_ping(5000).unwrap().1, 3);
    }
}

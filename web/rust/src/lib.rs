//! The radio for a web page: pipeattach's library, the same as on the computers
//! and the Tab5, and above it a small IPv4 (`ip.rs`) instead of a system's.
//! The page moves bytes between USB and [`Session`].
//!
//! The functions exported at the end are the whole interface. Data goes through
//! one buffer in each direction, so no binding generator is needed.
mod ip;

use e220::coap::{self, Answer, Exchange, Handled, Post, Server};
use e220::protocol::{Kind, Packet};
use ip::What;
use pipeattach::{kiss, Event, Interface, Link};
use std::cell::RefCell;
use std::collections::VecDeque;

/// Beacons: UDP "VALUE UNIXTIME" to everyone.
const BEACON_PORT: u16 = 5009;

/// CH340: vendor requests (request, value, index) for 115200 baud, 8N1, DTR and
/// RTS on. As in Linux's ch341.c.
pub fn ch340_setup(baud: u32) -> [(u8, u16, u16); 7] {
    let mut factor = 1_532_620_800 / baud;
    let mut divisor = 3u16;
    while factor > 0xFFF0 && divisor > 0 {
        factor >>= 3;
        divisor -= 1;
    }
    let factor = (0x10000 - factor) as u16;
    let speed = [
        (0x9A, 0x1312, factor & 0xFF00 | 0x80 | divisor),
        (0x9A, 0x0F2C, factor & 0xFF),
    ];
    [
        (0xA1, 0, 0),
        speed[0],
        speed[1],
        (0x9A, 0x2518, 0x00C3),
        (0xA1, 0x501F, 0xD90A),
        speed[0],
        (0xA4, 0xFF9F, 0),
    ]
}

/// What the page shows.
#[derive(Debug, PartialEq, Eq)]
pub enum Shown {
    Received { text: String, rssi: Option<i16> },
    /// `unix` is when it was sent, by the sender's clock.
    Beacon { from: u8, value: u8, unix: u32, rssi: Option<i16> },
    /// The answer to our ping. `there` is how strong the ping was.
    Pong { from: u8, seq: u16, there: Option<i16>, rssi: Option<i16> },
    Status { noise: i16 },
    NoStatus,
    /// What became of our message to this station.
    Said { to: u8, result: Said },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Taken,
    Refused,
    NoAnswer,
}

pub struct Session {
    link: Link,
    decoder: kiss::Decoder,
    /// The number of our dongle. 0 until the page knows it: nothing is sent then.
    me: u8,
    /// Whether the modem was asked if it is there, which comes first.
    asked: bool,
    /// Packets that the link doesn't take yet.
    waiting: VecDeque<Vec<u8>>,
    to_send: VecDeque<Vec<u8>>,
    shown: VecDeque<Shown>,
    /// The last answer to one of our pings: from whom, how strong the ping was
    /// there, and how strong this came.
    pong: Option<(u8, Option<i16>, Option<i16>)>,
    server: Server,
    message: Option<(u8, Exchange)>,
}

impl Session {
    pub fn new(seed: u16) -> Self {
        let mut s = Self {
            link: Link::new("e220", seed).expect("a name that pipeattach has"),
            decoder: Default::default(),
            me: 0,
            asked: false,
            waiting: VecDeque::new(),
            to_send: VecDeque::new(),
            shown: VecDeque::new(),
            pong: None,
            server: Server::default(),
            message: None,
        };
        s.set_me(0);
        s
    }

    /// The number of our dongle. From then on the session answers what is sent
    /// to it.
    pub fn set_me(&mut self, me: u8) {
        self.me = me;
        let [a, b, c] = ip::NET;
        self.link.interface(Interface { address: [a, b, c, me], ipv6: false, ports: None });
    }

    pub fn arrived(&mut self, now: u64, bytes: &[u8]) {
        // One by one, so that what comes out belongs to one radio packet.
        for byte in bytes {
            let mut frames = vec![];
            let decoder = &mut self.decoder;
            self.link.receive(now, &[*byte], &mut |b| decoder.feed(b, &mut |f| frames.push(f.to_vec())));
            self.collect(now, frames);
        }
    }

    /// Next bytes for USB, to be written in one go.
    pub fn to_send(&mut self) -> Option<Vec<u8>> {
        self.to_send.pop_front()
    }

    /// Takes a packet if there is nothing else to send.
    fn send(&mut self, frame: Vec<u8>) -> bool {
        let free = self.me != 0 && self.waiting.is_empty() && self.link.idle();
        if free {
            self.waiting.push_back(frame);
        }
        free
    }

    /// Pings a station. False if it is too early for another packet.
    pub fn ping(&mut self, to: u8, seq: u16) -> bool {
        let [a, b] = seq.to_be_bytes();
        !matches!(to, 0 | ip::TO_ALL) && to != self.me && self.send(ip::echo(true, self.me, to, &[0xe2, 0x20, a, b]))
    }

    /// Sends a beacon to everyone, with our number as its value. False if it is
    /// too early for another packet.
    pub fn beacon(&mut self, unix: u32) -> bool {
        let text = format!("{} {unix}\n", self.me);
        self.send(ip::udp(self.me, ip::TO_ALL, BEACON_PORT, BEACON_PORT, text.as_bytes()))
    }

    /// Sends a text as CoAP; `poll` tells what became of it. False if one is on
    /// its way, or it can't be sent.
    pub fn say(&mut self, to: u8, text: &[u8], random: u32, unix: u32) -> bool {
        let Some(text) = coap::printable(text) else { return false };
        if self.message.is_some() || self.me == 0 || self.me == to || matches!(to, 0 | ip::TO_ALL) {
            return false;
        }
        let post = Post { id: Some(random), written: unix, text };
        self.message = Some((to, Exchange::new(&post, random as u16, random >> 16)));
        true
    }

    /// Call after `arrived`, and every 50 ms or so.
    pub fn poll(&mut self, now: u64) -> Option<Shown> {
        if let Some((to, exchange)) = &mut self.message {
            let to = *to;
            if exchange.dead(now) {
                self.message = None;
                self.shown.push_back(Shown::Said { to, result: Said::NoAnswer });
            } else if exchange.due(now) && self.waiting.is_empty() {
                self.waiting.push_back(ip::udp(self.me, to, coap::PORT, coap::PORT, exchange.packet()));
                exchange.sent(now);
            }
        }
        while self.link.idle() {
            let Some(frame) = self.waiting.pop_front() else { break };
            self.link.send(now, &frame, kiss::encode(&frame));
        }
        if let Some(bytes) = self.link.next(now) {
            self.link.sent(now);
            // The question at the start stays between us and the modem.
            if self.me != 0 || !self.asked {
                self.to_send.push_back(bytes);
            }
            self.asked = true;
        }
        self.collect(now, vec![]);
        self.shown.pop_front()
    }

    /// Takes what the link has for us; `frames` came as KISS.
    fn collect(&mut self, now: u64, mut frames: Vec<Vec<u8>>) {
        let (mut heard, mut rssi) = (None, None);
        while let Some(event) = self.link.log() {
            let text = match event {
                Event::Ready(noise) => {
                    self.shown.push_back(Shown::Status { noise });
                    continue;
                }
                Event::NoAnswer => {
                    self.shown.push_back(Shown::NoStatus);
                    continue;
                }
                Event::Received { len, rssi: level, start } => {
                    rssi = level;
                    if let Some(p) = Packet::decode(&start).filter(|p| p.kind == Kind::Pong && p.to == self.me) {
                        self.pong = Some((p.from, p.home_rssi, level));
                        continue;
                    }
                    describe(len, &start)
                }
                Event::Damaged | Event::Incomplete(_) => "壊れた電波".into(),
                Event::SameNumber(n) => format!("同じ番号 {n} の局がほかにいます"),
                Event::PortClosed | Event::NotNow | Event::TooLong => continue,
            };
            heard = Some(Shown::Received { text, rssi });
        }
        frames.extend(std::iter::from_fn(|| self.link.take()));
        for frame in frames {
            if let Some(shown) = self.packet(now, &frame, rssi) {
                // Says more about the same packet.
                heard = None;
                self.shown.push_back(shown);
            }
        }
        self.shown.extend(heard);
    }

    /// An IP packet for the page.
    fn packet(&mut self, now: u64, frame: &[u8], rssi: Option<i16>) -> Option<Shown> {
        let (from, to, what) = ip::read(frame)?;
        let mine = self.me != 0 && to == self.me;
        match what {
            What::Udp { port: BEACON_PORT, data, .. } if to == ip::TO_ALL => {
                let (value, unix) = std::str::from_utf8(data).ok()?.trim().split_once(' ')?;
                let value = value.parse().ok().filter(|v| *v < 16)?;
                Some(Shown::Beacon { from, value, unix: unix.parse().ok()?, rssi })
            }
            What::Echo { request: true, body } if mine => {
                self.waiting.push_back(ip::echo(false, to, from, body));
                None
            }
            What::Echo { request: false, body: &[0xe2, 0x20, a, b, ..] } if mine => {
                let (_, there, level) = self.pong.take().filter(|p| p.0 == from).unwrap_or((from, None, rssi));
                Some(Shown::Pong { from, seq: u16::from_be_bytes([a, b]), there, rssi: level })
            }
            What::Udp { from_port, port: coap::PORT, data } if mine => self.coap(now, from, from_port, data, rssi),
            _ => None,
        }
    }

    fn coap(&mut self, now: u64, from: u8, port: u16, data: &[u8], rssi: Option<i16>) -> Option<Shown> {
        if let Some(answer) = self.message.as_ref().filter(|m| m.0 == from).and_then(|m| m.1.answer(data)) {
            self.message = None;
            let result = if answer == Answer::Taken { Said::Taken } else { Said::Refused };
            return Some(Shown::Said { to: from, result });
        }
        let status = rssi.map_or("rssi=none".into(), |r| format!("rssi={r}"));
        let [a, b, c] = ip::NET;
        let Handled::Request { reply, post } = self.server.receive(now, ([a, b, c, from], port), data, &status) else {
            return None;
        };
        if let Some(reply) = reply.filter(|_| self.waiting.len() < 8) {
            self.waiting.push_back(ip::udp(self.me, from, coap::PORT, port, &reply));
        }
        post.map(|p| Shown::Received { text: format!("{from}番から 「{}」", printable(&p.text)), rssi })
    }
}

/// `start` is the start of a radio packet, or of the same as KISS.
fn describe(len: usize, start: &[u8]) -> String {
    if let Some(p) = Packet::decode(start) {
        let what = if p.kind == Kind::Ping { "ping" } else { "pingの返事" };
        return match p.to {
            ip::TO_ALL => format!("{}番 → 全員 {what}", p.from),
            to => format!("{}番 → {to}番 {what}", p.from),
        };
    }
    // C0 00, 4 bytes of flags, IP. Escapes come before the addresses at times;
    // then only the length is shown.
    if let Some(ip) = start.strip_prefix(&[0xc0, 0, 0, 0, 8, 0]).filter(|b| b.len() >= 20 && b[12..15] == ip::NET) {
        let what = match ip[9] {
            1 => "ICMP",
            6 => "TCP",
            17 => "UDP",
            _ => "IP",
        };
        return format!("{}番 → {}番 {what} {len}バイト", ip[15], ip[19]);
    }
    let hex: Vec<_> = start.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{len}バイト: {}", hex.join(" "))
}

/// Texts come from anyone: no control characters, and none that turn the
/// writing direction.
fn printable(s: &str) -> String {
    let bad = |c: char| {
        c.is_control()
            || matches!(c, '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    s.chars().map(|c| if bad(c) { ' ' } else { c }).collect()
}

struct Page {
    session: Session,
    buffer: [u8; 1024],
    /// Length of what is in `buffer` for the page, and a number with it.
    level: i32,
}

thread_local! {
    static PAGE: RefCell<Page> =
        RefCell::new(Page { session: Session::new(0), buffer: [0; 1024], level: 0 });
}

fn page<R>(f: impl FnOnce(&mut Page) -> R) -> R {
    PAGE.with(|p| f(&mut p.borrow_mut()))
}

impl Page {
    fn put(&mut self, bytes: &[u8]) -> u32 {
        let n = bytes.len().min(self.buffer.len());
        self.buffer[..n].copy_from_slice(&bytes[..n]);
        n as u32
    }
}

/// Where the 1024 bytes of the buffer are. They don't move.
#[no_mangle]
pub extern "C" fn buffer() -> *mut u8 {
    page(|p| p.buffer.as_mut_ptr())
}

/// Forgets everything. For a dongle that was just connected; `seed` is random.
#[no_mangle]
pub extern "C" fn start(seed: u32) {
    page(|p| p.session = Session::new(seed as u16));
}

/// Request `n` for the CH340 in the buffer: request, value and index, 16 bits
/// each, little endian. 0 if there are no more.
#[no_mangle]
pub extern "C" fn setup(n: u32) -> u32 {
    let Some(&(request, value, index)) = ch340_setup(115_200).get(n as usize) else {
        return 0;
    };
    let bytes: Vec<u8> = [request as u16, value, index]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    page(|p| p.put(&bytes))
}

/// The page put `len` bytes from USB in the buffer.
#[no_mangle]
pub extern "C" fn arrived(now: f64, len: u32) {
    page(|p| {
        let n = (len as usize).min(p.buffer.len());
        p.session.arrived(now as u64, &p.buffer[..n]);
    });
}

/// Length of the next bytes for USB in the buffer, 0 if none.
#[no_mangle]
pub extern "C" fn to_send() -> u32 {
    page(|p| p.session.to_send().map_or(0, |b| p.put(&b)))
}

/// 1 if the ping is on its way, 0 if it is too early for one.
#[no_mangle]
pub extern "C" fn ping(to: u32, seq: u32) -> u32 {
    page(|p| (to < 255 && p.session.ping(to as u8, seq as u16)) as u32)
}

/// 1 if the beacon is on its way, 0 if it is too early for one.
#[no_mangle]
pub extern "C" fn beacon(unix: u32) -> u32 {
    page(|p| p.session.beacon(unix) as u32)
}

/// Our dongle's number, 1 to 254. Until then nothing is sent.
#[no_mangle]
pub extern "C" fn set_me(me: u32) {
    page(|p| p.session.set_me(if me < 255 { me as u8 } else { 0 }))
}

/// Sends the text in the buffer to a station. 1 if it is on its way.
#[no_mangle]
pub extern "C" fn say(to: u32, len: u32, random: u32, unix: u32) -> u32 {
    page(|p| {
        let n = (len as usize).min(p.buffer.len());
        (to < 255 && p.session.say(to as u8, &p.buffer[..n], random, unix)) as u32
    })
}

/// 0: nothing. 1: received, `level` is the RSSI or 0. 2: status, `level` is
/// the noise. 3: the modem doesn't answer. 4: beacon, the text is who sent it,
/// its value and when, `level` as for 1. 5: answer to our ping, the text is from
/// whom, its number, and how strong the ping was there (0: unknown).
/// 6: what became of our text: to whom, and 1 taken, 2 refused, 0 no answer.
#[no_mangle]
pub extern "C" fn poll(now: f64) -> u32 {
    page(|p| {
        let (kind, level, text) = match p.session.poll(now as u64) {
            None => return 0,
            Some(Shown::Received { text, rssi }) => (1, rssi.unwrap_or(0), text),
            Some(Shown::Beacon { from, value, unix, rssi }) => {
                (4, rssi.unwrap_or(0), format!("{from} {value} {unix}"))
            }
            Some(Shown::Pong { from, seq, there, rssi }) => {
                (5, rssi.unwrap_or(0), format!("{from} {seq} {}", there.unwrap_or(0)))
            }
            Some(Shown::Status { noise }) => (2, noise, String::new()),
            Some(Shown::NoStatus) => (3, 0, String::new()),
            Some(Shown::Said { to, result }) => {
                let result = match result {
                    Said::NoAnswer => 0,
                    Said::Taken => 1,
                    Said::Refused => 2,
                };
                (6, 0, format!("{to} {result}"))
            }
        };
        p.level = level as i32;
        let n = p.put(text.as_bytes());
        kind | n << 8
    })
}

#[no_mangle]
pub extern "C" fn level() -> i32 {
    page(|p| p.level)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the modem hands over what another one was given, with -57 dBm.
    fn delivered(written: &[u8]) -> Vec<u8> {
        let mut f = vec![written.len() as u8 + 1];
        f.extend(&written[..2]);
        f.extend(&written[3..]);
        f.push(0xc7);
        f.push(f.iter().fold(0, |x, b| x ^ b));
        f
    }

    /// A session whose modem has answered with -120 dBm of noise.
    fn session(me: u8) -> Session {
        let mut s = Session::new(me as u16);
        s.set_me(me);
        assert_eq!(s.poll(0), None);
        assert_eq!(s.to_send().unwrap(), [0xff, 0xff, 0xc1, 0xa0, 5]);
        let mut reply = vec![11, 0xff, 0xff, 0xc1, 0xa0, 5, 0, 0, 9, 0x88, 0xc7];
        reply.push(reply.iter().fold(0, |x, b| x ^ b));
        s.arrived(10, &reply);
        assert_eq!(s.poll(10), Some(Shown::Status { noise: -120 }));
        s
    }

    /// 20 s in which each hears the other. What was shown, and how many packets
    /// each has sent.
    fn talk(s: &mut [Session; 2], now: &mut u64) -> ([Vec<Shown>; 2], [usize; 2]) {
        let (mut shown, mut sent) = ([vec![], vec![]], [0, 0]);
        for _ in 0..400 {
            *now += 50;
            for i in [0, 1] {
                shown[i].extend(std::iter::from_fn(|| s[i].poll(*now)));
                while let Some(out) = s[i].to_send() {
                    sent[i] += 1;
                    s[1 - i].arrived(*now, &delivered(&out));
                }
            }
        }
        (shown, sent)
    }

    #[test]
    fn a_beacon_is_heard_without_a_number() {
        let mut s = [session(5), session(0)];
        assert!(s[0].beacon(1_798_493_757) && !s[0].beacon(1));
        let (shown, sent) = talk(&mut s, &mut 1000);
        assert_eq!(shown[1], [Shown::Beacon { from: 5, value: 5, unix: 1_798_493_757, rssi: Some(-57) }]);
        assert_eq!(sent, [1, 0]);
        // As a computer sends it: with an id, and without a line end.
        let text = [&[0xff, 0xff, 0, 0x83, 3, 255, 0xab, 0xcd][..], &[0x9c, 0x40, 0x13, 0x91, 0, 0], b"5 7"].concat();
        s[1].arrived(30_000, &delivered(&text));
        assert_eq!(s[1].poll(30_000), Some(Shown::Beacon { from: 3, value: 5, unix: 7, rssi: Some(-57) }));
    }

    /// The page may still have the number of another dongle.
    #[test]
    fn a_beacon_with_our_own_number_is_shown() {
        let mut s = [session(3), session(3)];
        assert!(s[0].beacon(7));
        let (shown, sent) = talk(&mut s, &mut 1000);
        assert_eq!(shown[1], [Shown::Beacon { from: 3, value: 3, unix: 7, rssi: Some(-57) }]);
        assert_eq!(sent, [1, 0]);
    }

    #[test]
    fn ping_and_answer() {
        let mut s = [session(3), session(1)];
        assert!(s[0].ping(1, 7));
        let (shown, sent) = talk(&mut s, &mut 1000);
        assert_eq!(shown[0], [Shown::Pong { from: 1, seq: 7, there: Some(-57), rssi: Some(-57) }]);
        assert_eq!(shown[1], [Shown::Received { text: "3番 → 1番 ping".into(), rssi: Some(-57) }]);
        assert_eq!(sent, [1, 1]);
        assert!(!s[0].ping(3, 8) && !s[0].ping(255, 8));
    }

    #[test]
    fn without_a_number_nothing_is_sent() {
        let mut s = [session(3), session(0)];
        assert!(!s[1].ping(3, 1) && !s[1].beacon(1) && !s[1].say(3, b"x", 1, 0));
        assert!(s[0].ping(1, 1));
        assert_eq!(talk(&mut s, &mut 1000).1[1], 0);
    }

    #[test]
    fn text() {
        let (mut s, mut now) = ([session(3), session(2)], 1000);
        assert!(s[0].say(2, "公園".as_bytes(), 0x1234_5678, 0) && !s[0].say(2, b"x", 1, 0));
        let (shown, _) = talk(&mut s, &mut now);
        assert_eq!(shown[0].last(), Some(&Shown::Said { to: 2, result: Said::Taken }));
        assert_eq!(shown[1].last(), Some(&Shown::Received { text: "3番から 「公園」".into(), rssi: Some(-57) }));

        // Nobody there.
        assert!(s[0].say(9, b"x", 1, 0));
        let end = (0..3000).find_map(|_| {
            now += 50;
            s[0].poll(now)
        });
        assert_eq!(end, Some(Shown::Said { to: 9, result: Said::NoAnswer }));
    }

    #[test]
    fn a_silent_modem_is_noted() {
        let mut s = Session::new(0);
        assert_eq!(s.poll(0), None);
        assert_eq!((s.poll(500), s.poll(1100)), (None, Some(Shown::NoStatus)));
    }

    #[test]
    fn what_is_not_ours_is_named() {
        let mut s = session(1);
        s.arrived(100, &delivered(&[0xff, 0xff, 0, 1, 0xab]));
        assert_eq!(s.poll(100), Some(Shown::Received { text: "2バイト: 01 ab".into(), rssi: Some(-57) }));
        let frame = ip::udp(4, 2, 1000, 5000, b"x");
        s.arrived(200, &delivered(&[&[0xff, 0xff, 0][..], &kiss::encode(&frame)].concat()));
        assert_eq!(s.poll(200), Some(Shown::Received { text: "4番 → 2番 UDP 36バイト".into(), rssi: Some(-57) }));
    }

    #[test]
    fn no_tricks_in_texts() {
        assert_eq!(printable("a\u{1b}[2J\n\u{202e}公園"), "a [2J  公園");
    }

    #[test]
    fn setup_for_115200() {
        let s = ch340_setup(115_200);
        assert_eq!((s[1], s[2]), ((0x9A, 0x1312, 0xCC83), (0x9A, 0x0F2C, 8)));
    }
}

//! The `e220` driver for a web page. The page moves bytes between USB and
//! [`Session`]; what they mean is decided here and in the driver.
//!
//! The functions exported at the end are the whole interface. Data goes through
//! one buffer in each direction, so no binding generator is needed.
use e220::beacon::Beacon;
use e220::coap::{self, Answer, Exchange, Handled, Post, Server};
use e220::ip::{Assembler, Piece};
use e220::protocol::{split_rssi, turn_ms, Decoder, Kind, Packet, Rx, EVERYONE, SIX_KNOWN};
use e220::sixlowpan::{self, Heard, Host};
use e220::{Config, Event, MayLosePacket, Modem, Target, Transport, BROADCAST, GAP_MS};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::convert::Infallible;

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

#[derive(Default)]
struct Usb {
    arrived: RefCell<VecDeque<u8>>,
    to_send: RefCell<VecDeque<Vec<u8>>>,
}

impl Transport for Usb {
    type Error = Infallible;

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Infallible> {
        let mut arrived = self.arrived.borrow_mut();
        let n = buf.len().min(arrived.len());
        for (b, a) in buf.iter_mut().zip(arrived.drain(..n)) {
            *b = a;
        }
        Ok(n)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Infallible> {
        self.to_send.borrow_mut().push_back(bytes.to_vec());
        Ok(())
    }

    fn wait(&mut self, _: u32) {}
}

/// What the page shows.
#[derive(Debug, PartialEq, Eq)]
pub enum Shown {
    Received { text: String, rssi: Option<i16> },
    Beacon { beacon: Beacon, rssi: Option<i16> },
    Pong { pong: Packet, rssi: Option<i16> },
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
    modem: Modem<Usb, Decoder>,
    ip: Assembler,
    /// Our IPv6. Has number 0 until the page knows better, and is silent then.
    host: Host,
    server: Server,
    message: Option<(u8, Exchange)>,
    /// Answers to pings below IP.
    pongs: VecDeque<(u64, Packet)>,
    /// Not before: the other side may still be sending.
    send_at: u64,
}

impl Session {
    /// The modem has the settings all our dongles have: see NOTES.md.
    pub fn new() -> Self {
        let config = Config::range_test(BROADCAST);
        let modem = Modem::with_framer(Usb::default(), config, Decoder::new(&config))
            .expect("our own settings");
        Self {
            modem,
            ip: Assembler::default(),
            host: Host::new(0, config.max_payload(config.channel)),
            server: Server::default(),
            message: None,
            pongs: VecDeque::new(),
            send_at: 0,
        }
    }

    pub fn arrived(&mut self, bytes: &[u8]) {
        self.modem.transport().arrived.borrow_mut().extend(bytes);
    }

    /// Next bytes for USB, to be written in one go.
    pub fn to_send(&mut self) -> Option<Vec<u8>> {
        self.modem.transport().to_send.borrow_mut().pop_front()
    }

    /// Nothing goes on the air for this.
    pub fn ask_status(&mut self, now: u64) -> bool {
        self.modem.ask_status(now, MayLosePacket).is_ok()
    }

    /// Sends a ping, below IP: `home` on the other side answers. The answer
    /// goes to `from`, so that must be our dongle's address. False if it is
    /// too early for another packet.
    pub fn ping(&mut self, now: u64, from: u8, to: u8, seq: u16, unix: u32) -> bool {
        let target = Target::Address {
            address: to as u16,
            channel: self.modem.config().channel,
        };
        let ping = Packet::ping(from, to, seq, unix).encode();
        self.modem.send(now, target, &ping).is_ok()
    }

    /// Sends a beacon to everyone; `loraping --listen` counts them. False if it
    /// is too early for another packet.
    pub fn beacon(&mut self, now: u64, value: u8, seq: u16) -> bool {
        let target = Target::Address {
            address: BROADCAST,
            channel: self.modem.config().channel,
        };
        let beacon = Beacon { value, seq }.encode();
        self.modem.send(now, target, &beacon).is_ok()
    }

    /// The number of our dongle. From then on the session answers what is sent
    /// to it.
    pub fn set_me(&mut self, me: u8) {
        self.host.set_me(me);
    }

    /// Sends a text as CoAP over IPv6; `poll` tells what became of it. False if
    /// one is on its way, or it can't be sent.
    pub fn say(&mut self, to: u8, text: &[u8], random: u32, unix: u32) -> bool {
        let Some(text) = coap::printable(text) else { return false };
        let me = self.host.me();
        if self.message.is_some() || me == 0 || me == to || matches!(to, 0 | 255) {
            return false;
        }
        let post = Post { id: Some(random), written: unix, text };
        self.message = Some((to, Exchange::new(&post, random as u16, random >> 16)));
        true
    }

    /// Sends what is due. At most one packet: then the modem is busy.
    fn send_next(&mut self, now: u64) -> Option<Shown> {
        if let Some((to, exchange)) = &mut self.message {
            if exchange.dead(now) {
                let to = *to;
                self.message = None;
                return Some(Shown::Said { to, result: Said::NoAnswer });
            }
            if exchange.due(now) && self.host.next().is_none() {
                self.host.send_udp(*to, coap::PORT, coap::PORT, exchange.packet());
                exchange.sent(now);
            }
        }
        if now < self.send_at {
            return None;
        }
        let channel = self.modem.config().channel;
        let target = |to: u8| Target::Address { address: to as u16, channel };
        if let Some((_, p)) = self.pongs.front().filter(|p| now >= p.0) {
            if self.modem.send(now, target(p.to), &p.encode()).is_ok() {
                self.pongs.pop_front();
            }
        } else if let Some((to, b)) = self.host.next() {
            if self.modem.send(now, target(to), b).is_ok() {
                self.host.sent();
            }
        }
        None
    }

    /// Call after `arrived`, and every 50 ms or so.
    pub fn poll(&mut self, now: u64) -> Option<Shown> {
        loop {
            let Some(event) = self.modem.poll(now).ok()? else { return self.send_next(now) };
            match event {
                Event::Received { item, .. } => {
                    self.send_at = now + GAP_MS;
                    return Some(self.describe(item, now));
                }
                Event::Status(s) => {
                    return Some(Shown::Status {
                        noise: s.ambient_rssi,
                    })
                }
                Event::NoStatus => return Some(Shown::NoStatus),
                Event::Sent | Event::ChannelBusy => {}
            }
        }
    }

    fn describe(&mut self, item: Rx, now: u64) -> Shown {
        let (text, rssi) = match item {
            Rx::Packet(pong, rssi) if pong.kind == Kind::Pong => return Shown::Pong { pong, rssi },
            Rx::Packet(p, rssi) => {
                let (me, all) = (self.host.me(), p.to == EVERYONE);
                if p.kind == Kind::Ping && me != 0 && (p.to == me || all) && self.pongs.len() < 4 {
                    // Says that we know IPv6, to those who ask.
                    let home_count = if p.home_count == SIX_KNOWN { SIX_KNOWN } else { 0 };
                    let due = if all { now + turn_ms(me) } else { now };
                    let pong = Packet { kind: Kind::Pong, from: me, to: p.from, home_rssi: rssi, home_count, ..p };
                    self.pongs.push_back((due, pong));
                }
                let what = match p.kind {
                    Kind::Ping => "ping",
                    Kind::Pong => "返事",
                    Kind::Ack => "受け取りの確認",
                };
                (format!("{}番 → {}番 {what} #{}", p.from, p.to, p.seq), rssi)
            }
            Rx::Text(t, rssi) => (
                format!("{}番 → {}番 「{}」", t.from, t.to, printable(&t.text)),
                rssi,
            ),
            Rx::Raw(raw) => {
                let (data, level) = split_rssi(&raw);
                if let Some(beacon) = Beacon::decode(data) {
                    return Shown::Beacon { beacon, rssi: level };
                }
                match self.host.feed(data) {
                    Heard::Other => {}
                    heard => return self.ipv6(heard, level, now),
                }
                let text = match self.ip.feed(data) {
                    Piece::Done { from, packet } => {
                        format!("{from}番から IPパケット {}バイト", packet.len())
                    }
                    Piece::More | Piece::Useless => format!("{}番から IPパケットの一部", data[2]),
                    // The short form of `ip::shorten`
                    Piece::Other if data.starts_with(b"LC") && data.len() > 5 => {
                        format!("{}番から 短縮IP {}バイト", data[2], data.len())
                    }
                    Piece::Other => {
                        let hex: Vec<_> =
                            data.iter().take(16).map(|b| format!("{b:02x}")).collect();
                        format!("{}バイト: {}", data.len(), hex.join(" "))
                    }
                };
                (text, level)
            }
        };
        Shown::Received { text, rssi }
    }
}

impl Session {
    fn ipv6(&mut self, heard: Heard, rssi: Option<i16>, now: u64) -> Shown {
        let text = match heard {
            Heard::Other => String::new(),
            Heard::Piece { from } => {
                // The rest follows right away.
                self.send_at = now + 1500;
                format!("{from}番から IPv6の一部")
            }
            Heard::Ping { from } => format!("{from}番から IPv6のping。返事を送ります"),
            Heard::Packet { from, protocol, len } => {
                let what = match protocol {
                    sixlowpan::ICMP => "ICMPv6",
                    sixlowpan::TCP => "TCP",
                    sixlowpan::UDP => "UDP",
                    _ => "パケット",
                };
                format!("{from}番から IPv6 {what} {len}バイト")
            }
            Heard::Udp { from, port, to: coap::PORT, data } => {
                if let Some((to, exchange)) = self.message.as_ref().filter(|m| m.0 == from) {
                    if let Some(answer) = exchange.answer(&data) {
                        let to = *to;
                        self.message = None;
                        let result = if answer == Answer::Taken { Said::Taken } else { Said::Refused };
                        return Shown::Said { to, result };
                    }
                }
                let status = rssi.map_or("rssi=none".into(), |r| format!("rssi={r}"));
                let mut text = format!("{from}番から IPv6 CoAP {}バイト", data.len());
                // The same names as `e220 home`: 1 for IPv6.
                let peer = ([1, 0, 0, from], port);
                if let Handled::Request { reply, post } = self.server.receive(now, peer, &data, &status) {
                    if let Some(reply) = reply {
                        self.host.send_udp(from, coap::PORT, port, &reply);
                    }
                    if let Some(post) = post {
                        text = format!("{from}番から 「{}」 (IPv6)", printable(&post.text));
                    }
                }
                text
            }
            Heard::Udp { from, to, data, .. } => {
                format!("{from}番から IPv6 UDP ポート{to} {}バイト", data.len())
            }
        };
        Shown::Received { text, rssi }
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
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
        RefCell::new(Page { session: Session::new(), buffer: [0; 1024], level: 0 });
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

/// Forgets everything. For a dongle that was just connected.
#[no_mangle]
pub extern "C" fn start() {
    page(|p| p.session = Session::new());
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
pub extern "C" fn arrived(len: u32) {
    page(|p| {
        let n = (len as usize).min(p.buffer.len());
        p.session.arrived(&p.buffer[..n]);
    });
}

/// Length of the next bytes for USB in the buffer, 0 if none.
#[no_mangle]
pub extern "C" fn to_send() -> u32 {
    page(|p| p.session.to_send().map_or(0, |b| p.put(&b)))
}

#[no_mangle]
pub extern "C" fn ask_status(now: f64) -> u32 {
    page(|p| p.session.ask_status(now as u64) as u32)
}

/// 1 if the ping is on its way, 0 if it is too early for one.
#[no_mangle]
pub extern "C" fn ping(now: f64, from: u32, to: u32, seq: u32, unix: u32) -> u32 {
    page(|p| p.session.ping(now as u64, from as u8, to as u8, seq as u16, unix) as u32)
}

/// 1 if the beacon is on its way, 0 if it is too early for one.
#[no_mangle]
pub extern "C" fn beacon(now: f64, value: u32, seq: u32) -> u32 {
    page(|p| p.session.beacon(now as u64, value as u8, seq as u16) as u32)
}

/// Our dongle's number, 1 to 254. Until then nothing is answered.
#[no_mangle]
pub extern "C" fn set_me(me: u32) {
    page(|p| p.session.set_me(if me < 255 { me as u8 } else { 0 }))
}

/// Sends the text in the buffer to a station, over IPv6. 1 if it is on its way.
#[no_mangle]
pub extern "C" fn say(to: u32, len: u32, random: u32, unix: u32) -> u32 {
    page(|p| {
        let n = (len as usize).min(p.buffer.len());
        (to < 255 && p.session.say(to as u8, &p.buffer[..n], random, unix)) as u32
    })
}

/// 0: nothing. 1: received, `level` is the RSSI or 0. 2: status, `level` is
/// the noise. 3: the modem doesn't answer. 4: beacon, the text is its value
/// and number, `level` as for 1. 5: answer to a ping, the text is who sent it,
/// to whom, its number, and how strong the ping was there (0: unknown).
/// 6: what became of our text: to whom, and 1 taken, 2 refused, 0 no answer.
#[no_mangle]
pub extern "C" fn poll(now: f64) -> u32 {
    page(|p| {
        let (kind, level, text) = match p.session.poll(now as u64) {
            None => return 0,
            Some(Shown::Received { text, rssi }) => (1, rssi.unwrap_or(0), text),
            Some(Shown::Beacon { beacon: b, rssi }) => {
                (4, rssi.unwrap_or(0), format!("{} {}", b.value, b.seq))
            }
            Some(Shown::Pong { pong: p, rssi }) => {
                let there = p.home_rssi.unwrap_or(0);
                (5, rssi.unwrap_or(0), format!("{} {} {} {there}", p.from, p.to, p.seq))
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

    fn hex(s: &str) -> Vec<u8> {
        s.split(' ')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    /// As the modem delivers it in Strict Mode, with -57 dBm.
    fn delivered(data: &[u8]) -> Vec<u8> {
        let mut f = vec![data.len() as u8 + 4, 0xFF, 0xFF];
        f.extend(data);
        f.push(0xC7);
        f.push(f.iter().fold(0, |x, b| x ^ b));
        f
    }

    fn texts(s: &mut Session, now: u64) -> Vec<String> {
        std::iter::from_fn(|| s.poll(now))
            .map(|e| match e {
                Shown::Received { text, rssi } => {
                    assert_eq!(rssi, Some(-57));
                    text
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn shows_what_arrives() {
        // From docs/protocol.md
        let ping = delivered(&hex("4c 52 11 03 01 00 01 00 00 00 00 00 00 00 36 f0"));
        let text = delivered(&hex("4c 52 13 03 01 ab cd 06 e5 85 ac e5 9c 92 4e 6a"));
        let mut s = Session::new();
        for (i, b) in ping.iter().chain(&text).enumerate() {
            s.arrived(&[*b]);
            if i + 1 == ping.len() {
                assert_eq!(texts(&mut s, 0), ["3番 → 1番 ping #1"]);
            }
        }
        assert_eq!(texts(&mut s, 0), ["3番 → 1番 「公園」"]);
        let ip = e220::ip::split(&[0x45; 300], 2, 9, 197).unwrap();
        ip.iter().for_each(|p| s.arrived(&delivered(p)));
        assert_eq!(
            texts(&mut s, 1),
            ["2番から IPパケットの一部", "2番から IPパケット 300バイト"]
        );
        s.arrived(&delivered(&[1, 0xAB]));
        assert_eq!(texts(&mut s, 2), ["2バイト: 01 ab"]);
    }

    #[test]
    fn beacon() {
        let mut s = Session::new();
        // From docs/protocol.md
        s.arrived(&delivered(&hex("56 96 12 34 0f 3d")));
        let beacon = Beacon { value: 9, seq: 0x1234 };
        assert_eq!(s.poll(0), Some(Shown::Beacon { beacon, rssi: Some(-57) }));
        // Damaged: only its bytes are shown.
        s.arrived(&delivered(&hex("56 96 12 35 0f 3d")));
        assert_eq!(texts(&mut s, 1), ["6バイト: 56 96 12 35 0f 3d"]);
    }

    #[test]
    fn sends_a_beacon() {
        let mut s = Session::new();
        assert!(s.beacon(0, 9, 0x1234));
        assert_eq!(s.to_send(), Some(hex("ff ff 00 56 96 12 34 0f 3d")));
        assert!(!s.beacon(100, 9, 0x1235), "the first is still on the air");
        assert!(s.beacon(2000, 9, 0x1235));
    }

    #[test]
    fn ping_and_answer() {
        let mut s = Session::new();
        assert!(s.ping(0, 3, 1, 1, 0));
        // To address 1 on channel 0; the packets are from docs/protocol.md
        let ping = hex("00 01 00 4c 52 11 03 01 00 01 00 00 00 00 00 00 00 36 f0");
        assert_eq!(s.to_send(), Some(ping));
        assert!(!s.ping(100, 3, 1, 2, 0), "the first is still on the air");
        s.arrived(&delivered(&hex("4c 52 12 01 03 00 01 6b 2f 2d b0 c7 00 07 4e f7")));
        let Some(Shown::Pong { pong, rssi }) = s.poll(900) else { panic!() };
        assert_eq!((pong.from, pong.to, pong.seq), (1, 3, 1));
        assert_eq!((pong.home_rssi, rssi), (Some(-57), Some(-57)));
        assert!(s.ping(5000, 3, 1, 2, 0));
    }

    #[test]
    fn status() {
        let mut s = Session::new();
        assert!(s.ask_status(1000));
        assert_eq!(s.to_send().unwrap(), [0xFF, 0xFF, 0xC1, 0xA0, 5]);
        let mut reply = vec![11, 0xFF, 0xFF, 0xC1, 0xA0, 5, 0, 0, 9, 0x88, 0xC7];
        reply.push(reply.iter().fold(0, |x, b| x ^ b));
        s.arrived(&reply);
        assert_eq!(s.poll(1010), Some(Shown::Status { noise: -120 }));
        assert!(s.ask_status(2000));
        assert_eq!(s.poll(3000), Some(Shown::NoStatus));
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

    /// Hands what one session wants to send to the other, as from station
    /// `from`; both have all the time they want.
    fn carry(a: &mut Session, b: &mut Session, now: &mut u64, all: &mut Vec<Shown>) {
        for _ in 0..200 {
            *now += 50;
            all.extend(std::iter::from_fn(|| a.poll(*now)));
            while let Some(out) = a.to_send() {
                // Address and channel come first.
                b.arrived(&delivered(&out[3..]));
            }
            all.extend(std::iter::from_fn(|| b.poll(*now)));
            while let Some(out) = b.to_send() {
                a.arrived(&delivered(&out[3..]));
            }
        }
    }

    #[test]
    fn text_over_ipv6() {
        let (mut a, mut b, mut now, mut all) = (Session::new(), Session::new(), 0, vec![]);
        assert!(!a.say(2, b"x", 1, 0), "without a number");
        a.set_me(3);
        b.set_me(2);
        assert!(a.say(2, "公園".as_bytes(), 0x1234_5678, 0) && !a.say(2, b"x", 1, 0));
        carry(&mut a, &mut b, &mut now, &mut all);
        let text = Shown::Received { text: "3番から 「公園」 (IPv6)".into(), rssi: Some(-57) };
        assert_eq!(all, [text, Shown::Said { to: 2, result: Said::Taken }]);

        // Nobody there.
        assert!(a.say(9, b"x", 1, 0));
        let end = (0..2000).find_map(|_| {
            now += 50;
            a.poll(now)
        });
        assert_eq!(end, Some(Shown::Said { to: 9, result: Said::NoAnswer }));
    }

    #[test]
    fn answers_pings_with_its_number_only() {
        let ping = Packet { home_count: SIX_KNOWN, ..Packet::ping(1, 3, 7, 0) }.encode();
        let mut s = Session::new();
        s.arrived(&delivered(&ping));
        for t in 0..100 {
            s.poll(t * 50);
        }
        assert_eq!(s.to_send(), None);
        s.set_me(3);
        s.arrived(&delivered(&ping));
        for t in 100..200 {
            s.poll(t * 50);
        }
        let pong = Packet::decode(&s.to_send().unwrap()[3..]).unwrap();
        assert_eq!((pong.kind, pong.from, pong.to, pong.seq), (Kind::Pong, 3, 1, 7));
        assert_eq!((pong.home_rssi, pong.home_count), (Some(-57), SIX_KNOWN));
    }
}

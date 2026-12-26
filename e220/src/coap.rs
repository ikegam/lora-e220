//! Text messages over CoAP (RFC 7252), UDP port 5683: what to send again and
//! when, what is a repeat, and what still waits to be delivered. The reading
//! and writing of CoAP itself is done by `coap-lite`.
//!
//! ```text
//! POST /msg   text/plain: just the text
//!             octet-stream: id (4)  time written (4, Unix, 0 unknown)  text
//! GET /status, /.well-known/core
//! ```
//!
//! The message ID of CoAP only recognizes repeats of one exchange. The id in
//! the payload stays with a message for good, across restarts of both sides.
//!
//! Anyone near can send these, and claim to be anyone. So nothing here changes
//! settings or runs anything; text is cleaned of control characters.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use coap_lite::{CoapOption, MessageClass, MessageType, Packet, RequestType, ResponseType};

use crate::protocol::{crc16, TEXT_MAX};

pub const PORT: u16 = 5683;
/// First wait for an answer, up to 1.5 times as long at random, and doubled
/// each time. The answer takes about 2 s (SF9, 125 kHz); RFC 7252 has 2 s.
pub const ACK_TIMEOUT_MS: u64 = 3500;
pub const MAX_RETRANSMIT: u32 = 2;
/// How long the same message ID means the same request (RFC 7252, 4.8.2).
const EXCHANGE_LIFETIME_MS: u64 = 247_000;
/// Requests remembered to recognize a repeat.
const RECENT: usize = 16;

const TEXT: u8 = 0;
const LINKS: u8 = 40;
const BINARY: u8 = 42;
const RESOURCES: &str = "</msg>;ct=\"0 42\",</status>;ct=0";

pub type Peer = ([u8; 4], u16);

/// The text in `data`, without control characters. None if it isn't UTF-8, is
/// empty or too long.
pub fn printable(data: &[u8]) -> Option<String> {
    let text = core::str::from_utf8(data).ok()?.trim();
    let good = !text.is_empty() && text.len() <= TEXT_MAX;
    good.then(|| text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect())
}

/// A text message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    /// None from programs that only send text.
    pub id: Option<u32>,
    /// Unix time, 0 if unknown.
    pub written: u32,
    pub text: String,
}

fn header(kind: MessageType, code: MessageClass, mid: u16) -> Packet {
    let mut p = Packet::new();
    p.header.set_version(1);
    p.header.set_type(kind);
    p.header.code = code;
    p.header.message_id = mid;
    p
}

/// A request for `path`: GET, or POST with a plain text.
pub fn request(path: &str, text: Option<&str>, mid: u16) -> Vec<u8> {
    let method = if text.is_some() { RequestType::Post } else { RequestType::Get };
    let mut p = header(MessageType::Confirmable, MessageClass::Request(method), mid);
    for part in path.split('/').filter(|s| !s.is_empty()) {
        p.add_option(CoapOption::UriPath, part.as_bytes().to_vec());
    }
    if let Some(text) = text {
        p.add_option(CoapOption::ContentFormat, Vec::new());
        p.payload.extend(text.as_bytes());
    }
    p.to_bytes().unwrap_or_default()
}

impl Post {
    /// The request for it. No token: we have one exchange at a time, and the
    /// answer comes with the acknowledgement (RFC 7252, 5.3.1).
    pub fn request(&self, mid: u16) -> Vec<u8> {
        let Some(id) = self.id else { return request("msg", Some(&self.text), mid) };
        let mut p = header(MessageType::Confirmable, MessageClass::Request(RequestType::Post), mid);
        p.add_option(CoapOption::UriPath, b"msg".to_vec());
        p.add_option(CoapOption::ContentFormat, [BINARY].to_vec());
        p.payload.extend(id.to_be_bytes());
        p.payload.extend(self.written.to_be_bytes());
        p.payload.extend(self.text.as_bytes());
        p.to_bytes().unwrap_or_default()
    }

    /// The contents of a request, or why not.
    fn from_request(p: &Packet) -> Result<Self, ResponseType> {
        let format = p.get_first_option(CoapOption::ContentFormat).map_or(&[][..], |f| f);
        let (id, written, text) = match (format, &p.payload[..]) {
            ([] | [TEXT], text) => (None, 0, text),
            ([BINARY], &[a, b, c, d, e, f, g, h, ref text @ ..]) => {
                (Some(u32::from_be_bytes([a, b, c, d])), u32::from_be_bytes([e, f, g, h]), text)
            }
            ([BINARY], _) => return Err(ResponseType::BadRequest),
            _ => return Err(ResponseType::UnsupportedContentFormat),
        };
        let text = printable(text).ok_or(ResponseType::BadRequest)?;
        Ok(Self { id, written, text })
    }
}

/// What [`Server::receive`] made of a datagram.
#[derive(Debug, PartialEq, Eq)]
pub enum Handled {
    /// No request: maybe the answer to one of ours.
    Other,
    Request {
        /// To be sent back to where it came from.
        reply: Option<Vec<u8>>,
        /// A new message. Whether its id is new, too, tells [`Seen`].
        post: Option<Post>,
    },
}

/// Answers requests.
#[derive(Default)]
pub struct Server {
    /// Sender, message ID, when, and the reply.
    recent: VecDeque<(Peer, u16, u64, Vec<u8>)>,
}

impl Server {
    /// `status` is what /status answers.
    pub fn receive(&mut self, now: u64, from: Peer, data: &[u8], status: &str) -> Handled {
        let Ok(request) = Packet::from_bytes(data) else { return Handled::Other };
        let (kind, mid) = (request.header.get_type(), request.header.message_id);
        let confirmable = kind == MessageType::Confirmable;
        if request.header.get_version() != 1 || !(confirmable || kind == MessageType::NonConfirmable) {
            return Handled::Other;
        }
        let method = match request.header.code {
            MessageClass::Request(m) => m,
            // "CoAP ping", and answers we didn't ask for.
            _ if confirmable => {
                let reset = header(MessageType::Reset, MessageClass::Empty, mid);
                return Handled::Request { reply: reset.to_bytes().ok(), post: None };
            }
            _ => return Handled::Other,
        };
        self.recent.retain(|r| now < r.2 + EXCHANGE_LIFETIME_MS);
        if let Some(r) = self.recent.iter().find(|r| (r.0, r.1) == (from, mid)) {
            return Handled::Request { reply: confirmable.then(|| r.3.clone()), post: None };
        }

        let (code, format, payload, post) = answer(&request, method, status);
        let kind = if confirmable { MessageType::Acknowledgement } else { MessageType::NonConfirmable };
        let mut reply = header(kind, MessageClass::Response(code), mid);
        reply.set_token(request.get_token().to_vec());
        if !payload.is_empty() {
            reply.add_option(CoapOption::ContentFormat, if format == TEXT { Vec::new() } else { [format].to_vec() });
            reply.payload = payload.as_bytes().to_vec();
        }
        let reply = reply.to_bytes().unwrap_or_default();
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((from, mid, now, reply.clone()));
        Handled::Request { reply: Some(reply), post }
    }
}

fn answer<'a>(
    p: &Packet,
    method: RequestType,
    status: &'a str,
) -> (ResponseType, u8, &'a str, Option<Post>) {
    // Odd numbers are critical: not to be ignored when unknown.
    let known = [CoapOption::UriHost, CoapOption::UriPort, CoapOption::UriPath].map(u16::from);
    if p.options().any(|(n, _)| n % 2 == 1 && !known.contains(n)) {
        return (ResponseType::BadOption, TEXT, "", None);
    }
    let path: Vec<&[u8]> = p.get_option(CoapOption::UriPath).into_iter().flatten().map(|v| &v[..]).collect();
    match (&path[..], method) {
        ([b"msg"], RequestType::Post) => match Post::from_request(p) {
            Ok(post) => (ResponseType::Changed, TEXT, "", Some(post)),
            Err(code) => (code, TEXT, "", None),
        },
        ([b"status"], RequestType::Get) => (ResponseType::Content, TEXT, status, None),
        ([b".well-known", b"core"], RequestType::Get) => (ResponseType::Content, LINKS, RESOURCES, None),
        ([b"msg"] | [b"status"] | [b".well-known", b"core"], _) => (ResponseType::MethodNotAllowed, TEXT, "", None),
        _ => (ResponseType::NotFound, TEXT, "", None),
    }
}

/// What the other side said to our request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Taken,
    /// It never will.
    Refused,
    /// Maybe later: it has no such service running, or trouble.
    NotNow,
}

/// The answer to one of our requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Class and detail: (2, 5) is 2.05. None if it was a reset.
    pub code: Option<(u8, u8)>,
    pub payload: Vec<u8>,
}

/// A confirmable request, sent until answered. One at a time.
#[derive(Debug, Clone)]
pub struct Exchange {
    mid: u16,
    packet: Vec<u8>,
    tries: u32,
    timeout: u64,
    /// When to send, or to give up.
    next: u64,
}

impl Exchange {
    /// `random` spreads the repeats of two sides that would otherwise collide.
    pub fn new(post: &Post, mid: u16, random: u32) -> Self {
        Self::with_packet(post.request(mid), mid, random)
    }

    /// For any request, such as from [`request`]. `mid` is the one in it.
    pub fn with_packet(packet: Vec<u8>, mid: u16, random: u32) -> Self {
        let timeout = ACK_TIMEOUT_MS + random as u64 % (ACK_TIMEOUT_MS / 2);
        Self { mid, packet, tries: 0, timeout, next: 0 }
    }

    pub fn packet(&self) -> &[u8] {
        &self.packet
    }

    pub fn tries(&self) -> u32 {
        self.tries
    }

    /// Whether to send it now.
    pub fn due(&self, now: u64) -> bool {
        self.tries <= MAX_RETRANSMIT && now >= self.next
    }

    /// Whether there is nothing left to wait for.
    pub fn dead(&self, now: u64) -> bool {
        self.tries > MAX_RETRANSMIT && now >= self.next
    }

    pub fn sent(&mut self, now: u64) {
        self.next = now + (self.timeout << self.tries);
        self.tries += 1;
    }

    /// The last one never got out: it doesn't count, and may go again at `next`.
    pub fn not_sent(&mut self, next: u64) {
        self.tries = self.tries.saturating_sub(1);
        self.next = next;
    }

    /// Reads the answer, if `data` is one to this. An empty acknowledgement
    /// only says that the answer comes later.
    pub fn reply(&self, data: &[u8]) -> Option<Reply> {
        let p = Packet::from_bytes(data).ok().filter(|p| p.header.get_version() == 1)?;
        if p.header.message_id != self.mid || self.tries == 0 {
            return None;
        }
        let code = match (p.header.get_type(), p.header.code) {
            (MessageType::Reset, _) => None,
            (MessageType::Acknowledgement, MessageClass::Response(_)) => Some((data[1] >> 5, data[1] & 31)),
            _ => return None,
        };
        Some(Reply { code, payload: p.payload })
    }

    /// Like `reply`, for a message: what became of it.
    pub fn answer(&self, data: &[u8]) -> Option<Answer> {
        Some(match self.reply(data)?.code {
            Some((2, _)) => Answer::Taken,
            Some((4, _)) => Answer::Refused,
            _ => Answer::NotNow,
        })
    }
}

/// Lines for a file, with a check that finds it cut off or damaged.
fn seal(kind: &str, lines: impl Iterator<Item = String>) -> String {
    let mut s = format!("{kind} 1\n");
    lines.for_each(|l| s += &l);
    let end = format!("end {:04x}\n", crc16(s.as_bytes()));
    s + &end
}

fn unseal<'a>(kind: &str, s: &'a str) -> Option<core::str::Lines<'a>> {
    let body = &s[..s.strip_suffix('\n')?.rfind('\n')? + 1];
    let good = s[body.len()..] == format!("end {:04x}\n", crc16(body.as_bytes()));
    let mut lines = body.lines();
    (good && lines.next()? == format!("{kind} 1")).then_some(lines)
}

/// Messages to be delivered, in order. Bounded; the caller keeps
/// [`encode`](Self::encode) in a file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outbox(VecDeque<Post>);

impl Outbox {
    pub const MAX: usize = 32;

    /// False if it is full.
    pub fn push(&mut self, id: u32, written: u32, text: String) -> bool {
        let room = self.0.len() < Self::MAX;
        if room {
            self.0.push_back(Post { id: Some(id), written, text });
        }
        room
    }

    pub fn front(&self) -> Option<&Post> {
        self.0.front()
    }

    pub fn pop(&mut self) -> Option<Post> {
        self.0.pop_front()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Post> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn encode(&self) -> String {
        seal("outbox", self.0.iter().map(|p| format!("{:08x} {} {}\n", p.id.unwrap_or(0), p.written, p.text)))
    }

    pub fn decode(s: &str) -> Option<Self> {
        let post = |l: &str| {
            let mut f = l.splitn(3, ' ');
            let id = u32::from_str_radix(f.next()?, 16).ok()?;
            let written = f.next()?.parse().ok()?;
            Some(Post { id: Some(id), written, text: printable(f.next()?.as_bytes())? })
        };
        let all: VecDeque<_> = unseal("outbox", s)?.map(post).collect::<Option<_>>()?;
        (all.len() <= Self::MAX).then_some(Self(all))
    }
}

/// Ids of messages received, to show each only once. Bounded; the caller keeps
/// [`encode`](Self::encode) in a file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Seen(VecDeque<(u8, u32)>);

impl Seen {
    pub const MAX: usize = 64;

    /// Whether this is the first time. Notes it.
    pub fn first(&mut self, from: u8, id: u32) -> bool {
        let new = !self.0.contains(&(from, id));
        if new {
            if self.0.len() == Self::MAX {
                self.0.pop_front();
            }
            self.0.push_back((from, id));
        }
        new
    }

    pub fn encode(&self) -> String {
        seal("seen", self.0.iter().map(|(from, id)| format!("{from} {id:08x}\n")))
    }

    pub fn decode(s: &str) -> Option<Self> {
        let id = |l: &str| {
            let (from, id) = l.split_once(' ')?;
            Some((from.parse().ok()?, u32::from_str_radix(id, 16).ok()?))
        };
        let all: VecDeque<_> = unseal("seen", s)?.map(id).collect::<Option<_>>()?;
        (all.len() <= Self::MAX).then_some(Self(all))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;
    use std::vec;

    const PC: Peer = ([10, 220, 0, 1], 40000);

    fn post(text: &str) -> Post {
        Post { id: Some(0x01020304), written: 1_798_254_000, text: text.into() }
    }

    fn handle(s: &mut Server, now: u64, data: &[u8]) -> (Option<Vec<u8>>, Option<Post>) {
        match s.receive(now, PC, data, "rssi=-30") {
            Handled::Request { reply, post } => (reply, post),
            Handled::Other => panic!("not a request"),
        }
    }

    #[test]
    fn bytes_of_a_message_and_its_answer() {
        let p = post("公園");
        let request = p.request(0xABCD);
        // CON POST, no token; Uri-Path "msg"; Content-Format 42.
        let mut want = vec![0x40, 0x02, 0xAB, 0xCD, 0xB3, b'm', b's', b'g', 0x11, 42, 0xFF];
        want.extend([1, 2, 3, 4, 0x6B, 0x2F, 0x2D, 0xB0]);
        want.extend("公園".as_bytes());
        assert_eq!(request, want);
        let (reply, got) = handle(&mut Server::default(), 0, &request);
        assert_eq!((reply.as_deref(), got), (Some(&[0x60, 0x44, 0xAB, 0xCD][..]), Some(p.clone())));
        let mut e = Exchange::new(&p, 0xABCD, 0);
        assert_eq!(e.answer(reply.as_ref().unwrap()), None); // not sent yet
        e.sent(0);
        assert_eq!(e.answer(&reply.unwrap()), Some(Answer::Taken));
        assert_eq!(e.answer(&[0x60, 0x44, 0xAB, 0xCE]), None);
        assert_eq!(e.answer(&[0x60, 0x80, 0xAB, 0xCD]), Some(Answer::Refused));
        assert_eq!(e.answer(&[0x60, 0xA0, 0xAB, 0xCD]), Some(Answer::NotNow));
        assert_eq!(e.answer(&[0x70, 0, 0xAB, 0xCD]), Some(Answer::NotNow));
        assert_eq!(e.answer(&[0x60, 0, 0xAB, 0xCD]), None); // the answer comes later
        assert_eq!(e.answer(&request), None);
    }

    #[test]
    fn requests_and_replies_of_any_kind() {
        let mut s = Server::default();
        let packet = request(".well-known/core", None, 9);
        assert_eq!(packet, b"\x40\x01\x00\x09\xBB.well-known\x04core");
        let mut e = Exchange::with_packet(packet.clone(), 9, 0);
        e.sent(0);
        let reply = handle(&mut s, 0, &packet).0.unwrap();
        assert_eq!(e.reply(&reply), Some(Reply { code: Some((2, 5)), payload: RESOURCES.into() }));
        assert_eq!(e.reply(&[0x70, 0, 0, 9]), Some(Reply { code: None, payload: vec![] }));
        let (_, got) = handle(&mut s, 0, &request("/msg", Some("公園"), 10));
        assert_eq!(got, Some(Post { id: None, written: 0, text: "公園".into() }));
    }

    /// The longest fits into one radio packet: 197 - 7 - 28 bytes.
    #[test]
    fn fits_one_radio_packet() {
        assert!(post(&"あ".repeat(40)).request(1).len() <= 162);
    }

    #[test]
    fn repeats_get_the_same_answer_and_no_second_message() {
        let mut s = Server::default();
        let request = post("a").request(7);
        let first = handle(&mut s, 0, &request);
        assert!(first.1.is_some());
        assert_eq!(handle(&mut s, 246_999, &request), (first.0, None));
        // Another sender may use the same number.
        let other = s.receive(1, ([10, 220, 0, 2], 40000), &request, "");
        assert!(matches!(other, Handled::Request { post: Some(_), .. }));
        assert!(handle(&mut s, 247_000, &request).1.is_some());
        for i in 0..100 {
            handle(&mut s, 247_000, &post("a").request(1000 + i));
        }
        assert_eq!(s.recent.len(), RECENT);
    }

    #[test]
    fn plain_text_and_other_requests() {
        let mut s = Server::default();
        let mut ask = |bytes: &[u8]| {
            let (reply, post) = handle(&mut s, 0, bytes);
            let reply = Packet::from_bytes(&reply.unwrap()).unwrap();
            (reply.header.get_code(), String::from_utf8(reply.payload.clone()).unwrap(), post.map(|p| (p.id, p.text)))
        };
        let none = String::new;
        // Token 01, no Content-Format.
        let r = ask(b"\x41\x02\x00\x01\x01\xB3msg\xFFhi\x1b[2J");
        assert_eq!(r, ("2.04".into(), none(), Some((None, "hi [2J".into()))));
        assert_eq!(ask(b"\x40\x01\x00\x02\xB6status"), ("2.05".into(), "rssi=-30".into(), None));
        assert_eq!(ask(b"\x40\x01\x00\x03\xBB.well-known\x04core"), ("2.05".into(), RESOURCES.into(), None));
        for (id, code, bytes) in [
            (4, "4.05", &b"\xB3msg"[..]),            // GET
            (5, "4.04", b"\xB3cfg"),
            (6, "4.04", b""),

        ] {
            let mut p = vec![0x40, 0x01, 0, id];
            p.extend(bytes);
            let got = ask(&p).0;
            assert_eq!(got, code, "{id}");
        }
        // If-Match (1) is critical, and unknown here.
        assert_eq!(ask(b"\x40\x02\x00\x08\x11a\xA3msg\xFFx").0, "4.02");
        assert_eq!(ask(b"\x40\x02\x00\x09\xB3msg\x11\x32\xFFx").0, "4.15"); // JSON
        for (id, text) in [(10, &b"\xFF\xFE"[..]), (11, b" "), (12, &[b'a'; 121])] {
            let mut p = vec![0x40, 0x02, 0, id, 0xB3, b'm', b's', b'g', 0xFF];
            p.extend(text);
            assert_eq!(ask(&p), ("4.00".into(), none(), None));
        }
        assert_eq!(ask(b"\x40\x02\x00\x0D\xB3msg\x11\x2A\xFFshort").0, "4.00");
    }

    #[test]
    fn what_is_no_request() {
        let mut s = Server::default();
        // Empty confirmable: a CoAP ping.
        assert_eq!(handle(&mut s, 0, &[0x40, 0, 1, 2]), (Some(vec![0x70, 0, 1, 2]), None));
        for other in [&[0x60, 0x44, 1, 2][..], &[0x70, 0, 1, 2], &[], &[0x40], &[0x80, 1, 1, 2], b"hello"] {
            assert_eq!(s.receive(0, PC, other, ""), Handled::Other, "{other:?}");
        }
        // Non-confirmable: answered once, not again.
        let non = b"\x50\x02\x00\x05\xB3msg\xFFx";
        let (reply, post) = handle(&mut s, 0, non);
        assert_eq!((reply.unwrap()[0] & 0x30, post.unwrap().text), (0x10, "x".to_string()));
        assert_eq!(handle(&mut s, 0, non), (None, None));
    }

    /// Whatever comes from the radio must not stop the program.
    #[test]
    fn any_bytes_are_survived() {
        let mut x = 1u32;
        let mut random = || {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as u8
        };
        let (mut s, whole) = (Server::default(), post("hello").request(1));
        let e = { let mut e = Exchange::new(&post("a"), 1, 0); e.sent(0); e };
        for i in 0..200_000 {
            let mut b: Vec<u8> = if i % 2 == 0 {
                (0..random() % 40).map(|_| random()).collect()
            } else {
                whole.clone()
            };
            if let Some(n) = b.len().checked_sub(1) {
                b[random() as usize % (n + 1)] = random();
                b.truncate(1 + random() as usize % (n + 1));
                b[0] = b[0] & 0x3F | 0x40;
            }
            s.receive(i, PC, &b, "");
            e.answer(&b);
        }
    }

    #[test]
    fn sent_again_with_growing_pauses_then_given_up() {
        let mut e = Exchange::new(&post("a"), 1, 100);
        let mut sent = vec![];
        for now in 0..60_000 {
            if e.due(now) {
                e.sent(now);
                sent.push(now);
            }
            if e.dead(now) {
                sent.push(now);
                break;
            }
        }
        assert_eq!(sent, [0, 3600, 10_800, 25_200]);
        let mut e = Exchange::new(&post("a"), 1, 0);
        for now in 0..10 {
            assert!(e.due(now * 100));
            e.sent(now * 100);
            e.not_sent(now * 100 + 100);
        }
        assert_eq!(e.tries(), 0);
    }

    #[test]
    fn queue_survives_a_file_but_not_damage() {
        let mut q = Outbox::default();
        assert_eq!(Outbox::decode(&q.encode()), Some(q.clone()));
        q.push(0xFF, 0, "end 1234 こんにちは".into());
        q.push(1, 1_798_254_000, "b".into());
        let s = q.encode();
        assert_eq!(Outbox::decode(&s), Some(q.clone()));
        for n in (0..s.len()).filter(|&n| s.is_char_boundary(n)) {
            assert_eq!(Outbox::decode(&s[..n]), None, "{n}");
        }
        assert_eq!(Outbox::decode(&s.replace("b\n", "c\n")), None);
        assert_eq!(Seen::decode(&s), None);
        assert_eq!((q.len(), q.pop().unwrap().id, q.front().unwrap().text.as_str()), (2, Some(0xFF), "b"));
        for i in 0..40 {
            q.push(i, 0, "x".into());
        }
        assert!(q.len() == Outbox::MAX && !q.push(99, 0, "x".into()));
    }

    #[test]
    fn each_id_once() {
        let mut s = Seen::default();
        assert!(s.first(1, 5) && !s.first(1, 5) && s.first(2, 5));
        let mut s = Seen::decode(&s.encode()).unwrap();
        assert!(!s.first(1, 5));
        (100..200).for_each(|i| assert!(s.first(1, i)));
        assert_eq!(Seen::decode(&s.encode()).unwrap().0.len(), Seen::MAX);
    }
}

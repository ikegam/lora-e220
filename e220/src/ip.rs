//! IPv4 over the modem: which packets may go on the air, and cutting them into
//! radio packets.
//!
//! Station N (its modem address, 1 to 254) has the IP address NET.N. One radio
//! packet is
//!
//! ```text
//! 'L' 'I'  from  id  index (bit 7: last)  data ...  CRC-16 of all before
//! ```
//!
//! The CRC is needed: at the edge of the range the modem hands out damaged
//! packets (exp/12). Nothing is repeated; that is left to TCP or the program.
//!
//! The radio has no encryption and no sender check, so [`Filter`] lets in only
//! ping and the ports it is given.

use alloc::vec::Vec;

use crate::protocol::crc16;

const HEAD: [u8; 2] = *b"LI";
/// Bytes a radio packet needs besides the data.
pub const OVERHEAD: usize = 7;
const LAST: u8 = 0x80;
/// Longest IP packet put together from pieces.
const MAX_PACKET: usize = 1500;
/// Lowest port that programs get when they don't ask for one (Linux default).
const FIRST_DYNAMIC_PORT: u16 = 32768;

const ICMP: u8 = 1;
const TCP: u8 = 6;
const UDP: u8 = 17;

/// Cuts `packet` into radio packets of at most `max` bytes. None if that is
/// too small, or the packet too long.
pub fn split(packet: &[u8], from: u8, id: u8, max: usize) -> Option<Vec<Vec<u8>>> {
    let room = max.checked_sub(OVERHEAD).filter(|&r| r > 0)?;
    let count = packet.len().div_ceil(room);
    if packet.is_empty() || packet.len() > MAX_PACKET || count > LAST as usize {
        return None;
    }
    let piece = |(i, data): (usize, &[u8])| {
        let last = if i + 1 == count { LAST } else { 0 };
        let mut b = Vec::with_capacity(data.len() + OVERHEAD);
        b.extend(HEAD);
        b.extend([from, id, i as u8 | last]);
        b.extend(data);
        b.extend(crc16(&b).to_be_bytes());
        b
    };
    Some(packet.chunks(room).enumerate().map(piece).collect())
}

/// Puts the pieces from one sender at a time together again. They come in
/// order, or not at all: a missing one costs the whole packet.
#[derive(Default)]
pub struct Assembler {
    from: u8,
    id: u8,
    next: u8,
    data: Vec<u8>,
}

/// What [`Assembler::feed`] made of a radio packet.
#[derive(Debug, PartialEq, Eq)]
pub enum Piece {
    /// Not one of ours, or damaged.
    Other,
    /// More pieces should follow right away: better not send now.
    More,
    /// A piece before it is missing.
    Useless,
    Done {
        from: u8,
        packet: Vec<u8>,
    },
}

impl Assembler {
    pub fn feed(&mut self, b: &[u8]) -> Piece {
        let Some((body, crc)) = b.split_last_chunk::<2>() else { return Piece::Other };
        let &[a, l, from, id, index, ref data @ ..] = body else { return Piece::Other };
        if [a, l] != HEAD || crc16(body) != u16::from_be_bytes(*crc) {
            return Piece::Other;
        }
        let (index, last) = (index & !LAST, index & LAST != 0);
        if index == 0 {
            (self.from, self.id, self.next) = (from, id, 0);
            self.data.clear();
        }
        if (from, id, index) != (self.from, self.id, self.next) || self.data.len() + data.len() > MAX_PACKET {
            self.next = LAST; // matches no index: waits for the next first piece
            return Piece::Useless;
        }
        self.data.extend_from_slice(data);
        if last {
            self.next = LAST;
            return Piece::Done { from, packet: core::mem::take(&mut self.data) };
        }
        self.next += 1;
        Piece::More
    }
}

/// Decides what goes on the air and what comes in.
pub struct Filter {
    pub net: [u8; 3],
    pub me: u8,
    /// UDP and TCP ports that may be used, on either side.
    pub ports: Vec<u16>,
}

struct Ip<'a> {
    source: [u8; 4],
    destination: [u8; 4],
    protocol: u8,
    data: &'a [u8],
}

impl<'a> Ip<'a> {
    fn parse(p: &'a [u8]) -> Option<Self> {
        let header = p.first_chunk::<20>()?;
        let size = (header[0] & 0xF) as usize * 4;
        let total = u16::from_be_bytes([header[2], header[3]]) as usize;
        // Only whole packets: later fragments don't show their ports.
        let fragment = u16::from_be_bytes([header[6], header[7]]) & 0x3FFF != 0;
        if header[0] >> 4 != 4 || size < 20 || total != p.len() || fragment {
            return None;
        }
        Some(Self {
            source: [header[12], header[13], header[14], header[15]],
            destination: [header[16], header[17], header[18], header[19]],
            protocol: header[9],
            data: p.get(size..)?,
        })
    }

    fn ports(&self) -> Option<(u16, u16)> {
        let &[a, b, c, d, ..] = self.data else { return None };
        matches!(self.protocol, TCP | UDP).then(|| (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])))
    }

    fn harmless_icmp(&self) -> bool {
        // Echo and its answer, unreachable, time exceeded.
        self.protocol == ICMP && matches!(self.data.first(), Some(0 | 3 | 8 | 11))
    }
}

impl Filter {
    fn ip(&self, station: u8) -> [u8; 4] {
        let [a, b, c] = self.net;
        [a, b, c, station]
    }

    /// The station this packet from the computer should go to. None for all
    /// that would only fill the air: broadcasts, multicasts, other networks.
    pub fn outgoing(&self, packet: &[u8]) -> Option<u8> {
        let p = Ip::parse(packet)?;
        let to = p.destination[3];
        let there = p.destination == self.ip(to) && !matches!(to, 0 | 255) && to != self.me;
        let port = |(s, d)| self.ports.contains(&s) || self.ports.contains(&d);
        let allowed = p.harmless_icmp() || p.ports().is_some_and(port);
        (there && p.source == self.ip(self.me) && allowed).then_some(to)
    }

    /// Whether a packet that station `from` sent may reach the computer.
    pub fn incoming(&self, from: u8, packet: &[u8]) -> bool {
        let Some(p) = Ip::parse(packet) else { return false };
        // To an open port, or an answer from one.
        let port = |(s, d)| self.ports.contains(&d) || self.ports.contains(&s) && d >= FIRST_DYNAMIC_PORT;
        p.source == self.ip(from)
            && from != self.me
            && p.destination == self.ip(self.me)
            && (p.harmless_icmp() || p.ports().is_some_and(port))
    }
}

/// Finds TCP packets the computer sends again too early: it expects an answer
/// within a second, and the radio takes longer. Sent anyway, they would run
/// into that answer.
pub struct Repeats {
    window_ms: u64,
    /// Ports, sequence and acknowledgement number, flags, length; and when.
    recent: Vec<([u8; 12], u8, usize, u64)>,
}

impl Repeats {
    pub fn new(window_ms: u64) -> Self {
        Self { window_ms, recent: Vec::new() }
    }

    /// Whether the same was sent within the window. If not, notes this one.
    pub fn check(&mut self, now_ms: u64, packet: &[u8]) -> bool {
        let Some(p) = Ip::parse(packet).filter(|p| p.protocol == TCP) else { return false };
        let (Some(&key), Some(&flags)) = (p.data.first_chunk::<12>(), p.data.get(13)) else { return false };
        self.recent.retain(|r| now_ms < r.3 + self.window_ms);
        let known = self.recent.iter().any(|r| (r.0, r.1, r.2) == (key, flags, packet.len()));
        if !known {
            self.recent.push((key, flags, packet.len(), now_ms));
        }
        known
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn ip(protocol: u8, from: u8, to: [u8; 4], data: &[u8]) -> Vec<u8> {
        let mut p = vec![0x45, 0, 0, 20 + data.len() as u8, 0, 0, 0x40, 0, 64, protocol, 0, 0, 10, 220, 0, from];
        p.extend(to);
        p.extend(data);
        p
    }

    fn udp(from: u8, to: u8, source: u16, destination: u16) -> Vec<u8> {
        let mut d = source.to_be_bytes().to_vec();
        d.extend(destination.to_be_bytes());
        ip(UDP, from, [10, 220, 0, to], &d)
    }

    const PING: &[u8] = &[8, 0, 0, 0];

    fn filter(me: u8) -> Filter {
        Filter { net: [10, 220, 0], me, ports: vec![5000] }
    }

    #[test]
    fn packets_survive_splitting() {
        for len in [1usize, 189, 190, 191, 570, 1500] {
            let packet: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let pieces = split(&packet, 2, 9, 197).unwrap();
            assert_eq!(pieces.len(), len.div_ceil(190));
            assert!(pieces.iter().all(|p| p.len() <= 197));
            let mut a = Assembler::default();
            for p in &pieces[..pieces.len() - 1] {
                assert_eq!(a.feed(p), Piece::More);
            }
            assert_eq!(a.feed(pieces.last().unwrap()), Piece::Done { from: 2, packet });
        }
        assert_eq!(split(&[], 2, 9, 197), None);
        assert_eq!(split(&[0; 1501], 2, 9, 197), None);
        assert_eq!(split(&[0; 10], 2, 9, OVERHEAD), None);
    }

    #[test]
    fn lost_repeated_and_damaged_pieces() {
        let p = split(&[7; 570], 2, 1, 197).unwrap();
        let mut a = Assembler::default();
        assert_eq!(a.feed(&p[1]), Piece::Useless);
        assert_eq!(a.feed(&p[0]), Piece::More);
        assert_eq!(a.feed(&p[2]), Piece::Useless);
        assert_eq!(a.feed(&p[1]), Piece::Useless);
        // Starts over, and doesn't deliver twice.
        assert_eq!((a.feed(&p[0]), a.feed(&p[1])), (Piece::More, Piece::More));
        assert!(matches!(a.feed(&p[2]), Piece::Done { from: 2, .. }));
        assert_eq!(a.feed(&p[2]), Piece::Useless);
        // Someone else in between.
        a.feed(&p[0]);
        assert_eq!(a.feed(&split(&[7; 570], 3, 1, 197).unwrap()[1]), Piece::Useless);
        for i in 0..p[2].len() {
            let mut bad = p[2].clone();
            bad[i] ^= 0x10;
            assert_eq!(a.feed(&bad), Piece::Other);
        }
        assert!((0..8).all(|n| a.feed(&p[0][..n]) == Piece::Other));
    }

    #[test]
    fn early_tcp_repeats_are_found() {
        let tcp = |sequence: u8, time: u8| {
            let mut d = vec![0x9C, 0x40, 0x13, 0x88, 0, 0, 0, sequence, 0, 0, 0, 0, 0x80, 2];
            d.extend([0, 0, 0, 0, 0, 0, time]);
            ip(TCP, 1, [10, 220, 0, 2], &d)
        };
        let mut r = Repeats::new(4000);
        assert!(!r.check(0, &tcp(1, 1)));
        // Same but for the time stamp.
        assert!(r.check(1000, &tcp(1, 2)));
        assert!(!r.check(1000, &tcp(2, 2)));
        assert!(!r.check(4000, &tcp(1, 3)));
        assert!(r.check(5000, &tcp(1, 4)));
        // UDP may repeat itself on purpose.
        assert!(!r.check(0, &udp(1, 2, 5000, 5000)) && !r.check(1, &udp(1, 2, 5000, 5000)));
    }

    #[test]
    fn only_useful_packets_go_out() {
        let f = filter(1);
        assert_eq!(f.outgoing(&ip(ICMP, 1, [10, 220, 0, 2], PING)), Some(2));
        assert_eq!(f.outgoing(&udp(1, 2, 40000, 5000)), Some(2));
        assert_eq!(f.outgoing(&udp(1, 2, 5000, 40000)), Some(2));
        assert_eq!(f.outgoing(&udp(1, 2, 40000, 53)), None);
        for to in [[10, 220, 0, 255], [10, 220, 0, 0], [10, 220, 0, 1], [10, 221, 0, 2], [224, 0, 0, 251]] {
            assert_eq!(f.outgoing(&ip(ICMP, 1, to, PING)), None, "{to:?}");
        }
        assert_eq!(f.outgoing(&ip(ICMP, 9, [10, 220, 0, 2], PING)), None);
        assert_eq!(f.outgoing(&[0x60; 48]), None);
    }

    #[test]
    fn only_open_ports_are_reachable() {
        let f = filter(1);
        assert!(f.incoming(2, &ip(ICMP, 2, [10, 220, 0, 1], PING)));
        assert!(f.incoming(2, &udp(2, 1, 40000, 5000)));
        assert!(f.incoming(2, &udp(2, 1, 5000, 40000)));
        // Port 22 stays closed, whatever port it comes from.
        assert!(!f.incoming(2, &udp(2, 1, 40000, 22)));
        assert!(!f.incoming(2, &udp(2, 1, 5000, 22)));
        // Sender that doesn't match, own address, not for us.
        assert!(!f.incoming(3, &ip(ICMP, 2, [10, 220, 0, 1], PING)));
        assert!(!f.incoming(1, &ip(ICMP, 1, [10, 220, 0, 1], PING)));
        assert!(!f.incoming(2, &ip(ICMP, 2, [10, 220, 0, 3], PING)));
        // ICMP redirect, a fragment, a wrong length.
        assert!(!f.incoming(2, &ip(ICMP, 2, [10, 220, 0, 1], &[5, 0, 0, 0])));
        let mut fragment = udp(2, 1, 40000, 5000);
        fragment[7] = 1;
        assert!(!f.incoming(2, &fragment));
        let mut long = udp(2, 1, 40000, 5000);
        long.push(0);
        assert!(!f.incoming(2, &long));
    }
}

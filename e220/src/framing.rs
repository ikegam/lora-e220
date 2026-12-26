//! Cutting the modem's output into received packets.

use alloc::vec::Vec;

use crate::config::Config;
use crate::xor;

/// Longest output for one packet: size, destination, 200 bytes, RSSI, checksum.
const MAX_FRAME: usize = 205;

/// Finds packets in received bytes.
pub trait Framer {
    type Item;

    fn feed(&mut self, bytes: &[u8], out: &mut dyn FnMut(Self::Item));

    /// The port has been quiet for a moment. The modem outputs a packet
    /// without pauses, so whatever is incomplete stays that way.
    fn idle(&mut self, out: &mut dyn FnMut(Self::Item));

    /// Whether part of a packet is waiting for the rest.
    fn pending(&self) -> bool;
}

/// A packet received over the radio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The address it was sent to. Only in Strict Mode.
    pub to: Option<u16>,
    pub data: Vec<u8>,
    /// In dBm, if the RSSI byte is on and tells.
    pub rssi: Option<i16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Packet(Packet),
    /// Bytes that make no valid packet, as they came.
    Damaged(Vec<u8>),
}

/// Frames any payload, as the modem's settings say.
///
/// In Strict Mode with the size on, a packet is complete with its last byte.
/// Otherwise only a pause ends it, and packets that arrive without one come
/// out joined; a payload with its own checksum, like [`crate::protocol`], can
/// do better.
pub struct Frames {
    size: bool,
    destination: bool,
    rssi: bool,
    checksum: bool,
    buf: Vec<u8>,
}

impl Frames {
    pub fn new(config: &Config) -> Self {
        let s = config.strict;
        Self {
            size: s.is_some_and(|s| s.rx_size),
            destination: s.is_some_and(|s| s.destination),
            rssi: config.rssi_byte,
            checksum: s.is_some_and(|s| s.rx_checksum),
            buf: Vec::new(),
        }
    }

    /// Bytes around the payload, without the size byte.
    fn overhead(&self) -> usize {
        2 * self.destination as usize + self.rssi as usize + self.checksum as usize
    }

    /// One whole frame.
    fn parse(&self, frame: &[u8]) -> Option<Packet> {
        if frame.len() > MAX_FRAME || self.checksum && xor(frame) != 0 {
            return None;
        }
        let mut b = &frame[self.size as usize..];
        if b.len() <= self.overhead() {
            return None;
        }
        if self.checksum {
            b = &b[..b.len() - 1];
        }
        let mut rssi = None;
        if self.rssi {
            rssi = crate::rssi(b[b.len() - 1]);
            b = &b[..b.len() - 1];
        }
        let mut to = None;
        if self.destination {
            to = Some(u16::from_be_bytes([b[0], b[1]]));
            b = &b[2..];
        }
        Some(Packet { to, data: b.to_vec(), rssi })
    }

    /// The size byte counts what follows it, checksum included. Without a
    /// checksum that is an assumption.
    fn scan_sizes(&mut self, idle: bool, out: &mut dyn FnMut(Frame)) {
        let mut pos = 0;
        while pos < self.buf.len() {
            let rest = &self.buf[pos..];
            let len = 1 + rest[0] as usize;
            let possible = (self.overhead() + 2..=MAX_FRAME).contains(&len);
            if possible && rest.len() < len && !idle {
                break;
            }
            let packet = rest.get(..len).filter(|_| possible).and_then(|f| self.parse(f));
            // After damage, look for the next packet byte by byte.
            let Some(packet) = packet else {
                pos += 1;
                continue;
            };
            if pos > 0 {
                out(Frame::Damaged(self.buf[..pos].to_vec()));
            }
            out(Frame::Packet(packet));
            self.buf.drain(..pos + len);
            pos = 0;
        }
        if pos > 0 && (idle || pos >= MAX_FRAME) {
            out(Frame::Damaged(self.buf.drain(..pos).collect()));
        }
    }
}

impl Framer for Frames {
    type Item = Frame;

    fn feed(&mut self, bytes: &[u8], out: &mut dyn FnMut(Frame)) {
        self.buf.extend_from_slice(bytes);
        if self.size {
            self.scan_sizes(false, out);
        } else if self.buf.len() > 2 * MAX_FRAME {
            out(Frame::Damaged(core::mem::take(&mut self.buf)));
        }
    }

    fn idle(&mut self, out: &mut dyn FnMut(Frame)) {
        if self.size {
            self.scan_sizes(true, out);
        } else if !self.buf.is_empty() {
            let frame = core::mem::take(&mut self.buf);
            out(self.parse(&frame).map_or(Frame::Damaged(frame), Frame::Packet));
        }
    }

    fn pending(&self) -> bool {
        !self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Strict;
    use std::vec;

    /// Feeds each chunk, then a pause.
    fn run(config: &Config, chunks: &[&[u8]]) -> Vec<Frame> {
        let mut f = Frames::new(config);
        let mut got = Vec::new();
        for c in chunks {
            f.feed(c, &mut |x| got.push(x));
        }
        f.idle(&mut |x| got.push(x));
        assert!(!f.pending());
        got
    }

    fn packet(to: Option<u16>, data: &[u8], rssi: Option<i16>) -> Frame {
        Frame::Packet(Packet { to, data: data.to_vec(), rssi })
    }

    fn strict(s: Strict) -> Config {
        Config { strict: Some(s), ..Config::new(4) }
    }

    /// The frame in exp/08.
    const HELLO: [u8; 10] = [9, 0, 4, 0x48, 0x45, 0x4C, 0x4C, 0x4F, 0, 0x4F];

    #[test]
    fn a_pause_ends_a_compatible_packet() {
        let c = Config::new(4);
        assert_eq!(run(&c, &[b"hel", b"lo\xA0"]), [packet(None, b"hello", Some(-96))]);
        let bare = Config { rssi_byte: false, ..c };
        assert_eq!(run(&bare, &[b"hello"]), [packet(None, b"hello", None)]);
        assert_eq!(run(&c, &[b"\xA0"]), [Frame::Damaged(vec![0xA0])]);
        assert!(run(&c, &[]).is_empty());
        assert!(matches!(run(&c, &[&[1; 300]])[..], [Frame::Damaged(_)]));
    }

    #[test]
    fn strict_examples() {
        let hello = packet(Some(4), b"HELLO", None);
        for i in 0..=HELLO.len() {
            assert_eq!(run(&strict(Strict::default()), &[&HELLO[..i], &HELLO[i..]]), std::slice::from_ref(&hello));
        }
        // Datasheet, section 6.13: no destination.
        let c = strict(Strict { destination: false, ..Strict::default() });
        let got = run(&c, &[&[7, 0x68, 0x65, 0x6C, 0x6C, 0x6F, 0xA6, 0xC3]]);
        assert_eq!(got, [packet(None, b"hello", Some(-90))]);
        // Without the size, a pause ends the packet.
        let c = strict(Strict { rx_size: false, ..Strict::default() });
        assert_eq!(run(&c, &[b"\0\x04A\xA0", &[4 ^ b'A' ^ 0xA0]]), [packet(Some(4), b"A", Some(-96))]);
    }

    #[test]
    fn strict_needs_no_pause() {
        let mut f = Frames::new(&strict(Strict::default()));
        let mut n = 0;
        f.feed(&[HELLO, HELLO].concat(), &mut |x| n += matches!(x, Frame::Packet(_)) as usize);
        assert_eq!((n, f.pending()), (2, false));
    }

    #[test]
    fn strict_recovers_after_damage() {
        let c = strict(Strict::default());
        for lost in 0..HELLO.len() {
            let mut bytes = HELLO.to_vec();
            bytes.remove(lost);
            bytes.extend(HELLO);
            let got = run(&c, &[&bytes]);
            assert_eq!(got.last(), Some(&packet(Some(4), b"HELLO", None)), "lost byte {lost}");
            assert!(matches!(got[0], Frame::Damaged(_)));
        }
        for bit in 0..HELLO.len() * 8 {
            let mut bytes = HELLO;
            bytes[bit / 8] ^= 1 << (bit % 8);
            assert!(run(&c, &[&bytes]).iter().all(|f| matches!(f, Frame::Damaged(_))), "bit {bit}");
        }
    }

    #[test]
    fn longest_packets() {
        let mut frame = vec![204, 0, 4];
        frame.extend([7; 200]);
        frame.push(0xA0);
        frame.push(xor(&frame));
        assert_eq!(run(&strict(Strict::default()), &[&frame]), [packet(Some(4), &[7; 200], Some(-96))]);
    }
}

//! The packet of the one-way test at the edge of the range (exp/15): 4 bits,
//! sent again and again.
//!
//! | offset | size | field                                                  |
//! |--------|------|--------------------------------------------------------|
//! | 0      | 1    | magic `56` ("V")                                       |
//! | 1      | 1    | the value (high 4 bits), all its bits flipped (low 4)  |
//! | 2      | 2    | sequence number, big-endian                            |
//! | 4      | 2    | CRC-16/CCITT-FALSE of bytes 0..4, big-endian           |
//!
//! At SF9, 4 to 6 bytes take the same time on air.

use crate::protocol::crc16;

pub const LEN: usize = 6;
const MAGIC: u8 = b'V';
/// Largest value.
pub const MAX: u8 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beacon {
    /// 0 to [`MAX`]; higher bits are not sent.
    pub value: u8,
    /// One more for each packet that went out.
    pub seq: u16,
}

impl Beacon {
    pub fn encode(&self) -> [u8; LEN] {
        let [hi, lo] = self.seq.to_be_bytes();
        let body = [MAGIC, self.value << 4 | !self.value & MAX, hi, lo];
        let [c, d] = crc16(&body).to_be_bytes();
        [body[0], body[1], body[2], body[3], c, d]
    }

    /// `b` must be the whole payload of a radio packet.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let b: [u8; LEN] = b.try_into().ok()?;
        let beacon = Self { value: b[1] >> 4, seq: u16::from_be_bytes([b[2], b[3]]) };
        (beacon.encode() == b).then_some(beacon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bandwidth, Rate};

    #[test]
    fn every_value_comes_back() {
        for value in 0..=MAX {
            for seq in [0, 1, 0x1234, 0xFFFF] {
                let beacon = Beacon { value, seq };
                assert_eq!(Beacon::decode(&beacon.encode()), Some(beacon));
            }
        }
    }

    #[test]
    fn damage_is_noticed() {
        let good = Beacon { value: 9, seq: 0x1234 }.encode();
        // Up to two wrong bits, anywhere.
        for a in 0..LEN * 8 {
            for b in 0..LEN * 8 {
                let mut bad = good;
                bad[a / 8] ^= 1 << (a % 8);
                if a != b {
                    bad[b / 8] ^= 1 << (b % 8);
                }
                assert_eq!(Beacon::decode(&bad), None, "bits {a} and {b}");
            }
        }
        assert_eq!(Beacon::decode(&good[..5]), None);
        assert_eq!(Beacon::decode(&[&good[..], &[0]].concat()), None);
    }

    #[test]
    fn time_on_air() {
        let rate = Rate::new(9, Bandwidth::Khz125).unwrap();
        assert_eq!(rate.airtime_us(LEN), 254_976);
        assert_eq!([3, 4, 5, 6, 7].map(|n| rate.airtime_us(n) / 1000), [234, 254, 254, 254, 275]);
    }
}

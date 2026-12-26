//! LoRa parameters, channels and time on air.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bandwidth {
    Khz125,
    Khz250,
    Khz500,
}

impl Bandwidth {
    pub const ALL: [Self; 3] = [Self::Khz125, Self::Khz250, Self::Khz500];

    pub fn khz(self) -> u32 {
        125 << self as u32
    }

    /// Highest channel the modem is certified for.
    pub fn max_channel(self) -> u8 {
        [37, 36, 30][self as usize]
    }

    /// First channel of the upper band, where a packet may take 400 ms and
    /// needs a pause of 10 times its length after it.
    pub fn upper_band(self) -> u8 {
        [15, 14, 13][self as usize]
    }

    /// Centre frequency in kHz.
    pub fn frequency_khz(self, channel: u8) -> u32 {
        [920_600, 920_700, 920_800][self as usize] + 200 * channel as u32
    }
}

/// Preamble symbols by bandwidth and SF. Worked out from the datasheet's times
/// for 200 bytes (table 4), which this and the formula below reproduce exactly.
const PREAMBLE: [&[u32]; 3] = [&[80, 65, 60, 45, 35], &[90, 75, 70, 55, 45, 35], &[100, 85, 80, 65, 55, 45, 35]];

/// Bytes sent besides the payload, found by fitting (exp/07). Probably the
/// address and the channel.
const HIDDEN: u32 = 3;

/// A combination of spreading factor and bandwidth that the modem has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    sf: u8,
    bandwidth: Bandwidth,
}

impl Rate {
    /// SF 5 to 9 at 125 kHz, to 10 at 250 kHz, to 11 at 500 kHz.
    pub const fn new(sf: u8, bandwidth: Bandwidth) -> Option<Self> {
        if sf >= 5 && sf <= 9 + bandwidth as u8 {
            Some(Self { sf, bandwidth })
        } else {
            None
        }
    }

    pub fn sf(self) -> u8 {
        self.sf
    }

    pub fn bandwidth(self) -> Bandwidth {
        self.bandwidth
    }

    /// The low 5 bits of register 0x02.
    pub(crate) fn code(self) -> u8 {
        (self.sf - 5) << 2 | self.bandwidth as u8
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        Self::new((code >> 2 & 7) + 5, *Bandwidth::ALL.get(code as usize & 3)?)
    }

    pub fn symbol_us(self) -> u32 {
        (1000 << self.sf) / self.bandwidth.khz()
    }

    /// Time on air of `payload` bytes, in µs. Without the carrier sense before
    /// it (at least 5 ms) and the modem's own processing.
    ///
    /// The datasheet's formula with low data rate optimisation, which costs 2
    /// bits per symbol. That the modem uses it, and the 3 extra bytes, are
    /// confirmed by measurement **for SF7/125 kHz only** (exp/07).
    pub fn airtime_us(self, payload: usize) -> u32 {
        self.on_air_us(payload as u32 + HIDDEN)
    }

    fn on_air_us(self, bytes: u32) -> u32 {
        let sf = self.sf as u32;
        // Quarter symbols: 6.25 or 4.25, and 8.
        let (sync, header) = if sf < 7 { (25, 20) } else { (17, 28) };
        let bits = 8 * bytes + 16 + header - 4 * sf;
        let payload = bits.div_ceil(4 * (sf - 2)) * 5;
        let preamble = PREAMBLE[self.bandwidth as usize][self.sf as usize - 5];
        (4 * (preamble + 8 + payload) + sync) * (self.symbol_us() / 4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Bandwidth::*;

    #[test]
    fn valid_combinations() {
        let all = |bw| (0..=20).filter(move |&sf| Rate::new(sf, bw).is_some());
        assert!(all(Khz125).eq(5..=9) && all(Khz250).eq(5..=10) && all(Khz500).eq(5..=11));
        let codes = (0..32).filter_map(|c| Some((c, Rate::from_code(c)?)));
        assert_eq!(codes.clone().count(), 18);
        assert!(codes.into_iter().all(|(c, r)| r.code() == c));
        assert_eq!(Rate::new(9, Khz125).unwrap().code(), 0b10000);
        assert_eq!(Rate::new(11, Khz500).unwrap().code(), 0b11010);
    }

    #[test]
    fn frequencies() {
        assert_eq!(Khz125.frequency_khz(37), 928_000);
        assert_eq!(Khz250.frequency_khz(36), 927_900);
        assert_eq!(Khz500.frequency_khz(30), 926_800);
    }

    /// Table 4 of the datasheet: 200 bytes, in µs.
    #[test]
    fn datasheet_times() {
        let table: [&[u32]; 3] = [
            &[196_928, 299_136, 488_704, 813_568, 1_381_376],
            &[99_744, 152_128, 249_472, 417_024, 711_168, 1_238_016],
            &[50_512, 77_344, 127_296, 213_632, 365_824, 639_488, 1_115_136],
        ];
        for (bw, times) in Bandwidth::ALL.into_iter().zip(table) {
            for (sf, &us) in (5..).zip(times) {
                assert_eq!(Rate::new(sf, bw).unwrap().on_air_us(200), us, "SF{sf} {bw:?}");
            }
        }
    }

    /// exp/07: measured time minus time on air should be the same everywhere.
    #[test]
    fn measured_steps_at_sf7() {
        let r = Rate::new(7, Khz125).unwrap();
        let measured = [
            (3..=5, 132.4),
            (6..=7, 137.6),
            (8..=10, 142.6),
            (11..=12, 147.7),
            (13..=15, 153.1),
            (16..=17, 158.6),
            (18..=20, 163.6),
            (21..=22, 168.4),
            (23..=25, 173.8),
        ];
        for (sizes, ms) in measured {
            for n in sizes {
                let rest = ms - r.airtime_us(n) as f64 / 1000.0;
                assert!((37.0..39.0).contains(&rest), "{n} bytes: {rest}");
            }
        }
    }

    /// Pings, answers and the longest text message at the range test's SF9.
    #[test]
    fn range_test_times() {
        let r = Rate::new(9, Khz125).unwrap();
        assert_eq!([16, 130].map(|n| r.airtime_us(n) / 1000), [316, 992]);
    }

    #[test]
    fn upper_band_packets_keep_to_400_ms() {
        for bw in Bandwidth::ALL {
            for r in (5..=11).filter_map(|sf| Rate::new(sf, bw)) {
                assert!(r.on_air_us(32) < 400_000, "{r:?}");
            }
        }
    }
}

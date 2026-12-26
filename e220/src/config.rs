//! The settings and their registers. Register numbers and bits are from the
//! datasheet for firmware 2.0 (Rev. 1.0.2) and its errata.

use core::fmt;

use crate::radio::Rate;

/// UART speed in normal mode. Configuration mode always has 9600.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baud {
    B1200,
    B2400,
    B4800,
    B9600,
    B19200,
    B38400,
    B57600,
    B115200,
}

impl Baud {
    pub const ALL: [Self; 8] =
        [Self::B1200, Self::B2400, Self::B4800, Self::B9600, Self::B19200, Self::B38400, Self::B57600, Self::B115200];

    pub const fn bps(self) -> u32 {
        match self {
            Self::B57600 => 57_600,
            Self::B115200 => 115_200,
            slow => 1200 << slow as u32,
        }
    }
}

/// Longest packet (sub-packet length), with the 3 bytes of address and channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketSize {
    B200,
    B128,
    B64,
    B32,
}

impl PacketSize {
    pub const ALL: [Self; 4] = [Self::B200, Self::B128, Self::B64, Self::B32];

    pub fn bytes(self) -> usize {
        [200, 128, 64, 32][self as usize]
    }
}

/// Transmission power, as the register's 4 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power(u8);

impl Power {
    pub const MAX: Self = Self(1);

    /// 0 to 13 dBm.
    pub const fn from_dbm(dbm: u8) -> Option<Self> {
        match dbm {
            13 => Some(Self(1)),
            7 => Some(Self(2)),
            0 => Some(Self(3)),
            1..=12 => Some(Self(dbm + 3)),
            _ => None,
        }
    }

    /// None for the setting 0, which may exceed the legal 13 dBm (errata).
    pub fn dbm(self) -> Option<u8> {
        match self.0 {
            0 => None,
            1 => Some(13),
            2 => Some(7),
            3 => Some(0),
            n => Some(n - 3),
        }
    }
}

/// Wake-on-radio cycle in steps of 500 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorPeriod(u8);

impl WorPeriod {
    /// 500, 1000, ... 3000.
    pub const fn from_ms(ms: u16) -> Option<Self> {
        if ms >= 500 && ms <= 3000 && ms % 500 == 0 {
            Some(Self((ms / 500 - 1) as u8))
        } else {
            None
        }
    }

    pub fn ms(self) -> u16 {
        (self.0 as u16 + 1) * 500
    }
}

/// How long AUX is low before received data comes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeDelay {
    Ms2,
    Ms512,
    Ms1024,
    None,
}

/// Strict Mode, registers 0x09 and 0x0A.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strict {
    /// Bit 7: the modem stops below 2.9 V, not only below 2.0 V.
    pub low_voltage_off: bool,
    /// Received packets carry the address they were sent to.
    pub destination: bool,
    /// The modem expects a checksum on everything sent to it. Not tried yet.
    pub tx_checksum: bool,
    pub rx_checksum: bool,
    /// Received packets start with their size.
    pub rx_size: bool,
    pub wake_delay: WakeDelay,
    /// How long to wait for a free channel: 1 to 254 are 4 ms more than the
    /// number, 255 is 5 s. 0 is refused, see [`ConfigError::CarrierSenseOff`].
    pub carrier_sense: u8,
}

impl Default for Strict {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl Strict {
    /// Size, destination and checksum on received packets, and 100 ms for a
    /// free channel. Then the modem drops the packet, which its status shows
    /// ([`crate::Status::carrier_sense_timeout`]). With 5 s, it sent 2 to 5 s
    /// late, not as soon as the channel was free (exp/08).
    pub const DEFAULT: Self = Self {
        low_voltage_off: false,
        destination: true,
        tx_checksum: false,
        rx_checksum: true,
        rx_size: true,
        wake_delay: WakeDelay::Ms2,
        carrier_sense: 0x60,
    };

    /// The setting for a time: 5 to 258 ms, or 5000.
    pub const fn carrier_sense_for(ms: u16) -> Option<u8> {
        match ms {
            5..=258 => Some((ms - 4) as u8),
            5000 => Some(255),
            _ => None,
        }
    }

    pub fn carrier_sense_ms(&self) -> u32 {
        match self.carrier_sense {
            255 => 5000,
            n => n as u32 + 4,
        }
    }

    pub(crate) fn registers(&self) -> [u8; 2] {
        let bit = |on: bool, n: u8| (on as u8) << n;
        let flags = bit(self.low_voltage_off, 7)
            | 1 << 6
            | bit(self.destination, 5)
            | bit(self.tx_checksum, 4)
            | bit(self.rx_checksum, 3)
            | bit(self.rx_size, 2)
            | self.wake_delay as u8;
        [flags, self.carrier_sense]
    }

    /// None if Strict Mode is off.
    pub(crate) fn from_registers([flags, carrier_sense]: [u8; 2]) -> Option<Self> {
        let bit = |n: u8| flags >> n & 1 == 1;
        bit(6).then(|| Self {
            low_voltage_off: bit(7),
            destination: bit(5),
            tx_checksum: bit(4),
            rx_checksum: bit(3),
            rx_size: bit(2),
            wake_delay: [WakeDelay::Ms2, WakeDelay::Ms512, WakeDelay::Ms1024, WakeDelay::None][flags as usize & 3],
            carrier_sense,
        })
    }
}

/// All settings except the encryption key, which can't be read back
/// ([`crate::Configurator::write_key`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// 0xFFFF receives everything on the channel.
    pub address: u16,
    pub baud: Baud,
    pub rate: Rate,
    pub packet_size: PacketSize,
    /// Allows asking for the ambient noise in normal mode.
    pub ambient_rssi: bool,
    pub power: Power,
    /// Channel to listen on; with fixed addressing, a packet can be sent to
    /// any other.
    pub channel: u8,
    /// Adds an RSSI byte to received packets.
    pub rssi_byte: bool,
    /// Fixed addressing: every packet starts with its destination. Otherwise
    /// ("transparent") it goes to the modem's own address and channel.
    pub fixed: bool,
    pub wor_period: WorPeriod,
    pub strict: Option<Strict>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    /// The registers hold a combination of SF and bandwidth that doesn't exist.
    Rate(u8),
    /// A register has bits that the datasheet reserves, or an unknown value.
    Unknown { register: u8, value: u8 },
    /// Above the highest channel of the bandwidth.
    Channel { max: u8 },
    /// Power setting 0 may exceed the legal limit.
    Power,
    /// Timeout 0 in Strict Mode. The datasheet calls it "no timeout", but the
    /// modem may skip the wait for a free channel (exp/08), which the radio
    /// rules require.
    CarrierSenseOff,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Rate(code) => write!(f, "no such SF and bandwidth: {code:#04x}"),
            Self::Unknown { register, value } => {
                write!(f, "register {register:#04x} has the unknown value {value:#04x}")
            }
            Self::Channel { max } => write!(f, "the highest channel is {max}"),
            Self::Power => write!(f, "power setting 0 may exceed the legal limit"),
            Self::CarrierSenseOff => {
                write!(f, "carrier sense timeout 0 may switch carrier sense off")
            }
        }
    }
}

impl core::error::Error for ConfigError {}

impl Config {
    /// 115200 baud, SF7/125 kHz, 13 dBm, channel 0, RSSI byte, fixed
    /// addressing, no Strict Mode.
    pub const fn new(address: u16) -> Self {
        Self {
            address,
            baud: Baud::B115200,
            rate: Rate::new(7, crate::Bandwidth::Khz125).unwrap(),
            packet_size: PacketSize::B200,
            ambient_rssi: true,
            power: Power::MAX,
            channel: 0,
            rssi_byte: true,
            fixed: true,
            wor_period: WorPeriod::from_ms(2000).unwrap(),
            strict: None,
        }
    }

    /// What all dongles are set to for the range test: like `new`, but SF9 for
    /// more range, and Strict Mode.
    pub const fn range_test(address: u16) -> Self {
        let rate = Rate::new(9, crate::Bandwidth::Khz125).unwrap();
        Self { rate, strict: Some(Strict::DEFAULT), ..Self::new(address) }
    }

    /// Whether these settings may be used and written.
    pub fn check(&self) -> Result<(), ConfigError> {
        self.check_channel(self.channel)?;
        if self.power.dbm().is_none() {
            return Err(ConfigError::Power);
        }
        if self.strict.is_some_and(|s| s.carrier_sense == 0) {
            return Err(ConfigError::CarrierSenseOff);
        }
        Ok(())
    }

    pub(crate) fn check_channel(&self, channel: u8) -> Result<(), ConfigError> {
        let max = self.rate.bandwidth().max_channel();
        if channel > max {
            return Err(ConfigError::Channel { max });
        }
        Ok(())
    }

    pub fn is_upper_band(&self, channel: u8) -> bool {
        channel >= self.rate.bandwidth().upper_band()
    }

    /// Longest payload on a channel: the packet size, or 32 in the upper band,
    /// less 3 bytes for address and channel. That is how the datasheet counts
    /// for 200; 32 bytes including them also just fit the 400 ms allowed there.
    pub fn max_payload(&self, channel: u8) -> usize {
        let size = self.packet_size.bytes();
        (if self.is_upper_band(channel) { size.min(32) } else { size }) - 3
    }

    /// Registers 0x00 to 0x05.
    pub fn registers(&self) -> [u8; 6] {
        let [high, low] = self.address.to_be_bytes();
        [
            high,
            low,
            (self.baud as u8) << 5 | self.rate.code(),
            (self.packet_size as u8) << 6 | (self.ambient_rssi as u8) << 5 | self.power.0,
            self.channel,
            (self.rssi_byte as u8) << 7 | (self.fixed as u8) << 6 | self.wor_period.0,
        ]
    }

    /// From registers 0x00 to 0x05, and 0x09 and 0x0A. Settings that exist
    /// but must not be used are left to [`Config::check`].
    pub fn from_registers(main: [u8; 6], strict: [u8; 2]) -> Result<Self, ConfigError> {
        let [high, low, reg0, reg1, channel, reg3] = main;
        let unknown = |register, value| Err(ConfigError::Unknown { register, value });
        if reg1 & 0x10 != 0 {
            return unknown(3, reg1);
        }
        if reg3 & 0x38 != 0 || reg3 & 7 > 5 {
            return unknown(5, reg3);
        }
        Ok(Self {
            address: u16::from_be_bytes([high, low]),
            baud: Baud::ALL[reg0 as usize >> 5],
            rate: Rate::from_code(reg0 & 31).ok_or(ConfigError::Rate(reg0 & 31))?,
            packet_size: PacketSize::ALL[reg1 as usize >> 6],
            ambient_rssi: reg1 & 0x20 != 0,
            power: Power(reg1 & 15),
            channel,
            rssi_byte: reg3 & 0x80 != 0,
            fixed: reg3 & 0x40 != 0,
            wor_period: WorPeriod(reg3 & 7),
            strict: Strict::from_registers(strict),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bandwidth;

    const OFF: [u8; 2] = [0x14, 0x0D];

    #[test]
    fn known_registers() {
        // NOTES.md: as delivered, and for the experiments.
        let c = Config::from_registers([0, 0, 0x70, 0x01, 0x0F, 0x43], OFF).unwrap();
        assert_eq!((c.baud, c.rate.sf(), c.power.dbm(), c.channel), (Baud::B9600, 9, Some(13), 15));
        assert_eq!((c.rssi_byte, c.fixed, c.wor_period.ms(), c.strict), (false, true, 2000, None));
        assert_eq!(c.registers(), [0, 0, 0x70, 0x01, 0x0F, 0x43]);
        assert_eq!(Config::new(4).registers(), [0, 4, 0xE8, 0x21, 0, 0xC3]);
        let c = Config::range_test(3);
        assert_eq!((c.registers(), c.strict.unwrap().registers()), ([0, 3, 0xF0, 0x21, 0, 0xC3], [0x6C, 0x60]));
    }

    #[test]
    fn every_register_value_survives_or_is_refused() {
        let base = Config::new(0x1234).registers();
        for register in 0..6 {
            for value in 0..=255 {
                let mut r = base;
                r[register] = value;
                if let Ok(c) = Config::from_registers(r, OFF) {
                    assert_eq!(c.registers(), r);
                }
            }
        }
        for flags in 0..=255u8 {
            let s = Strict::from_registers([flags, 9]);
            assert_eq!(s.map(|s| s.registers()), (flags & 0x40 != 0).then_some([flags, 9]));
        }
    }

    #[test]
    fn values() {
        for dbm in 0..=13 {
            assert_eq!(Power::from_dbm(dbm).unwrap().dbm(), Some(dbm));
        }
        assert_eq!((Power::from_dbm(14), Power(10).dbm()), (None, Some(7)));
        assert_eq!(Baud::ALL.map(Baud::bps), [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200]);
        assert_eq!((WorPeriod::from_ms(3000).unwrap().ms(), WorPeriod::from_ms(3500)), (3000, None));
        let s = |carrier_sense| Strict { carrier_sense, ..Strict::default() }.carrier_sense_ms();
        assert_eq!((s(0x60), s(255)), (100, 5000));
        assert!((1..=255).all(|n| Strict::carrier_sense_for(s(n) as u16) == Some(n)));
        assert_eq!([0, 4, 259].map(Strict::carrier_sense_for), [None; 3]);
    }

    #[test]
    fn unsafe_settings_are_refused() {
        let ok = Config::new(1);
        assert_eq!(ok.check(), Ok(()));
        let strict = Some(Strict { carrier_sense: 0, ..Strict::default() });
        assert_eq!(Config { strict, ..ok }.check(), Err(ConfigError::CarrierSenseOff));
        assert_eq!(Config { power: Power(0), ..ok }.check(), Err(ConfigError::Power));
        for (bw, max) in Bandwidth::ALL.into_iter().zip([37, 36, 30]) {
            let c = Config { rate: Rate::new(5, bw).unwrap(), channel: max, ..ok };
            assert_eq!(c.check(), Ok(()));
            assert_eq!(Config { channel: max + 1, ..c }.check(), Err(ConfigError::Channel { max }));
        }
    }

    #[test]
    fn payload_limits() {
        let c = Config::new(1);
        assert_eq!((c.max_payload(14), c.max_payload(15)), (197, 29));
        let c = Config { rate: Rate::new(5, Bandwidth::Khz500).unwrap(), ..c };
        assert_eq!((c.max_payload(12), c.max_payload(13)), (197, 29));
        assert_eq!(Config { packet_size: PacketSize::B64, ..c }.max_payload(0), 61);
    }
}

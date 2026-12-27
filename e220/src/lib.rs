//! Driver for the E220-900T22S(JP) LoRa modem with firmware 2.0.
//!
//! The same source runs on Linux and on ESP-IDF. Nothing here opens a port,
//! sleeps or reads a clock: the caller implements [`Transport`] and passes the
//! time in ms. The `linux` feature adds a serial port.
//!
//! - [`Modem`] sends and receives in normal mode.
//! - [`Configurator`] reads and writes the settings in configuration mode.
//! - [`beacon`] has the packet of the one-way test at the edge of the range.
//! - [`coap`] has text messages over CoAP, with a queue for those that wait.
//! - [`ip`] carries IP packets, for a network interface.
//! - [`sixlowpan`] does the same for IPv6, compressed as 6LoWPAN.
//! - [`protocol`] has the packets of the range test and text messages.
//!
//! Where a comment names `exp/NN`, the behaviour was measured on hardware and
//! is written up in the file with that number in `exp/2026-12/`.
#![no_std]
extern crate alloc;
#[cfg(any(test, all(feature = "linux", target_os = "linux")))]
extern crate std;

pub mod beacon;
pub mod coap;
mod config;
mod configurator;
mod framing;
pub mod ip;
#[cfg(all(feature = "linux", target_os = "linux"))]
pub mod linux;
mod modem;
pub mod protocol;
mod radio;
pub mod sixlowpan;
mod transport;

pub use config::{Baud, Config, ConfigError, PacketSize, Power, Strict, WakeDelay, WorPeriod};
pub use configurator::{Configurator, Module, SetupError, VERSION_22S};
pub use framing::{Frame, Framer, Frames, Packet};
pub use modem::{Error, Event, MayLosePacket, Modem, Status, Target, BROADCAST, GAP_MS};
pub use radio::{Bandwidth, Rate};
pub use transport::{Mode, ModeControl, Transport};

/// A level byte in dBm.
pub fn dbm(byte: u8) -> i16 {
    byte as i16 - 256
}

/// The RSSI byte of a packet in dBm. 0 is no real level: it comes when the
/// sender is very close (exp/08).
pub fn rssi(byte: u8) -> Option<i16> {
    (byte != 0).then(|| dbm(byte))
}

/// `dbm` as the byte the modem would report, clamped to what fits.
pub fn rssi_byte(dbm: i16) -> u8 {
    (dbm.clamp(-256, -1) + 256) as u8
}

fn xor(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |x, b| x ^ b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rssi_conversion() {
        assert_eq!((dbm(0xC7), dbm(0xFF)), (-57, -1));
        assert!((0..=255).all(|b| rssi_byte(dbm(b)) == b));
        assert_eq!(rssi_byte(10), 0xFF);
        assert_eq!((rssi(0), rssi(0xC7)), (None, Some(-57)));
    }
}

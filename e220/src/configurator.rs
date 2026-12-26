//! Reading and writing the settings, with the modem in configuration mode
//! (USB dongle: both DIP switches OFF) and the port at 9600 baud.

use alloc::vec::Vec;
use core::fmt;

use crate::config::{Config, ConfigError};
use crate::transport::Transport;
use crate::xor;

const REPLY_MS: u64 = 1000;
/// Quiet time before a command, so that it isn't mixed up with an earlier reply.
const SETTLE_MS: u64 = 30;
/// The modem needs a moment after writing.
const WRITTEN_MS: u64 = 300;
/// Registers 0x09 and 0x0A of two new dongles.
const STRICT_OFF: [u8; 2] = [0x14, 0x0D];
/// Registers of the encryption key. They can only be written.
const KEY: u8 = 0x06;
/// First of the 16 registers for a number or name of one's own.
const TAG: u8 = 0xE0;

/// Version register of the E220-900T22S(JP) with firmware 2.0. The 22L has 0x28
/// and other power settings.
pub const VERSION_22S: u8 = 0x20;

/// What a modem says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Module {
    pub version: u8,
    /// Registers 0x00 to 0x05.
    pub main: [u8; 6],
    /// Registers 0x09 and 0x0A.
    pub strict: [u8; 2],
}

impl Module {
    pub fn config(&self) -> Result<Config, ConfigError> {
        Config::from_registers(self.main, self.strict)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupError<E> {
    Transport(E),
    Config(ConfigError),
    /// No valid reply: probably not in configuration mode.
    NoReply,
    /// The modem answered with an error.
    Refused {
        register: u8,
    },
    /// Another model or firmware; nothing was written.
    Version(u8),
    /// The registers from this one on don't read back as written.
    NotWritten {
        register: u8,
    },
}

impl<E: fmt::Display> fmt::Display for SetupError<E> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Transport(e) => e.fmt(f),
            Self::Config(e) => e.fmt(f),
            Self::NoReply => f.write_str("no reply (is the modem in configuration mode?)"),
            Self::Refused { register } => write!(f, "the modem refused register {register:#04x}"),
            Self::Version(v) => write!(f, "version {v:#04x} is not an E220-900T22S(JP) with firmware 2.0"),
            Self::NotWritten { register } => write!(f, "register {register:#04x} was not written"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for SetupError<E> {}

pub struct Configurator<T, C> {
    port: T,
    clock: C,
    /// Whether the modem wants checksums on commands.
    checksum: bool,
}

impl<T: Transport, C: FnMut() -> u64> Configurator<T, C> {
    /// `clock` gives ms. Calls block, up to a few seconds.
    pub fn new(port: T, clock: C) -> Self {
        Self { port, clock, checksum: false }
    }

    pub fn into_transport(self) -> T {
        self.port
    }

    pub fn read(&mut self) -> Result<Module, SetupError<T::Error>> {
        let main = match self.command(0xC1, 0, &[0; 6]) {
            // In Strict Mode, the modem may want a checksum.
            Err(SetupError::NoReply | SetupError::Refused { .. }) => {
                self.checksum = !self.checksum;
                self.command(0xC1, 0, &[0; 6])?
            }
            other => other?,
        };
        let [version] = self.command(0xC1, 8, &[0])?;
        let [flags] = self.command(0xC1, 9, &[0])?;
        let [carrier_sense] = self.command(0xC1, 10, &[0])?;
        Ok(Module { version, main, strict: [flags, carrier_sense] })
    }

    /// Like `read`, but only for the model whose registers we know.
    fn read_known(&mut self) -> Result<Module, SetupError<T::Error>> {
        let module = self.read()?;
        if module.version != VERSION_22S {
            return Err(SetupError::Version(module.version));
        }
        Ok(module)
    }

    /// Sets the encryption key. Modems only hear others with the same one; 0 is
    /// how they are delivered. It can't be read back: success only means that
    /// the modem accepted the command. Not tried on hardware yet.
    pub fn write_key(&mut self, key: u16) -> Result<(), SetupError<T::Error>> {
        self.read_known()?;
        self.command(0xC0, KEY, &key.to_be_bytes())?;
        self.pause(WRITTEN_MS)
    }

    /// The 16 bytes for one's own use, such as a name. The modem ignores them.
    pub fn read_tag(&mut self) -> Result<[u8; 16], SetupError<T::Error>> {
        match self.command(0xC1, TAG, &[0; 16]) {
            // Perhaps not all at once, as with 0x09 and 0x0A.
            Err(SetupError::Refused { .. }) => {
                let mut tag = [0; 16];
                for (register, value) in (TAG..).zip(&mut tag) {
                    [*value] = self.command(0xC1, register, &[0])?;
                }
                Ok(tag)
            }
            other => other,
        }
    }

    /// Writes the bytes that differ, one at a time, and checks them. Not tried
    /// on hardware yet.
    pub fn write_tag(&mut self, tag: &[u8; 16]) -> Result<(), SetupError<T::Error>> {
        self.read_known()?;
        let old = self.read_tag()?;
        for (register, (new, old)) in (TAG..).zip(tag.iter().zip(old)) {
            if *new != old {
                self.command(0xC0, register, &[*new])?;
                self.pause(WRITTEN_MS)?;
            }
        }
        let now = self.read_tag()?;
        match (TAG..).zip(tag.iter().zip(now)).find(|(_, (new, now))| *new != now) {
            Some((register, _)) => Err(SetupError::NotWritten { register }),
            None => Ok(()),
        }
    }

    /// Writes the settings that differ, and checks them. Refuses settings that
    /// must not be used, and other models. The encryption key stays as it is.
    pub fn write(&mut self, config: &Config) -> Result<(), SetupError<T::Error>> {
        config.check().map_err(SetupError::Config)?;
        let old = self.read_known()?;
        let main = config.registers();
        if old.main != main {
            self.command(0xC0, 0, &main)?;
            self.pause(WRITTEN_MS)?;
            if self.command(0xC1, 0, &[0; 6])? != main {
                return Err(SetupError::NotWritten { register: 0 });
            }
        }
        let was_strict = old.strict[0] & 0x40 != 0;
        let strict = match config.strict {
            Some(s) => s.registers(),
            None if was_strict => STRICT_OFF,
            None => return Ok(()), // the other bits have no effect
        };
        if old.strict == strict {
            return Ok(());
        }
        let result = self.write_strict(strict);
        if result.is_err() && !was_strict {
            // Don't leave Strict Mode on with a carrier sense nobody checked.
            let _ = self.write_strict(STRICT_OFF);
        }
        result
    }

    /// One register at a time: the modem refuses both at once. In this order,
    /// as tried on hardware (exp/08).
    fn write_strict(&mut self, values: [u8; 2]) -> Result<(), SetupError<T::Error>> {
        for (register, value) in (9..).zip(values) {
            self.command(0xC0, register, &[value])?;
            if register == 9 {
                self.checksum = value & 0x50 == 0x50;
            }
            self.pause(WRITTEN_MS)?;
        }
        for (register, value) in (9..).zip(values) {
            if self.command(0xC1, register, &[0])? != [value] {
                return Err(SetupError::NotWritten { register });
            }
        }
        Ok(())
    }

    /// Reads (0xC1, `values` only gives the number) or writes (0xC0) registers.
    /// Returns what the modem says they hold.
    fn command<const N: usize>(
        &mut self,
        kind: u8,
        register: u8,
        values: &[u8; N],
    ) -> Result<[u8; N], SetupError<T::Error>> {
        let mut bytes = Vec::from([kind, register, N as u8]);
        if kind == 0xC0 {
            bytes.extend(values);
        }
        if self.checksum {
            bytes.push(xor(&bytes));
        }
        self.pause(SETTLE_MS)?;
        self.port.write(&bytes).map_err(SetupError::Transport)?;
        let mut got = Vec::new();
        let deadline = (self.clock)() + REPLY_MS;
        loop {
            let now = (self.clock)();
            if now >= deadline {
                return Err(SetupError::NoReply);
            }
            self.port.wait((deadline - now) as u32);
            self.read_into(&mut got)?;
            if let Some(reply) = parse_reply(&got, register) {
                return Ok(reply);
            }
            // Alone or after a size. Later on, it may be what a register holds.
            if got.starts_with(&[0xFF; 3]) || got.get(1..4) == Some(&[0xFF; 3]) {
                return Err(SetupError::Refused { register });
            }
        }
    }

    fn read_into(&mut self, got: &mut Vec<u8>) -> Result<(), SetupError<T::Error>> {
        let mut buf = [0; 64];
        loop {
            match self.port.read(&mut buf).map_err(SetupError::Transport)? {
                0 => return Ok(()),
                n => got.extend_from_slice(&buf[..n]),
            }
        }
    }

    /// Lets time pass and drops what arrives.
    fn pause(&mut self, ms: u64) -> Result<(), SetupError<T::Error>> {
        let end = (self.clock)() + ms;
        loop {
            let now = (self.clock)();
            if now >= end {
                return Ok(());
            }
            self.port.wait((end - now) as u32);
            self.read_into(&mut Vec::new())?;
        }
    }
}

/// A reply: 0xC1, register, number, values. In Strict Mode, a size may come
/// before it and a checksum after it; the size counts the checksum.
fn parse_reply<const N: usize>(got: &[u8], register: u8) -> Option<[u8; N]> {
    let head = [0xC1, register, N as u8];
    if let Some(values) = got.strip_prefix(&head) {
        return values.get(..N)?.try_into().ok();
    }
    let (&size, rest) = got.split_first()?;
    let values = rest.strip_prefix(&head)?;
    let frame = got.get(..1 + size as usize)?;
    let good = match frame.len() - 1 {
        n if n == 3 + N => true,
        n if n == 4 + N => xor(frame) == 0,
        _ => false,
    };
    good.then(|| values[..N].try_into().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        assert_eq!(parse_reply(&[0xC1, 8, 1, 0x20], 8), Some([0x20]));
        assert_eq!(parse_reply::<1>(&[0xC1, 8, 1], 8), None);
        assert_eq!(parse_reply::<1>(&[0xC1, 9, 1, 0x20], 8), None);
        let mut strict = std::vec![5, 0xC1, 9, 1, 0x6C];
        assert_eq!(parse_reply::<1>(&strict, 9), None);
        strict.push(xor(&strict));
        assert_eq!(parse_reply(&strict, 9), Some([0x6C]));
        strict[4] ^= 1;
        assert_eq!(parse_reply::<1>(&strict, 9), None);
        assert_eq!(parse_reply(&[4, 0xC1, 9, 1, 0x6C], 9), Some([0x6C]));
    }
}

//! What the driver needs from a serial port.

/// A serial port (8N1) with the modem on it.
pub trait Transport {
    type Error;

    /// Copies what has arrived into `buf` without waiting; 0 if nothing.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error>;

    /// Hands over all of `bytes` in one go. The modem ends a packet at a pause
    /// of about 2 ms, so a write in pieces could become several packets.
    fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;

    /// Waits until there is something to read, at most `ms`. May return early.
    fn wait(&mut self, ms: u32);

    /// When the bytes from the last `read` arrived, on the caller's clock. For
    /// ports that receive in a thread of their own; otherwise the time given
    /// to the driver counts.
    fn received_at(&self) -> Option<u64> {
        None
    }
}

/// Modem mode, set by its pins M1 and M0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    /// Sends with a long preamble that wakes up sleeping modems. Not tried yet.
    WorTransmit,
    /// Sleeps, and wakes up regularly to listen. Not tried yet.
    WorReceive,
    /// Settings can be read and written, always at 9600 baud.
    Config,
}

/// For boards that drive M1 and M0. The FLINT USB dongle can't: its mode is
/// set with DIP switches only (exp/00).
pub trait ModeControl: Transport {
    /// Sets the pins and, for [`Mode::Config`], the port to 9600 baud, or back
    /// to the configured speed. Returns once the modem is ready.
    fn set_mode(&mut self, mode: Mode) -> Result<(), Self::Error>;
}

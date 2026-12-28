//! Sending and receiving in normal mode.

use alloc::collections::VecDeque;
use alloc::vec::Vec;
use core::fmt;

use crate::config::{Config, ConfigError};
use crate::framing::{Framer, Frames};
use crate::transport::{Mode, ModeControl, Transport};
use crate::{dbm, rssi, xor};

/// A pause this long ends a received packet. The modem itself makes none, but
/// USB delivers in bursts.
pub const GAP_MS: u64 = 50;
/// Reaches every modem on the channel.
pub const BROADCAST: u16 = 0xFFFF;
/// Time from the last byte written to the end of a packet, besides its time on
/// air (exp/07, SF7 only).
const PROCESSING_US: u64 = 38_000;
/// Something received this long after a write came in after it, not before.
const HEARD_MS: u64 = 150;
/// Pause the modem keeps after each packet.
const REST_US: u64 = 50_000;
/// Added to be clearly past the end of a packet. Bytes that arrive just then
/// are cut: the modem sends the part it has got (measure/back_to_back.rb).
const MARGIN_US: u64 = 30_000;
/// A status reply takes a few ms. In Strict Mode, the modem may be waiting for
/// a free channel first (exp/08), which adds that time.
const REPLY_MS: u64 = 300;
/// Reads the status registers 0xA0 to 0xA4 in Strict Mode.
const READ_STATUS: [u8; 5] = [0xFF, 0xFF, 0xC1, 0xA0, 5];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// With fixed addressing: one modem, or [`BROADCAST`].
    Address { address: u16, channel: u8 },
    /// Without it: the modem's own address and channel.
    Transparent,
}

/// Says in the caller's code that a packet may get lost. While the modem
/// answers a question, it loses what it is receiving (exp/03 and exp/08:
/// polled every 20 ms, 0 of 10 packets arrived), and nobody can tell from
/// outside whether a packet is on its way.
#[derive(Debug, Clone, Copy)]
pub struct MayLosePacket;

/// Answer to [`Modem::ask_status`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// Noise on the channel now, in dBm.
    pub ambient_rssi: i16,
    /// Of the last packet, in dBm.
    pub last_rssi: Option<i16>,
    /// Registers 0xA0, 0xA1 and 0xA2. Only in Strict Mode.
    pub strict: Option<[u8; 3]>,
}

impl Status {
    fn flag(&self, register: usize, bit: u8) -> Option<bool> {
        self.strict.map(|r| r[register] >> bit & 1 == 1)
    }

    /// A received packet was dropped because the buffer was full.
    pub fn receive_overflow(&self) -> Option<bool> {
        self.flag(0, 0)
    }

    /// The last bytes written had a wrong checksum.
    pub fn send_checksum_error(&self) -> Option<bool> {
        self.flag(1, 0)
    }

    /// A packet to send was dropped because the buffer was full.
    pub fn send_overflow(&self) -> Option<bool> {
        self.flag(1, 1)
    }

    /// A packet was dropped because the channel didn't become free.
    pub fn carrier_sense_timeout(&self) -> Option<bool> {
        self.flag(1, 2)
    }

    /// Register 0xA2; wraps. The datasheet says it counts postponed packets,
    /// but it only went up when one was dropped (exp/08).
    pub fn carrier_sense_timeouts(&self) -> Option<u8> {
        self.strict.map(|r| r[2])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event<I> {
    /// Something received, and when its last byte came.
    Received {
        at_ms: u64,
        item: I,
    },
    Status(Status),
    /// The packet from [`Modem::send_checked`] went out.
    Sent,
    /// The modem dropped it, because the channel didn't become free in time.
    /// Try again after a random pause.
    ChannelBusy,
    /// The modem didn't answer a question for its status. After
    /// [`Modem::send_checked`]: unknown whether the packet went out.
    NoStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error<E> {
    Transport(E),
    Config(ConfigError),
    /// Too early; nothing was sent. The time is an estimate.
    Busy {
        until_ms: u64,
    },
    /// No payload, or longer than [`Config::max_payload`].
    Length {
        max: usize,
    },
    /// The target doesn't fit the addressing the modem is set to.
    Addressing,
    /// Without fixed addressing, the modem would take this payload for a command.
    LooksLikeCommand,
    /// Asking for the ambient noise is switched off in the settings.
    AmbientRssiOff,
    /// Only possible in Strict Mode.
    NotStrict,
    /// The status flags may be set from before; [`Modem::ask_status`] first.
    FlagsUnknown,
    /// Wake-on-radio takes too long on the air for the upper band.
    WorInUpperBand,
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Transport(e) => e.fmt(f),
            Self::Config(e) => e.fmt(f),
            Self::Busy { .. } => f.write_str("the modem is still busy"),
            Self::Length { max } => write!(f, "a payload has 1 to {max} bytes on this channel"),
            Self::Addressing => f.write_str("target and addressing mode don't match"),
            Self::LooksLikeCommand => f.write_str("the payload looks like a modem command"),
            Self::AmbientRssiOff => f.write_str("ambient RSSI is off in the settings"),
            Self::NotStrict => f.write_str("only possible in Strict Mode"),
            Self::FlagsUnknown => f.write_str("the status flags are unknown"),
            Self::WorInUpperBand => f.write_str("no wake-on-radio in the upper band"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> core::error::Error for Error<E> {}

/// A modem in normal mode. All times are ms on one clock of the caller's that
/// never goes back.
pub struct Modem<T, F: Framer = Frames> {
    port: T,
    config: Config,
    framer: F,
    events: VecDeque<Event<F::Item>>,
    /// When bytes last arrived, plus the pause that ends a packet.
    quiet_at: u64,
    last_rx: u64,
    /// When the last packet should be out, with the pause after it.
    free_at: u64,
    sent_at: u64,
    expecting_until: u64,
    question: Option<Question>,
    /// A status whose flags are still to be cleared.
    to_clear: Option<Status>,
    /// When to ask what became of a packet from `send_checked`.
    check_at: Option<u64>,
    /// No flag has been set since they were last read.
    flags_clear: bool,
}

/// A status question waiting for its answer.
struct Question {
    /// How the answer starts.
    head: Vec<u8>,
    /// Its whole length.
    len: usize,
    got: Vec<u8>,
    asked: u64,
    /// The question was to clear the flags of this status.
    clearing: Option<Status>,
}

impl<T: Transport> Modem<T> {
    /// `config` must be what the modem is set to: it can't be asked in normal
    /// mode. Settings that must not be used are refused.
    pub fn new(port: T, config: Config) -> Result<Self, ConfigError> {
        Self::with_framer(port, config, Frames::new(&config))
    }
}

impl<T: Transport, F: Framer> Modem<T, F> {
    /// With another framer, such as [`crate::protocol::Decoder`].
    pub fn with_framer(port: T, config: Config, framer: F) -> Result<Self, ConfigError> {
        config.check()?;
        Ok(Self {
            port,
            config,
            framer,
            events: VecDeque::new(),
            quiet_at: 0,
            last_rx: 0,
            free_at: 0,
            expecting_until: 0,
            sent_at: 0,
            question: None,
            to_clear: None,
            check_at: None,
            flags_clear: false,
        })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Read only: writing past the driver would break its rules.
    pub fn transport(&self) -> &T {
        &self.port
    }

    pub fn into_transport(self) -> T {
        self.port
    }

    /// Waits until something may have arrived, at most `ms`. Then call `poll`.
    pub fn wait(&mut self, ms: u32) {
        if self.events.is_empty() {
            self.port.wait(ms);
        }
    }

    /// The next event, without waiting. Call until there is none, at least
    /// every [`GAP_MS`] while packets come in.
    pub fn poll(&mut self, now_ms: u64) -> Result<Option<Event<F::Item>>, Error<T::Error>> {
        if let Some(e) = self.events.pop_front() {
            return Ok(Some(e));
        }
        self.receive(now_ms)?;
        self.end_after_pause(now_ms);
        if self.question.as_ref().is_some_and(|q| now_ms >= q.asked + self.reply_limit()) {
            self.give_up_question();
        }
        if let Some(status) = self.to_clear.take() {
            if let Err(e) = self.ask(now_ms, &[0xFF, 0xFF, 0xF0, 0xA1], 1, Some(status)) {
                self.answered(Some(status));
                return Err(e);
            }
        }
        let quiet = now_ms >= self.quiet_at.max(self.expecting_until) && !self.framer.pending();
        if self.question.is_none() && quiet && self.check_at.is_some_and(|t| now_ms >= t) {
            self.ask(now_ms, &READ_STATUS, 5, None)?;
        }
        Ok(self.events.pop_front())
    }

    /// How long an answer may take.
    fn reply_limit(&self) -> u64 {
        REPLY_MS + self.config.strict.map_or(0, |s| s.carrier_sense_ms() as u64 * 4 / 3)
    }

    /// Takes in everything that has arrived.
    fn receive(&mut self, now: u64) -> Result<(), Error<T::Error>> {
        let mut buf = [0; 256];
        loop {
            let n = self.port.read(&mut buf).map_err(Error::Transport)?;
            if n == 0 {
                return Ok(());
            }
            self.take(self.port.received_at().unwrap_or(now), &buf[..n]);
        }
    }

    fn take(&mut self, at: u64, bytes: &[u8]) {
        self.end_after_pause(at);
        self.last_rx = at;
        self.quiet_at = at + GAP_MS;
        let Some(q) = &mut self.question else {
            // The modem can't receive while it sends, so that is over.
            if at >= self.sent_at + HEARD_MS && !self.config.is_upper_band(self.config.channel) {
                self.free_at = self.free_at.min(at + REST_US / 1000);
            }
            return self.frame(at, |f, out| f.feed(bytes, out));
        };
        q.got.extend_from_slice(bytes);
        if !q.got.iter().zip(&q.head).all(|(a, b)| a == b) {
            return self.give_up_question(); // a packet came instead
        }
        if q.got.len() < q.len {
            return;
        }
        let Some(q) = self.question.take() else { return };
        let (answer, rest) = q.got.split_at(q.len);
        let checked = self.config.strict.is_some_and(|s| s.rx_checksum);
        let good = !checked || xor(answer) == 0;
        let status = |noise, last, strict| Status { ambient_rssi: dbm(noise), last_rssi: rssi(last), strict };
        let status = match (&answer[q.head.len()..], q.clearing) {
            // This answer holds the flags after clearing.
            ([flags, ..], Some(status)) => {
                self.flags_clear = good && flags & 7 == 0;
                Some(status)
            }
            _ if !good => None,
            (&[a0, a1, a2, noise, last, ..], None) => {
                let status = status(noise, last, Some([a0, a1, a2]));
                self.flags_clear = a1 & 7 == 0;
                if !self.flags_clear {
                    self.to_clear = Some(status);
                }
                Some(status)
            }
            (&[noise, last], None) => Some(status(noise, last, None)),
            _ => None,
        };
        if self.to_clear.is_none() {
            self.answered(status);
        }
        if !rest.is_empty() {
            self.frame(at, |f, out| f.feed(rest, out));
        }
    }

    fn answered(&mut self, status: Option<Status>) {
        let checking = self.check_at.take().is_some();
        self.events.push_back(match status {
            None => Event::NoStatus,
            Some(s) if !checking => Event::Status(s),
            Some(s) if s.carrier_sense_timeout() == Some(true) => Event::ChannelBusy,
            // The modem took none of it.
            Some(s) if s.send_checksum_error() == Some(true) || s.send_overflow() == Some(true) => Event::Status(s),
            Some(_) => Event::Sent,
        });
    }

    fn give_up_question(&mut self) {
        if let Some(q) = self.question.take() {
            self.flags_clear = false;
            self.answered(q.clearing);
            if !q.got.is_empty() {
                self.frame(self.last_rx, |f, out| f.feed(&q.got, out));
            }
        }
    }

    fn end_after_pause(&mut self, now: u64) {
        if self.framer.pending() && now >= self.quiet_at {
            self.frame(self.last_rx, |f, out| f.idle(out));
        }
    }

    fn frame(&mut self, at_ms: u64, run: impl FnOnce(&mut F, &mut dyn FnMut(F::Item))) {
        let events = &mut self.events;
        run(&mut self.framer, &mut |item| events.push_back(Event::Received { at_ms, item }));
    }

    /// Hands one packet to the modem and returns its time on air in µs.
    ///
    /// Refuses with [`Error::Busy`] until the packet before should be out with
    /// the pause the band requires: the modem drops what doesn't fit its
    /// buffer (exp/07). It may still take longer, when the channel is busy.
    ///
    /// In Strict Mode, the modem drops the packet if the channel stays busy.
    /// If an answer is missing, `ask_status` tells whether that was why. For
    /// packets without an answer, there is [`Modem::send_checked`].
    pub fn send(&mut self, now_ms: u64, to: Target, payload: &[u8]) -> Result<u32, Error<T::Error>> {
        let mut bytes = Vec::with_capacity(payload.len() + 4);
        let channel = match (to, self.config.fixed) {
            (Target::Address { address, channel }, true) => {
                self.config.check_channel(channel).map_err(Error::Config)?;
                bytes.extend(address.to_be_bytes());
                bytes.push(channel);
                channel
            }
            (Target::Transparent, false) => self.config.channel,
            _ => return Err(Error::Addressing),
        };
        let max = self.config.max_payload(channel);
        if payload.is_empty() || payload.len() > max {
            return Err(Error::Length { max });
        }
        bytes.extend_from_slice(payload);
        let strict = self.config.strict;
        let command = match strict {
            Some(_) => bytes.starts_with(&[0xFF, 0xFF, 0xC1]) || bytes.starts_with(&[0xFF, 0xFF, 0xF0]),
            None => bytes.starts_with(&[0xC0, 0xC1, 0xC2, 0xC3]),
        };
        if command {
            return Err(Error::LooksLikeCommand);
        }
        if strict.is_some_and(|s| s.tx_checksum) {
            bytes.push(xor(&bytes));
        }
        self.check_free(now_ms)?;
        self.port.write(&bytes).map_err(Error::Transport)?;
        self.flags_clear = false;
        self.sent_at = now_ms;

        let airtime = self.config.rate.airtime_us(payload.len());
        let uart = bytes.len() as u64 * 10_000_000 / self.config.baud.bps() as u64;
        let rest = if self.config.is_upper_band(channel) { 10 * airtime as u64 } else { REST_US };
        self.free_at = now_ms + (uart + PROCESSING_US + airtime as u64 + rest + MARGIN_US).div_ceil(1000);
        Ok(airtime)
    }

    /// Strict Mode: sends like `send`, then asks the modem what became of the
    /// packet. `poll` returns [`Event::Sent`] or [`Event::ChannelBusy`], and
    /// nothing else can be sent until then.
    ///
    /// The question can cost a packet, so this is not for one that gets an
    /// answer: there, the answer tells. The driver asks once the packet should
    /// be out, but not before [`Modem::expect_until`] or while something comes in.
    ///
    /// Before the first time, and after `send`, a flag may still be set:
    /// [`Error::FlagsUnknown`] asks for `ask_status` first, which clears them.
    pub fn send_checked(
        &mut self,
        now_ms: u64,
        to: Target,
        payload: &[u8],
        _: MayLosePacket,
    ) -> Result<u32, Error<T::Error>> {
        let strict = self.config.strict.ok_or(Error::NotStrict)?;
        self.check_free(now_ms)?;
        if !self.flags_clear {
            return Err(Error::FlagsUnknown);
        }
        let airtime = self.send(now_ms, to, payload)?;
        self.check_at = Some(self.free_at + strict.carrier_sense_ms() as u64);
        Ok(airtime)
    }

    fn check_free(&self, now: u64) -> Result<(), Error<T::Error>> {
        // Two writes in a row would also reach the modem as one. And asking again
        // before the time is up, it would never be up.
        let mut until_ms = self.free_at.max(self.question.as_ref().map_or(0, |q| q.asked + self.reply_limit()));
        if self.to_clear.is_some() {
            until_ms = until_ms.max(now + REPLY_MS);
        }
        if let Some(t) = self.check_at {
            until_ms = until_ms.max(t.max(self.expecting_until).max(now) + REPLY_MS);
        }
        if now < until_ms {
            return Err(Error::Busy { until_ms });
        }
        Ok(())
    }

    /// A packet, such as an answer, may come until then: `ask_status` is
    /// refused.
    pub fn expect_until(&mut self, until_ms: u64) {
        self.expecting_until = self.expecting_until.max(until_ms);
    }

    /// Asks for the ambient noise and, in Strict Mode, the status registers.
    /// The answer comes from `poll`; if a flag about sending is set, the driver
    /// clears it first. It asks only here and after `send_checked`.
    ///
    /// Refused while part of a packet is in, shortly after one, until
    /// [`Modem::expect_until`], and while sending. That can't rule out a packet
    /// that is still on the air: see [`MayLosePacket`].
    pub fn ask_status(&mut self, now_ms: u64, _: MayLosePacket) -> Result<(), Error<T::Error>> {
        let strict = self.config.strict;
        if strict.is_none() && !self.config.ambient_rssi {
            return Err(Error::AmbientRssiOff);
        }
        // Bytes may have arrived that nobody has polled for.
        self.receive(now_ms)?;
        self.check_free(now_ms)?;
        let until_ms = self.expecting_until.max(self.quiet_at);
        if now_ms < until_ms {
            return Err(Error::Busy { until_ms });
        }
        self.end_after_pause(now_ms);

        match strict {
            Some(_) => self.ask(now_ms, &READ_STATUS, 5, None),
            None => self.ask(now_ms, &[0xC0, 0xC1, 0xC2, 0xC3, 0, 2], 2, None),
        }
    }

    /// Writes a command that is answered with `values` bytes after a head.
    fn ask(
        &mut self,
        now: u64,
        command: &[u8],
        values: usize,
        clearing: Option<Status>,
    ) -> Result<(), Error<T::Error>> {
        let mut command = command.to_vec();
        // Strict Mode repeats the command.
        let mut head = if self.config.strict.is_some() { command.clone() } else { Vec::from([0xC1, 0, 2]) };
        let mut len = head.len() + values;
        if let Some(s) = self.config.strict {
            if s.tx_checksum {
                command.push(xor(&command));
            }
            len += s.rx_checksum as usize;
            if s.rx_size {
                head.insert(0, len as u8);
                len += 1;
            }
        }
        self.port.write(&command).map_err(Error::Transport)?;
        self.question = Some(Question { head, len, got: Vec::new(), asked: now, clearing });
        Ok(())
    }
}

impl<T: ModeControl, F: Framer> Modem<T, F> {
    /// For [`Mode::Config`], take the port out with `into_transport` afterwards
    /// and give it to a [`crate::Configurator`].
    pub fn set_mode(&mut self, now_ms: u64, mode: Mode) -> Result<(), Error<T::Error>> {
        let wor = matches!(mode, Mode::WorTransmit | Mode::WorReceive);
        if wor && self.config.is_upper_band(self.config.channel) {
            return Err(Error::WorInUpperBand);
        }
        self.check_free(now_ms)?;
        self.port.set_mode(mode).map_err(Error::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::{Frame, Packet};
    use crate::{Rate, Strict};
    use std::vec;

    /// Bytes to read with their arrival time, and what was written.
    #[derive(Default)]
    struct Fake {
        input: VecDeque<(u64, Vec<u8>)>,
        at: Option<u64>,
        written: Vec<Vec<u8>>,
        fail: bool,
        mode: Option<Mode>,
    }

    impl Transport for Fake {
        type Error = &'static str;
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Self::Error> {
            let Some((at, bytes)) = self.input.pop_front() else { return Ok(0) };
            self.at = Some(at);
            buf[..bytes.len()].copy_from_slice(&bytes);
            Ok(bytes.len())
        }
        fn write(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            if self.fail {
                return Err("unplugged");
            }
            self.written.push(bytes.to_vec());
            Ok(())
        }
        fn wait(&mut self, _: u32) {}
        fn received_at(&self) -> Option<u64> {
            self.at
        }
    }

    impl ModeControl for Fake {
        fn set_mode(&mut self, mode: Mode) -> Result<(), Self::Error> {
            self.mode = Some(mode);
            Ok(())
        }
    }

    const ONE: Target = Target::Address { address: 1, channel: 0 };

    fn modem(config: Config) -> Modem<Fake> {
        Modem::new(Fake::default(), config).unwrap()
    }

    fn strict() -> Config {
        Config { strict: Some(Strict::default()), ..Config::new(3) }
    }

    fn arrive(m: &mut Modem<Fake>, at: u64, bytes: &[u8]) {
        m.port.input.push_back((at, bytes.to_vec()));
    }

    fn received(at_ms: u64, data: &[u8], rssi: i16) -> Option<Event<Frame>> {
        let item = Frame::Packet(Packet { to: None, data: data.to_vec(), rssi: Some(rssi) });
        Some(Event::Received { at_ms, item })
    }

    #[test]
    fn packets_end_at_a_pause_with_their_arrival_time() {
        let mut m = modem(Config::new(3));
        arrive(&mut m, 1000, b"ab");
        arrive(&mut m, 1049, b"c\xC7");
        assert_eq!(m.poll(1098), Ok(None));
        assert_eq!(m.poll(1099), Ok(received(1049, b"abc", -57)));
        // Two packets read late, but with a pause between them.
        arrive(&mut m, 2000, b"d\xC7");
        arrive(&mut m, 2050, b"e\xC6");
        assert_eq!(m.poll(3000), Ok(received(2000, b"d", -57)));
        assert_eq!(m.poll(3000), Ok(received(2050, b"e", -58)));
        assert_eq!(m.poll(3000), Ok(None));
    }

    #[test]
    fn sending_waits_for_the_packet_before() {
        let mut m = modem(Config::new(3));
        let us = m.send(1000, ONE, b"hi").unwrap();
        assert_eq!(m.port.written, [b"\0\x01\0hi"]);
        let Err(Error::Busy { until_ms }) = m.send(1001, ONE, b"x") else { panic!() };
        assert_eq!(until_ms, 1000 + (us as u64 + 118_000 + 435).div_ceil(1000));
        assert!(m.send(until_ms, ONE, b"x").is_ok());
        // What didn't go out needs no pause.
        let mut m = modem(Config::new(3));
        m.port.fail = true;
        assert_eq!(m.send(0, ONE, b"x"), Err(Error::Transport("unplugged")));
        m.port.fail = false;
        assert!(m.send(0, ONE, b"x").is_ok());
    }

    #[test]
    fn upper_band_limits() {
        let mut m = modem(Config::new(3));
        let up = Target::Address { address: 1, channel: 15 };
        assert_eq!(m.send(0, up, &[0; 30]), Err(Error::Length { max: 29 }));
        let us = m.send(0, up, &[0; 29]).unwrap() as u64;
        let Err(Error::Busy { until_ms }) = m.send(1, ONE, b"x") else { panic!() };
        assert!(until_ms * 1000 >= 11 * us);
        let none = Target::Address { address: 1, channel: 38 };
        assert_eq!(m.send(0, none, b"x"), Err(Error::Config(ConfigError::Channel { max: 37 })));
        assert_eq!(m.port.written.len(), 1);
    }

    #[test]
    fn impossible_payloads_and_targets() {
        let mut m = modem(Config::new(3));
        assert_eq!(m.send(0, ONE, b""), Err(Error::Length { max: 197 }));
        assert_eq!(m.send(0, ONE, &[0; 198]), Err(Error::Length { max: 197 }));
        assert_eq!(m.send(0, Target::Transparent, b"x"), Err(Error::Addressing));
        let mut m = modem(Config { fixed: false, ..Config::new(3) });
        assert_eq!(m.send(0, ONE, b"x"), Err(Error::Addressing));
        assert_eq!(m.send(0, Target::Transparent, &[0xC0, 0xC1, 0xC2, 0xC3, 0]), Err(Error::LooksLikeCommand));
        assert!(m.send(0, Target::Transparent, b"x").is_ok());
        assert_eq!(m.port.written, [b"x"]);
    }

    /// Datasheet, section 6.13.
    #[test]
    fn send_checksum() {
        let s = Strict { tx_checksum: true, ..Strict::default() };
        let mut m = modem(Config { strict: Some(s), ..Config::new(3) });
        m.send(0, Target::Address { address: 3, channel: 4 }, b"hello").unwrap();
        assert_eq!(m.port.written, [[0, 3, 4, 0x68, 0x65, 0x6C, 0x6C, 0x6F, 0x65]]);
    }

    #[test]
    fn status_only_when_nothing_is_expected() {
        let mut m = modem(Config::new(3));
        let busy = |r: Result<(), Error<_>>, until_ms| assert_eq!(r, Err(Error::Busy { until_ms }));
        arrive(&mut m, 1000, b"ab\xC7");
        busy(m.ask_status(1010, MayLosePacket), 1050);
        m.expect_until(1500);
        busy(m.ask_status(1499, MayLosePacket), 1500);
        assert!(m.port.written.is_empty());
        m.ask_status(1500, MayLosePacket).unwrap();
        assert_eq!(m.port.written, [[0xC0, 0xC1, 0xC2, 0xC3, 0, 2]]);
        assert!(matches!(m.send(1501, ONE, b"x"), Err(Error::Busy { .. })));
        arrive(&mut m, 1505, &[0xC1, 0, 2, 0x92]);
        arrive(&mut m, 1506, &[0xC7]);
        assert_eq!(m.poll(1510), Ok(received(1000, b"ab", -57)));
        let s = Status { ambient_rssi: -110, last_rssi: Some(-57), strict: None };
        assert_eq!(m.poll(1510), Ok(Some(Event::Status(s))));
        m.send(1511, ONE, b"x").unwrap();
        assert!(matches!(m.ask_status(1520, MayLosePacket), Err(Error::Busy { .. })));
        let mut off = modem(Config { ambient_rssi: false, ..Config::new(3) });
        assert_eq!(off.ask_status(0, MayLosePacket), Err(Error::AmbientRssiOff));
    }

    #[test]
    fn a_packet_instead_of_the_status_is_kept() {
        let mut m = modem(Config::new(3));
        m.ask_status(1000, MayLosePacket).unwrap();
        arrive(&mut m, 1010, b"hi\xC7");
        assert_eq!(m.poll(1100), Ok(Some(Event::NoStatus)));
        assert_eq!(m.poll(1100), Ok(received(1010, b"hi", -57)));
        m.ask_status(2000, MayLosePacket).unwrap();
        assert_eq!(m.poll(2299), Ok(None));
        assert_eq!(m.poll(2300), Ok(Some(Event::NoStatus)));
    }

    /// Answer with this in register 0xA1.
    fn status(flags: u8) -> Vec<u8> {
        let mut reply = vec![11, 0xFF, 0xFF, 0xC1, 0xA0, 5, 0, flags, 9, 0x88, 0xC7];
        reply.push(xor(&reply));
        reply
    }

    const CLEARED: [u8; 7] = [6, 0xFF, 0xFF, 0xF0, 0xA1, 0, 6 ^ 0xF0 ^ 0xA1];

    #[test]
    fn checked_sending() {
        let mut m = modem(Config::new(3));
        assert_eq!(m.send_checked(0, ONE, b"x", MayLosePacket), Err(Error::NotStrict));
        let mut m = modem(strict());
        assert_eq!(m.send_checked(0, ONE, b"x", MayLosePacket), Err(Error::FlagsUnknown));
        m.ask_status(0, MayLosePacket).unwrap();
        arrive(&mut m, 5, &status(0));
        assert!(matches!(m.poll(5), Ok(Some(Event::Status(_)))));

        // Dropped: the modem had 100 ms to find the channel free.
        m.send_checked(1000, ONE, b"x", MayLosePacket).unwrap();
        let check = m.free_at + 100;
        assert_eq!((m.poll(check - 1), m.port.written.len()), (Ok(None), 2));
        assert!(matches!(m.send(check - 1, ONE, b"y"), Err(Error::Busy { .. })));
        m.expect_until(check + 500);
        assert_eq!((m.poll(check + 499), m.port.written.len()), (Ok(None), 2));
        assert_eq!((m.poll(check + 500), m.port.written.len()), (Ok(None), 3));
        arrive(&mut m, check + 505, &status(4));
        assert_eq!((m.poll(check + 505), m.port.written.len()), (Ok(None), 4));
        arrive(&mut m, check + 510, &CLEARED);
        assert_eq!(m.poll(check + 510), Ok(Some(Event::ChannelBusy)));

        // The second time it gets out.
        m.send_checked(3000, ONE, b"x", MayLosePacket).unwrap();
        assert_eq!(m.poll(4000), Ok(None));
        arrive(&mut m, 4005, &status(0));
        assert_eq!(m.poll(4005), Ok(Some(Event::Sent)));

        // No answer: unknown, and so are the flags.
        m.send_checked(5000, ONE, b"x", MayLosePacket).unwrap();
        assert_eq!((m.poll(6000), m.poll(6432)), (Ok(None), Ok(None)));
        assert_eq!(m.poll(6433), Ok(Some(Event::NoStatus)));
        assert_eq!(m.send_checked(7000, ONE, b"x", MayLosePacket), Err(Error::FlagsUnknown));
    }

    /// Our packet was dropped for one that then comes in: no need to wait as
    /// if ours had been sent.
    #[test]
    fn hearing_something_ends_the_wait() {
        let mut m = modem(Config::range_test(3));
        let us = m.send(1000, ONE, &[7; 130]).unwrap();
        assert!((950_000..1_050_000).contains(&us));
        let mut frame = vec![5, 0, 3, b'h', 0xC7];
        frame.push(xor(&frame));
        arrive(&mut m, 1500, &frame);
        assert!(matches!(m.poll(1500), Ok(Some(Event::Received { .. }))));
        assert!(matches!(m.ask_status(1549, MayLosePacket), Err(Error::Busy { until_ms: 1550 })));
        m.ask_status(1550, MayLosePacket).unwrap();
    }

    #[test]
    fn strict_status() {
        let mut m = modem(strict());
        m.ask_status(0, MayLosePacket).unwrap();
        assert_eq!(m.port.written, [[0xFF, 0xFF, 0xC1, 0xA0, 5]]);
        arrive(&mut m, 5, &status(2));
        assert_eq!(m.poll(5), Ok(None));
        assert_eq!(m.port.written[1..], [[0xFF, 0xFF, 0xF0, 0xA1]]);
        assert!(matches!(m.send(6, ONE, b"x"), Err(Error::Busy { .. })));
        arrive(&mut m, 10, &CLEARED);
        let Ok(Some(Event::Status(s))) = m.poll(10) else { panic!() };
        assert_eq!((s.ambient_rssi, s.last_rssi, s.carrier_sense_timeouts()), (-120, Some(-57), Some(9)));
        assert_eq!((s.send_overflow(), s.carrier_sense_timeout()), (Some(true), Some(false)));
        assert_eq!((s.receive_overflow(), s.send_checksum_error()), (Some(false), Some(false)));
        m.ask_status(6000, MayLosePacket).unwrap();
        assert_eq!((m.poll(6432), m.poll(6433)), (Ok(None), Ok(Some(Event::NoStatus))));
    }

    #[test]
    fn unusable_settings() {
        let s = Strict { carrier_sense: 0, ..Strict::default() };
        let c = Config { strict: Some(s), ..Config::new(3) };
        assert_eq!(Modem::new(Fake::default(), c).err(), Some(ConfigError::CarrierSenseOff));
    }

    #[test]
    fn modes() {
        let mut m = modem(Config::new(3));
        m.set_mode(0, Mode::WorTransmit).unwrap();
        assert_eq!(m.port.mode, Some(Mode::WorTransmit));
        m.send(0, ONE, b"x").unwrap();
        assert!(matches!(m.set_mode(1, Mode::Config), Err(Error::Busy { .. })));
        let rate = Rate::new(5, crate::Bandwidth::Khz500).unwrap();
        let mut m = modem(Config { rate, channel: 13, ..Config::new(3) });
        assert_eq!(m.set_mode(0, Mode::WorReceive), Err(Error::WorInUpperBand));
    }

    /// Whoever asks again and again must hear in the end that there is no
    /// answer.
    #[test]
    fn asking_again_does_not_put_off_the_end() {
        let mut m = modem(strict());
        m.ask_status(0, MayLosePacket).unwrap();
        for t in [20, 300, 432] {
            assert_eq!(m.poll(t), Ok(None));
            assert_eq!(m.ask_status(t, MayLosePacket), Err(Error::Busy { until_ms: 433 }));
        }
        assert_eq!(m.poll(433), Ok(Some(Event::NoStatus)));
    }
}

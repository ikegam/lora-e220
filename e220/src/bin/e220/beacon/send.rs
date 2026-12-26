//! The sending side. Runs unattended: whatever happens to the dongle, it
//! goes on as soon as possible.

use std::time::Duration;

use e220::beacon::{Beacon, LEN, MAX};
use e220::linux::SerialPort;
use e220::{Config, Error, Event, MayLosePacket, Modem, Target, BROADCAST};

use super::{every, JITTER};
use crate::logs::{unix_ms, Local, Logs};
use crate::{catch_stop, clock, random, stopped, Args, Result};

const HEADER: &str = "unix_ms\ttime\tevent\tseq\tvalue\n";
const RETRY: Duration = Duration::from_secs(2);

struct Sender {
    config: Config,
    value: u8,
    /// Of the next packet. One that the modem dropped doesn't use it up.
    seq: u16,
    every_ms: u64,
    logs: Option<Logs>,
    sent: u32,
    busy: u32,
    unknown: u32,
}

/// What the modem has been asked.
#[derive(PartialEq)]
enum Waiting {
    No,
    /// To clear old flags.
    Flags,
    /// What became of the packet written at this Unix time.
    Packet(u64),
}

pub fn run(args: &mut Args) -> Result<()> {
    let port = args.port()?;
    let value = args.needed("value")?;
    if value > MAX {
        return Err(format!("--value must be 0 to {MAX}").into());
    }
    let every_ms = every(args)?;
    let logs = Logs::from_args(args)?;
    let mut config = Config::range_test(0);
    args.radio(&mut config)?;
    args.finish()?;
    config.check()?;
    match &logs {
        Some(logs) => println!("記録: {}", logs.0.display()),
        None => println!("記録しない (--logs も ./logs もない)"),
    }
    let airtime = config.rate.airtime_us(LEN) as f64 / 1000.0;
    println!("値 {value} を平均 {:.1} 秒おきに送る。1回の電波は {airtime:.0} ms", every_ms as f64 / 1000.0);
    catch_stop();
    // Any number: the receiver should see that it is a new start.
    let mut s = Sender { config, value, seq: random() as u16, every_ms, logs, sent: 0, busy: 0, unknown: 0 };
    s.log("start");
    let mut told = false;
    while !stopped() {
        match SerialPort::open(&port, config.baud) {
            Ok(serial) => {
                told = false;
                println!("ドングルにつながった");
                s.log("connect");
                match s.session(serial) {
                    Ok(()) => break,
                    Err(e) => println!("ドングルが外れた: {e}"),
                }
                s.log("disconnect");
            }
            Err(e) if !told => {
                told = true;
                println!("{port}: {e}。{}秒おきに試す", RETRY.as_secs());
            }
            Err(_) => {}
        }
        if !stopped() {
            std::thread::sleep(RETRY);
        }
    }
    s.log("stop");
    println!("終わり: {}", s.counts());
    Ok(())
}

impl Sender {
    /// Sends until stopped, or until the port fails.
    fn session(&mut self, port: SerialPort) -> Result<()> {
        let mut modem = Modem::new(port, self.config)?;
        let to = Target::Address { address: BROADCAST, channel: self.config.channel };
        let now = clock();
        let (mut next, mut waiting) = (0, Waiting::No);
        // The modem doesn't tell its status. Then send without.
        let mut silent = self.config.strict.is_none();
        while !stopped() {
            let t = now();
            while let Some(e) = modem.poll(t)? {
                if matches!(e, Event::Received { .. }) {
                    continue;
                }
                match (std::mem::replace(&mut waiting, Waiting::No), e) {
                    (Waiting::Packet(at), Event::Sent) => self.done(at, "sent"),
                    (Waiting::Packet(at), Event::ChannelBusy) => {
                        self.done(at, "busy");
                        next = t + 200 + random() as u64 % 800;
                    }
                    (Waiting::Packet(at), Event::NoStatus) => self.done(at, "unknown"),
                    // It took none of it.
                    (Waiting::Packet(at), _) => self.done(at, "refused"),
                    (Waiting::Flags, Event::NoStatus) => silent = true,
                    _ => {}
                }
            }
            if waiting == Waiting::No && t >= next {
                let packet = Beacon { value: self.value, seq: self.seq }.encode();
                let result = if silent {
                    modem.send(t, to, &packet).map(|_| self.done(unix_ms(), "unknown"))
                } else {
                    modem.send_checked(t, to, &packet, MayLosePacket).map(|_| waiting = Waiting::Packet(unix_ms()))
                };
                match result {
                    Ok(()) => {
                        next = t + self.interval();
                        silent = self.config.strict.is_none();
                    }
                    Err(Error::FlagsUnknown) => match modem.ask_status(t, MayLosePacket) {
                        Ok(()) => waiting = Waiting::Flags,
                        Err(Error::Busy { until_ms }) => next = until_ms.max(t + 1),
                        Err(e) => return Err(e.into()),
                    },
                    Err(Error::Busy { until_ms }) => next = until_ms.max(t + 1),
                    Err(e) => return Err(e.into()),
                }
            }
            let ms = if waiting == Waiting::No { next.saturating_sub(now()).clamp(1, 200) } else { 20 };
            modem.wait(ms as u32);
        }
        Ok(())
    }

    fn interval(&self) -> u64 {
        let spread = (2.0 * JITTER * self.every_ms as f64) as u64;
        self.every_ms - spread / 2 + random() as u64 % (spread + 1)
    }

    fn done(&mut self, at_ms: u64, event: &str) {
        let (count, text) = match event {
            "sent" => (&mut self.sent, "送信"),
            "busy" => (&mut self.busy, "混雑で中止"),
            "unknown" => (&mut self.unknown, "送信したはず (モデムの返事なし)"),
            _ => (&mut self.unknown, "モデムが受け付けない"),
        };
        *count += 1;
        let time = Local::at((at_ms / 1000) as u32).time();
        println!("{time} #{} 値{} {text}  ({})", self.seq, self.value, self.counts());
        self.log_at(at_ms, event);
        if matches!(event, "sent" | "unknown") {
            self.seq = self.seq.wrapping_add(1);
        }
    }

    fn counts(&self) -> String {
        format!("送信 {}、混雑 {}、不明 {}", self.sent, self.busy, self.unknown)
    }

    fn log(&self, event: &str) {
        self.log_at(unix_ms(), event);
    }

    fn log_at(&self, ms: u64, event: &str) {
        let Some(logs) = &self.logs else { return };
        let time = Local::at((ms / 1000) as u32).time();
        let line = format!("{ms}\t{time}\t{event}\t{}\t{}", self.seq, self.value);
        if let Err(e) = logs.add("beacon-send", "tsv", HEADER, ms, &line) {
            eprintln!("記録できない: {e}");
        }
    }
}

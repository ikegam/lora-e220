//! Command line tool for the modem on a Linux serial port.

use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error as StdError;
use std::hash::{BuildHasher, RandomState};
use std::os::fd::AsRawFd;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e220::ip::{self, Assembler, Filter, Piece, Repeats};
use e220::linux::{wait_any, Pty, SerialPort, Tun};
use e220::protocol::{Decoder, Kind, Packet, Rx, Text, LEN, TEXT_MAX};
use e220::{
    Bandwidth, Baud, Config, Configurator, Error, Event, Frame, MayLosePacket, Modem, Module, PacketSize, Power, Rate,
    Status, Strict, Target, WorPeriod, BROADCAST, GAP_MS,
};

const USAGE: &str = "\
usage: e220 COMMAND PORT [OPTIONS]

Configuration mode (both DIP switches OFF):
  info PORT              show the settings
  config PORT OPTIONS    change the given settings and check them
      --address N  --baud BPS  --sf N --bw KHZ  --packet 200|128|64|32
      --power DBM  --channel N  --wor MS
      --rssi on|off  --ambient on|off  --fixed on|off  --strict on|off
      --carrier MS       Strict Mode: wait for a free channel, 5-258 or 5000
      --dry-run          only show what would be written

Normal mode (both ON). The options must say what the modem is set to:
  --baud 115200  --sf 9 --bw 125  --channel 0  --packet 200  --strict on
  --carrier 100
  listen PORT [--seconds N]               show what is received
  send PORT --to N --hex BYTES            send any bytes; in Strict Mode, again
                                          if the channel was busy
  send PORT --from N --to N --text TEXT   text message, repeated until confirmed
  ping PORT --from N --to N [--count 4]   range test ping to a home.rb
  net PORT --address N [--net 10.220.0] [--name lora0] [--ports 5000,5683] [--raw PATH] [--verbose on]
                                          carry IP between lora0 and the radio;
                                          only ping and the given ports pass.
                                          PATH: serial port for home.rb and
                                          such, to use the radio as well
  status PORT                             noise and status; a packet arriving
                                          at that moment is lost
";

type Result<T> = std::result::Result<T, Box<dyn StdError>>;

struct Args {
    options: HashMap<String, String>,
    used: HashSet<&'static str>,
}

impl Args {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut args = args;
        let mut options = HashMap::new();
        while let Some(a) = args.next() {
            let name = a.strip_prefix("--").ok_or_else(|| format!("unexpected argument: {a}"))?;
            let value = match name {
                "dry-run" => String::new(),
                _ => args.next().ok_or_else(|| format!("--{name} needs a value"))?,
            };
            if options.insert(name.to_string(), value).is_some() {
                return Err(format!("--{name} is given twice").into());
            }
        }
        Ok(Self { options, used: HashSet::new() })
    }

    fn text(&mut self, name: &'static str) -> Option<String> {
        self.used.insert(name);
        self.options.get(name).cloned()
    }

    fn value<T>(&mut self, name: &'static str, parse: impl Fn(&str) -> Option<T>) -> Result<Option<T>> {
        self.text(name).map(|v| parse(&v).ok_or_else(|| format!("bad value for --{name}: {v}").into())).transpose()
    }

    fn number<T: std::str::FromStr>(&mut self, name: &'static str) -> Result<Option<T>> {
        self.value(name, |v| v.parse().ok())
    }

    fn needed<T: std::str::FromStr>(&mut self, name: &'static str) -> Result<T> {
        self.number(name)?.ok_or_else(|| format!("--{name} is missing").into())
    }

    fn switch(&mut self, name: &'static str) -> Result<Option<bool>> {
        self.value(name, |v| match v {
            "on" => Some(true),
            "off" => Some(false),
            _ => None,
        })
    }

    /// Call before doing anything: a mistyped option must not be ignored.
    fn finish(&self) -> Result<()> {
        match self.options.keys().find(|k| !self.used.contains(k.as_str())) {
            Some(k) => Err(format!("unknown option for this command: --{k}").into()),
            None => Ok(()),
        }
    }

    /// `c` with the settings that matter in normal mode, too.
    fn radio(&mut self, c: &mut Config) -> Result<()> {
        let baud = self.value("baud", |v| Baud::ALL.into_iter().find(|b| b.bps().to_string() == v))?;
        c.baud = baud.unwrap_or(c.baud);
        let sf = self.number("sf")?.unwrap_or(c.rate.sf());
        let bw = self.value("bw", |v| Bandwidth::ALL.into_iter().find(|b| b.khz().to_string() == v))?;
        let bw = bw.unwrap_or(c.rate.bandwidth());
        c.rate = Rate::new(sf, bw).ok_or_else(|| format!("the modem has no SF{sf} at {} kHz", bw.khz()))?;
        c.channel = self.number("channel")?.unwrap_or(c.channel);
        let size = self.value("packet", |v| PacketSize::ALL.into_iter().find(|p| p.bytes().to_string() == v))?;
        c.packet_size = size.unwrap_or(c.packet_size);
        match self.switch("strict")? {
            Some(true) => c.strict = Some(Strict::default()),
            Some(false) => c.strict = None,
            None => {}
        }
        if let Some(n) = self.value("carrier", |v| Strict::carrier_sense_for(v.parse().ok()?))? {
            c.strict.as_mut().ok_or("--carrier needs Strict Mode")?.carrier_sense = n;
        }
        Ok(())
    }

    fn all_settings(&mut self, c: &mut Config) -> Result<()> {
        self.radio(c)?;
        c.address = self.number("address")?.unwrap_or(c.address);
        c.power = self.value("power", |v| Power::from_dbm(v.parse().ok()?))?.unwrap_or(c.power);
        c.wor_period = self.value("wor", |v| WorPeriod::from_ms(v.parse().ok()?))?.unwrap_or(c.wor_period);
        c.rssi_byte = self.switch("rssi")?.unwrap_or(c.rssi_byte);
        c.ambient_rssi = self.switch("ambient")?.unwrap_or(c.ambient_rssi);
        c.fixed = self.switch("fixed")?.unwrap_or(c.fixed);
        Ok(())
    }
}

fn clock() -> impl Fn() -> u64 + Copy {
    let start = Instant::now();
    move || start.elapsed().as_millis() as u64
}

fn unix() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

fn random() -> u16 {
    RandomState::new().hash_one(0) as u16
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = s.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    let pairs = digits.chunks_exact(2);
    pairs.remainder().is_empty().then(|| pairs.map(|p| (p[0] << 4 | p[1]) as u8).collect())
}

fn show_module(m: &Module) {
    println!("version    {:#04x}", m.version);
    println!("registers  {} | 09: {}", hex(&m.main), hex(&m.strict));
    match m.config() {
        Ok(c) => show_config(&c),
        Err(e) => println!("settings   not understood: {e}"),
    }
}

fn show_config(c: &Config) {
    let on = |b| if b { "on" } else { "off" };
    let bw = c.rate.bandwidth();
    println!("address    {}", c.address);
    println!("uart       {} baud", c.baud.bps());
    println!("rate       SF{} / {} kHz", c.rate.sf(), bw.khz());
    let mhz = bw.frequency_khz(c.channel) as f64 / 1000.0;
    let band = if c.is_upper_band(c.channel) { ", upper band: long pauses" } else { "" };
    println!("channel    {} ({mhz:.1} MHz{band})", c.channel);
    let max = c.max_payload(c.channel);
    println!("payload    up to {max} bytes, {:.0} ms on air", c.rate.airtime_us(max) as f64 / 1000.0);
    println!("power      {}", c.power.dbm().map_or("setting 0".into(), |p| format!("{p} dBm")));
    println!("rssi       byte {}, ambient {}", on(c.rssi_byte), on(c.ambient_rssi));
    println!("addressing {}", if c.fixed { "fixed" } else { "transparent" });
    println!("wor        {} ms", c.wor_period.ms());
    match &c.strict {
        Some(s) => println!("strict     {s:?}"),
        None => println!("strict     off"),
    }
    if let Err(e) = c.check() {
        println!("warning    {e}");
    }
}

fn configure(port: &str, args: &mut Args) -> Result<()> {
    let dry = args.text("dry-run").is_some();
    // Finds mistakes in the options before the port is touched.
    args.all_settings(&mut Config::range_test(0))?;
    args.finish()?;
    let mut setup = Configurator::new(SerialPort::open(port, Baud::B9600)?, clock());
    let old = setup.read()?;
    println!("before:");
    show_module(&old);
    let mut new = old.config()?;
    args.all_settings(&mut new)?;
    new.check()?;
    if dry {
        println!("would write:");
        show_config(&new);
        return Ok(());
    }
    setup.write(&new)?;
    println!("after:");
    show_module(&setup.read()?);
    Ok(())
}

struct Radio {
    modem: Modem<SerialPort, Decoder>,
    channel: u8,
}

impl Radio {
    fn open(port: &str, args: &mut Args) -> Result<Self> {
        let mut config = Config::range_test(0);
        args.radio(&mut config)?;
        args.finish()?;
        let modem = Modem::with_framer(SerialPort::open(port, config.baud)?, config, Decoder::new(&config))?;
        Ok(Self { modem, channel: config.channel })
    }

    fn send(&mut self, now: u64, address: u16, payload: &[u8]) -> Result<u32> {
        Ok(self.modem.send(now, Target::Address { address, channel: self.channel }, payload)?)
    }

    /// The answer to a question for the status. Shows what arrives meanwhile.
    fn answer(&mut self, now: impl Fn() -> u64) -> Result<Event<Rx>> {
        loop {
            match self.modem.poll(now())? {
                Some(Event::Received { item, .. }) => println!("{}", describe(&item)),
                Some(answer) => return Ok(answer),
                None => self.modem.wait(20),
            }
        }
    }

    /// Whether the modem dropped the last packet. Only for when no answer came,
    /// and none is expected any more.
    fn was_busy(&mut self, now: impl Fn() -> u64) -> Result<bool> {
        Ok(self.modem.config().strict.is_some() && self.status(now)?.carrier_sense_timeout() == Some(true))
    }

    fn status(&mut self, now: impl Fn() -> u64) -> Result<Status> {
        self.modem.ask_status(now(), MayLosePacket)?;
        match self.answer(now)? {
            Event::Status(s) => Ok(s),
            _ => Err("no reply (is the modem in normal mode, and Strict Mode as given?)".into()),
        }
    }

    /// Passes on what is received until `until` or a result.
    fn receive<R>(
        &mut self,
        now: impl Fn() -> u64,
        until: u64,
        mut f: impl FnMut(u64, Rx) -> Option<R>,
    ) -> Result<Option<R>> {
        loop {
            let t = now();
            while let Some(e) = self.modem.poll(t)? {
                if let Event::Received { at_ms, item } = e {
                    if let Some(r) = f(at_ms, item) {
                        return Ok(Some(r));
                    }
                }
            }
            if t >= until {
                return Ok(None);
            }
            // Short enough to notice the pause after a packet.
            self.modem.wait((until - t).min(20) as u32);
        }
    }
}

/// Longest IP packet: three radio packets.
const PIECES: usize = 3;
/// Something heard that isn't IP may get an answer from its program: ours
/// within this time, or another station's (16 bytes at SF9 take 0.4 s).
const ANSWER_MS: u64 = 600;
/// The throughput test sends one long packet after the other.
const BENCH_MS: u64 = 4000;
/// Answers older than this come too late for the range test.
const RAW_AGE_MS: u64 = 1500;
const RAW_QUEUE: usize = 8;
/// Asking the modem for its status can cost a packet, so not while IP is used.
const IP_IDLE_MS: u64 = 10_000;

/// The modem as other programs see it, for all that isn't IP: they write
/// address, channel and data, and read frames as in Strict Mode.
struct RawPort {
    pty: Pty,
    /// When it was written, to whom, and what.
    out: VecDeque<(u64, u16, u8, Vec<u8>)>,
    /// First register and count of a question for the status.
    question: Option<(u8, u8)>,
}

impl RawPort {
    fn open(path: &str) -> Result<Self> {
        let pty = Pty::open(path).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self { pty, out: VecDeque::new(), question: None })
    }

    /// Like the modem, this takes what comes in one piece for one packet.
    fn take(&mut self, now: u64, max: usize) -> Result<()> {
        let mut buf = [0; 1024];
        while let Some(n) = self.pty.read(&mut buf)? {
            match buf[..n] {
                [] => break,
                [0xFF, 0xFF, 0xC1, register, count] => self.question = Some((register, count)),
                [0xFF, 0xFF, 0xF0, ..] => {} // the driver clears the flags itself
                [hi, lo, channel, ref data @ ..] if (1..=max).contains(&data.len()) && self.out.len() < RAW_QUEUE => {
                    self.out.push_back((now, u16::from_be_bytes([hi, lo]), channel, data.to_vec()));
                }
                _ => println!("raw: ignored {n} bytes"),
            }
        }
        Ok(())
    }

    fn frame(&mut self, body: &[u8]) {
        let mut b = vec![body.len() as u8 + 1];
        b.extend(body);
        b.push(b.iter().fold(0, |x, y| x ^ y));
        self.pty.write(&b);
    }

    fn received(&mut self, to: u16, data: &[u8], rssi: Option<i16>) {
        let rssi = [rssi.map_or(0, e220::rssi_byte)];
        self.frame(&[&to.to_be_bytes(), data, &rssi].concat());
    }

    /// Answers a question for register A1, the only one programs ask for.
    fn status(&mut self, s: Status) {
        if let Some((0xA1, 1)) = self.question.take() {
            let bit = |flag: Option<bool>, n: u8| (flag == Some(true)) as u8 * n;
            let flags = bit(s.send_checksum_error(), 1) | bit(s.send_overflow(), 2) | bit(s.carrier_sense_timeout(), 4);
            self.frame(&[0xFF, 0xFF, 0xC1, 0xA1, 1, flags]);
        }
    }
}

/// Carries IP packets between a network interface and the radio, until stopped.
fn net(port: &str, args: &mut Args) -> Result<()> {
    let me: u8 = args.needed("address")?;
    if matches!(me, 0 | 255) {
        return Err("--address must be 1 to 254".into());
    }
    let three = |v: &str| v.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u8>>>()?.try_into().ok();
    let [a, b, c]: [u8; 3] = args.value("net", three)?.unwrap_or([10, 220, 0]);
    let name = args.text("name").unwrap_or("lora0".into());
    let list = |v: &str| v.split(',').map(|n| n.parse().ok()).collect::<Option<Vec<u16>>>();
    let filter = Filter { net: [a, b, c], me, ports: args.value("ports", list)?.unwrap_or(vec![5000, 5683]) };
    let raw = args.text("raw");
    let verbose = args.switch("verbose")?.unwrap_or(false);
    let mut config = Config::range_test(me as u16);
    args.radio(&mut config)?;
    args.finish()?;
    if raw.is_some() && config.strict.is_none() {
        return Err("--raw needs Strict Mode".into());
    }

    let max = config.max_payload(config.channel);
    let mtu = PIECES * (max - ip::OVERHEAD);
    let mut modem = Modem::new(SerialPort::open(port, config.baud)?, config)?;
    let mut tun = Tun::open(&name)
        .map_err(|e| format!("{name}: {e} (does it exist, and is it yours? See exp/13-ip-over-lora.md)"))?;
    let mut raw = raw.map(|path| RawPort::open(&path)).transpose()?;
    println!("{name}: {a}.{b}.{c}.{me}, packets up to {mtu} bytes, ports {:?}", filter.ports);

    let mut fds = vec![modem.transport().as_raw_fd()];
    fds.extend(raw.as_ref().map(|r| r.pty.as_raw_fd()));
    fds.push(tun.as_raw_fd());
    // A packet that has begun should arrive without us talking over it.
    let hold = config.rate.airtime_us(max) as u64 / 1000 + 200;
    // After a packet, time for a short answer: we can't hear one begin.
    let turn = config.rate.airtime_us(90) as u64 / 1000 + 250;
    let mut repeats = Repeats::new(3 * hold);
    let now = clock();
    let (mut assembler, mut pieces, mut id) = (Assembler::default(), VecDeque::new(), random() as u8);
    // `send_at` is for IP only: the answers of other programs can't wait.
    let (mut send_at, mut raw_at, mut busy_until, mut ip_idle_at) = (0, 0, 0, 0);
    let mut buf = [0; 2048];
    loop {
        let t = now();
        while let Some(e) = modem.poll(t)? {
            if verbose {
                println!("{t:7} {e:02x?}");
            }
            let p = match (e, &mut raw) {
                (Event::Received { item: Frame::Packet(p), .. }, _) => p,
                (Event::Status(s), Some(raw)) => {
                    raw.status(s);
                    continue;
                }
                _ => continue,
            };
            busy_until = t + 100;
            match assembler.feed(&p.data) {
                Piece::More => {
                    send_at = t + hold;
                    ip_idle_at = t + IP_IDLE_MS;
                }
                Piece::Done { from, packet } => {
                    // The other side may be about to send, too.
                    send_at = t + GAP_MS;
                    ip_idle_at = t + IP_IDLE_MS;
                    let pass = filter.incoming(from, &packet);
                    println!(
                        "{} {} bytes, {}",
                        if pass { format!("<- {from}") } else { "dropped".into() },
                        packet.len(),
                        level(p.rssi)
                    );
                    if pass {
                        tun.write(&packet)?;
                    }
                }
                Piece::Useless => {}
                Piece::Other => {
                    let quiet = if p.data.starts_with(b"LB") { BENCH_MS } else { ANSWER_MS };
                    send_at = send_at.max(t + quiet);
                    if let Some(raw) = &mut raw {
                        raw.received(p.to.unwrap_or(BROADCAST), &p.data, p.rssi);
                    }
                }
            }
        }

        if let Some(raw) = &mut raw {
            raw.take(t, max)?;
            while raw.out.front().is_some_and(|p| t > p.0 + RAW_AGE_MS) {
                raw.out.pop_front();
                println!("raw: too late for a packet");
            }
            if let Some((_, address, channel, data)) = raw.out.front() {
                match modem.send(t, Target::Address { address: *address, channel: *channel }, data) {
                    Ok(us) => {
                        // Nothing answers a pong or an acknowledgement.
                        let answer = if data.len() == LEN { 100 } else { turn };
                        let quiet = if data.starts_with(b"LB") { BENCH_MS } else { us as u64 / 1000 + answer };
                        send_at = send_at.max(t + quiet);
                        raw.out.pop_front();
                        continue;
                    }
                    Err(Error::Busy { until_ms }) => raw_at = until_ms.max(t + 1),
                    Err(Error::Transport(e)) => return Err(e.into()),
                    Err(e) => {
                        println!("raw: {e}");
                        raw.out.pop_front();
                        continue;
                    }
                }
            } else if raw.question.is_some() {
                // Without an answer, the program just doesn't know.
                if t < ip_idle_at || !pieces.is_empty() || modem.ask_status(t, MayLosePacket).is_err() {
                    raw.question = None;
                }
            }
        }

        // One at a time: what waits stays in the interface's short queue.
        while pieces.is_empty() {
            let Some(n) = tun.read(&mut buf)? else { break };
            let Some(to) = filter.outgoing(&buf[..n]) else { continue };
            if repeats.check(t, &buf[..n]) {
                continue;
            }
            id = id.wrapping_add(1);
            match ip::split(&buf[..n], me, id, max) {
                Some(p) => {
                    println!("-> {to} {n} bytes in {}", p.len());
                    pieces.extend(p.into_iter().map(|p| (to, p)));
                }
                None => println!("too long: {n} bytes"),
            }
        }
        let raw_waits = raw.as_ref().is_some_and(|r| !r.out.is_empty());
        if let Some((to, piece)) = pieces.front().filter(|_| t >= send_at && !raw_waits) {
            let target = Target::Address { address: *to as u16, channel: config.channel };
            match modem.send(t, target, piece) {
                Ok(us) => {
                    if verbose {
                        println!("{t:7} sent {} bytes, {} ms on air", piece.len(), us / 1000);
                    }
                    ip_idle_at = t + IP_IDLE_MS;
                    pieces.pop_front();
                    if pieces.is_empty() {
                        send_at = t + us as u64 / 1000 + turn + random() as u64 % 200;
                    }
                    continue;
                }
                Err(Error::Busy { until_ms }) => send_at = until_ms.max(t + 1),
                Err(e) => return Err(e.into()),
            }
        }

        // While something comes in, short enough to notice the pause after it.
        let receiving = if t < busy_until { 20 } else { 1000 };
        let until = match (raw_waits, pieces.is_empty()) {
            (true, _) => raw_at,
            (false, false) => send_at,
            (false, true) => {
                wait_any(&fds, receiving);
                continue;
            }
        };
        // What the computer wants to send waits meanwhile.
        wait_any(&fds[..fds.len() - 1], (until.saturating_sub(t) as u32).clamp(1, receiving));
    }
}

fn level(rssi: Option<i16>) -> String {
    rssi.map_or("RSSI ?".into(), |r| format!("{r} dBm"))
}

/// One line without control characters, which could upset the terminal.
fn describe(rx: &Rx) -> String {
    match rx {
        Rx::Packet(p, rssi) => {
            let answer = if p.kind == Kind::Ping { String::new() } else { format!(", there {}", level(p.home_rssi)) };
            format!("{:?} {} -> {} #{} {}{answer}", p.kind, p.from, p.to, p.seq, level(*rssi))
        }
        Rx::Text(t, rssi) => {
            let text = t.text.replace(char::is_control, ".");
            format!("Text {} -> {} #{} {}: {text}", t.from, t.to, t.seq, level(*rssi))
        }
        Rx::Raw(b) => {
            let text: String = b.iter().map(|&c| if (32..127).contains(&c) { c as char } else { '.' }).collect();
            format!("Data, {} bytes with RSSI: {} | {text}", b.len(), hex(b))
        }
    }
}

fn listen(port: &str, args: &mut Args) -> Result<()> {
    let seconds: Option<u64> = args.number("seconds")?;
    let now = clock();
    let mut radio = Radio::open(port, args)?;
    let until = seconds.map_or(u64::MAX, |s| s.saturating_mul(1000));
    radio.receive(now, until, |at, rx| {
        println!("{:9.3} {}", at as f64 / 1000.0, describe(&rx));
        None::<()>
    })?;
    Ok(())
}

fn send(port: &str, args: &mut Args) -> Result<()> {
    let bytes = args.value("hex", unhex)?;
    let now = clock();
    let us = match (bytes, args.text("text")) {
        (Some(bytes), None) => {
            let to = args.needed("to")?;
            let mut radio = Radio::open(port, args)?;
            if radio.modem.config().strict.is_some() {
                return send_checked(radio, now, to, &bytes);
            }
            let us = radio.send(now(), to, &bytes)?;
            radio.modem.transport().drain()?;
            us
        }
        (None, Some(text)) => return message(port, args, text),
        _ => return Err("give either --hex or --text".into()),
    };
    println!("sent, {:.0} ms on air", us as f64 / 1000.0);
    Ok(())
}

/// Up to 4 times, with a random pause when the channel was busy.
fn send_checked(mut radio: Radio, now: impl Fn() -> u64 + Copy, to: u16, payload: &[u8]) -> Result<()> {
    let target = Target::Address { address: to, channel: radio.channel };
    // Clears flags from before.
    radio.status(now)?;
    for attempt in 1..=4 {
        radio.modem.send_checked(now(), target, payload, MayLosePacket)?;
        match radio.answer(now)? {
            Event::Sent => {
                println!("sent, attempt {attempt}");
                return Ok(());
            }
            Event::ChannelBusy => println!("channel busy, attempt {attempt}"),
            Event::Status(s) => return Err(format!("the modem refused the packet: {s:?}").into()),
            _ => return Err("no reply: unknown whether it was sent".into()),
        }
        std::thread::sleep(Duration::from_millis(200 + random() as u64 % 800));
    }
    Err("the channel stayed busy".into())
}

/// Sends as docs/protocol.md says: up to 4 times, 3.5 s for the confirmation.
fn message(port: &str, args: &mut Args, text: String) -> Result<()> {
    let (from, to) = (args.needed("from")?, args.needed("to")?);
    if !(1..=TEXT_MAX).contains(&text.len()) {
        return Err(format!("a message has 1 to {TEXT_MAX} bytes").into());
    }
    let now = clock();
    let mut radio = Radio::open(port, args)?;
    let seq = random();
    let packet = Text { from, to, seq, text }.encode();
    for attempt in 1..=4 {
        let sent = now();
        radio.send(sent, to as u16, &packet)?;
        println!("sent #{seq}, attempt {attempt}");
        let ack = radio.receive(now, sent + 3500, |_, rx| match rx {
            Rx::Packet(p, rssi) if (p.kind, p.from, p.to, p.seq) == (Kind::Ack, to, from, seq) => Some((p, rssi)),
            _ => None,
        })?;
        if let Some((p, rssi)) = ack {
            println!("delivered, here {}, there {}", level(rssi), level(p.home_rssi));
            return Ok(());
        }
        if radio.was_busy(now)? {
            println!("the channel was busy");
            std::thread::sleep(Duration::from_millis(200 + random() as u64 % 800));
        }
    }
    Err("not confirmed".into())
}

fn ping(port: &str, args: &mut Args) -> Result<()> {
    let (from, to) = (args.needed("from")?, args.needed("to")?);
    let count = args.number("count")?.unwrap_or(4u16);
    let now = clock();
    let mut radio = Radio::open(port, args)?;
    let mut answered = 0;
    for seq in 1..=count {
        let sent = now();
        radio.send(sent, to as u16, &Packet::ping(from, to, seq, unix()).encode())?;
        let pong = radio.receive(now, sent + 2000, |at, rx| match rx {
            Rx::Packet(p, rssi) if (p.kind, p.from, p.to, p.seq) == (Kind::Pong, to, from, seq) => Some((at, p, rssi)),
            _ => None,
        })?;
        match pong {
            Some((at, p, rssi)) => {
                answered += 1;
                println!("#{seq} {} ms, here {}, there {}", at - sent, level(rssi), level(p.home_rssi));
            }
            None if radio.was_busy(now)? => println!("#{seq} not sent, the channel was busy"),
            None => println!("#{seq} no answer"),
        }
        if seq < count {
            std::thread::sleep(Duration::from_millis((sent + 5000).saturating_sub(now())));
        }
    }
    println!("{answered} of {count} answered");
    if answered == 0 && count > 0 {
        return Err("no answer".into());
    }
    Ok(())
}

fn status(port: &str, args: &mut Args) -> Result<()> {
    let now = clock();
    let mut radio = Radio::open(port, args)?;
    let s = radio.status(now)?;
    println!("noise {} dBm, last packet {}", s.ambient_rssi, level(s.last_rssi));
    if let Some([receive, send, timeouts]) = s.strict {
        println!("receive {receive:#04x}, send {send:#04x} (now cleared), {timeouts} dropped for a busy channel");
    }
    Ok(())
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(command), Some(port)) = (args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    let mut args = Args::parse(args)?;
    match command.as_str() {
        "info" => {
            args.finish()?;
            let mut setup = Configurator::new(SerialPort::open(port, Baud::B9600)?, clock());
            show_module(&setup.read()?);
            Ok(())
        }
        "config" => configure(&port, &mut args),
        "listen" => listen(&port, &mut args),
        "net" => net(&port, &mut args),
        "send" => send(&port, &mut args),
        "ping" => ping(&port, &mut args),
        "status" => status(&port, &mut args),
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("e220: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn other_programs_see_a_modem() {
        let path = std::env::temp_dir().join(format!("e220-raw-{}", std::process::id()));
        let path = path.to_str().unwrap();
        // A link left behind is replaced, a file is not.
        std::os::unix::fs::symlink("/nowhere", path).unwrap();
        let mut raw = RawPort::open(path).unwrap();
        let mut program = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
        let mut buf = [0; 64];

        raw.received(0xFFFF, b"abc", Some(-42));
        let n = program.read(&mut buf).unwrap();
        assert_eq!(buf[..n - 1], [7, 0xFF, 0xFF, b'a', b'b', b'c', 0xD6]);
        assert_eq!(buf[..n].iter().fold(0, |x, y| x ^ y), 0);

        // All byte values pass, including the terminal's special ones.
        let data: Vec<u8> = (0..190).collect();
        program.write_all(&[&[0, 3, 0], &data[..]].concat()).unwrap();
        raw.take(5, 197).unwrap();
        assert_eq!(raw.out.pop_front(), Some((5, 3, 0, data)));
        for ignored in [&[0, 3, 0][..], &[1; 201], &[0xFF, 0xFF, 0xF0, 0xA1]] {
            program.write_all(ignored).unwrap();
            raw.take(5, 197).unwrap();
            assert!(raw.out.is_empty() && raw.question.is_none());
        }
        program.write_all(&[0xFF, 0xFF, 0xC1, 0xA1, 1]).unwrap();
        raw.take(5, 197).unwrap();
        assert_eq!(raw.question, Some((0xA1, 1)));

        // It outlives the program, and doesn't block when nobody reads.
        drop(program);
        raw.take(5, 197).unwrap();
        for _ in 0..200 {
            raw.received(1, &[7; 190], None);
        }
        drop(raw);
        assert!(std::fs::symlink_metadata(path).is_err());
        std::fs::write(path, "mine").unwrap();
        assert!(RawPort::open(path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}

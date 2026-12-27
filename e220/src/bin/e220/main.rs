//! Command line tool for the modem on a Linux serial port.

mod beacon;
mod coap;
mod config;
mod home;
mod listen;
mod logs;
mod loraping;
mod net;
mod watch;

use std::collections::{HashMap, HashSet};
use std::error::Error as StdError;
use std::hash::{BuildHasher, RandomState};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e220::linux::SerialPort;
use e220::protocol::{Decoder, Kind, Packet, Rx, Text, TEXT_MAX};
use e220::{
    Bandwidth, Baud, Config, Event, MayLosePacket, Modem, PacketSize, Power, Rate, Status, Strict, Target, WakeDelay,
    WorPeriod,
};

const USAGE: &str = "\
usage: e220 COMMAND PORT [OPTIONS]

Configuration mode (both DIP switches OFF). PORT may be 'all', for every
/dev/ttyUSB*, or several ports:
  info PORT              show the settings
  config PORT OPTIONS    change the given settings and check them
      --standard         what all our dongles have (see NOTES.md); options given
                         as well come on top. The address stays
      --address N  --baud BPS  --sf N --bw KHZ  --packet 200|128|64|32
      --power DBM  --channel N  --wor MS
      --rssi on|off  --ambient on|off  --fixed on|off
      --strict on|off    Strict Mode; 'on' sets all of these to our standard:
      --carrier MS       wait for a free channel, 5-258 or 5000
      --destination on|off  --size on|off  --rx-checksum on|off
                         what comes with a received packet
      --tx-checksum on|off  the modem wants a checksum on what it is told
      --aux-wait MS      AUX is low this long before data: 0, 2, 512 or 1024
      --low-voltage on|off  work down to 2.0 V (on) or 2.9 V (off)
      --key HEX          encryption key, 0000 to ffff. Can't be read back, so
                         try afterwards whether the dongles hear each other
      --tag TEXT         name kept in the dongle, up to 16 bytes; '' for none
      --dry-run          only show what would be written
  config scan [--save DIR] [--seconds 1800]
                         show each dongle that is plugged in, and save its
                         settings as a file

Normal mode (both ON). The options must say what the modem is set to:
  --baud 115200  --sf 9 --bw 125  --channel 0  --packet 200  --strict on
  --carrier 100, and the others of Strict Mode
PORT may be the --raw PATH of a running 'net'.
  home PORT --address N [--logs DIR] [--net 10.220.0] [--pong off]
                                          answer pings, keep messages for
                                          others until they are heard, log.
                                          --pong off: 'net' answers the pings
  listen PORT... [--logs DIR] [--seconds N]
                                          show what is received, and log it
  send PORT --to N --hex BYTES            send any bytes; in Strict Mode, again
                                          if the channel was busy
  send PORT --from N --to N --text TEXT   text message, repeated until confirmed
  ping PORT --from N --to N [--count 4]   range test ping to a 'home'
  net PORT --address N [--net 10.220.0] [--name lora0] [--ports 5000,5683] [--raw PATH] [--l2 SOCKET] [--verbose on]
                                          carry IP between lora0 and the radio;
                                          only ping and the given ports pass.
                                          PATH: serial port for 'home' and
                                          such, to use the radio as well.
                                          SOCKET: answer pings below IP, and
                                          do what 'loraping' asks for
  beacon send PORT --value 0..15 [--every 2] [--logs DIR]
                                          send 4 bits again and again
  beacon listen PORT... [--every 2] [--logs DIR]
                                          wait for them, on one screen; a line
                                          typed there names the place
  status PORT                             noise and status; a packet arriving
                                          at that moment is lost

Without a dongle:
  watch [HOST...] [--logs DIR]            show what is being logged, also by
                                          'listen' on other computers (ssh)
Logs are in DIR, or in ./logs if there is one.

Over lora0, which 'net' has to carry:
  loraping N [--count 4] [--every 5]      like arping: below IP, 'net' answers
  loraping --beacon 0..15 [--every 2] [--logs DIR]
                                          send 4 bits to everyone, again and
                                          again, beside everything else
  loraping --listen [--every 2] [--logs DIR]
                                          'beacon listen'; nothing is sent
                                          meanwhile
  coap get HOST/status
  coap post HOST/msg TEXT
";

type Result<T> = std::result::Result<T, Box<dyn StdError>>;

struct Args {
    /// What comes before the options.
    ports: Vec<String>,
    options: HashMap<String, String>,
    used: HashSet<&'static str>,
}

impl Args {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut args = args;
        let (mut ports, mut options) = (Vec::new(), HashMap::new());
        while let Some(a) = args.next() {
            let Some(name) = a.strip_prefix("--") else {
                if !options.is_empty() {
                    return Err(format!("unexpected argument: {a}").into());
                }
                ports.push(a);
                continue;
            };
            let value = match name {
                "dry-run" | "standard" | "listen" => String::new(),
                _ => args.next().ok_or_else(|| format!("--{name} needs a value"))?,
            };
            if options.insert(name.to_string(), value).is_some() {
                return Err(format!("--{name} is given twice").into());
            }
        }
        Ok(Self { ports, options, used: HashSet::new() })
    }

    /// The port, for commands that use one.
    fn port(&self) -> Result<String> {
        match &self.ports[..] {
            [port] => Ok(port.clone()),
            [] => Err("PORT is missing".into()),
            _ => Err("only one PORT, please".into()),
        }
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

    /// First three bytes of the addresses on lora0.
    fn network(&mut self) -> Result<Option<[u8; 3]>> {
        self.value("net", |v| v.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u8>>>()?.try_into().ok())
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
        self.strict_switch(c, "destination", |s, on| s.destination = on)?;
        self.strict_switch(c, "size", |s, on| s.rx_size = on)?;
        self.strict_switch(c, "rx-checksum", |s, on| s.rx_checksum = on)?;
        self.strict_switch(c, "tx-checksum", |s, on| s.tx_checksum = on)?;
        Ok(())
    }

    fn strict_switch(&mut self, c: &mut Config, name: &'static str, set: impl Fn(&mut Strict, bool)) -> Result<()> {
        if let Some(on) = self.switch(name)? {
            set(c.strict.as_mut().ok_or_else(|| format!("--{name} needs Strict Mode"))?, on);
        }
        Ok(())
    }

    fn all_settings(&mut self, c: &mut Config) -> Result<()> {
        self.radio(c)?;
        self.strict_switch(c, "low-voltage", |s, on| s.low_voltage_off = !on)?;
        let wait = self.value("aux-wait", |v| match v {
            "0" => Some(WakeDelay::None),
            "2" => Some(WakeDelay::Ms2),
            "512" => Some(WakeDelay::Ms512),
            "1024" => Some(WakeDelay::Ms1024),
            _ => None,
        })?;
        if let Some(wait) = wait {
            c.strict.as_mut().ok_or("--aux-wait needs Strict Mode")?.wake_delay = wait;
        }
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

fn random() -> u32 {
    RandomState::new().hash_one(0) as u32
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// From now on, Ctrl-C and such only make `stopped` true, and end any wait. A
/// signal that is ignored, as under nohup, stays so.
fn catch_stop() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            if libc::signal(signal, on_signal as *const () as libc::sighandler_t) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }
}

fn stopped() -> bool {
    STOP.load(Ordering::Relaxed)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let digits: Vec<u32> = s.chars().filter(|c| !c.is_whitespace()).map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    let pairs = digits.chunks_exact(2);
    pairs.remainder().is_empty().then(|| pairs.map(|p| (p[0] << 4 | p[1]) as u8).collect())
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
    let seq = random() as u16;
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
    let command = args.next().ok_or(USAGE)?;
    if command == "coap" {
        return coap::run(&args.collect::<Vec<_>>());
    }
    let mut args = Args::parse(args)?;
    match command.as_str() {
        "info" => config::info(&mut args),
        "config" => config::run(&mut args),
        "beacon" => beacon::run(&mut args),
        "home" => home::run(&mut args),
        "listen" => listen::run(&mut args),
        "watch" => watch::run(&mut args),
        "net" => net::run(&args.port()?, &mut args),
        "send" => send(&args.port()?, &mut args),
        "ping" => ping(&args.port()?, &mut args),
        "loraping" => loraping::run(&mut args),
        "status" => status(&args.port()?, &mut args),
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

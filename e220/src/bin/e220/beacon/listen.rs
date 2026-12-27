//! The receiving side: everything about the link on one screen, and all of it
//! in a file at once.

use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use e220::beacon::Beacon;
use e220::ip::{Assembler, Piece};
use e220::linux::SerialPort;
use e220::protocol::{self, Kind, Text};
use e220::{Config, Error, Event, Frame, MayLosePacket, Modem};

use super::every;
use super::tally::Tally;
use crate::logs::{field, unix_ms, Local, Logs};
use crate::watch::{color, printable, rows, BOLD, CYAN, DIM, GREEN, RED, YELLOW};
use crate::{catch_stop, clock, hex, unhex, level, stopped, Args, Result};

const HEADER: &str = "unix_ms\ttime\tport\tevent\tseq\tvalue\trssi_dbm\tnoise_dbm\tplace\tdetail\n";
const RETRY: Duration = Duration::from_secs(2);
/// Each question about the noise loses the packet that is arriving just then:
/// about 1 in 200 at this pace.
const ASK_MS: u64 = 60_000;
/// Right after a beacon none can be lost, so then more often.
const ASK_AFTER_BEACON_MS: u64 = 10_000;

enum News {
    Connected,
    /// Why not. Said once.
    Lost(String),
    Received(Frame),
    Noise(i16),
}

/// From a dongle, with its number and the Unix time, or a line that was typed.
enum Message {
    Dongle(usize, u64, News),
    Line(String),
}

/// A packet, as far as it is one of ours.
enum Heard {
    Beacon(Beacon),
    /// Something else with a correct checksum.
    Other(String),
    Unreadable,
}

fn read(data: &[u8], assembler: &mut Assembler) -> Heard {
    if let Some(b) = Beacon::decode(data) {
        return Heard::Beacon(b);
    }
    if let Some(p) = protocol::Packet::decode(data).filter(|_| data.len() == protocol::LEN) {
        let kind = match p.kind {
            Kind::Ping => "ping",
            Kind::Pong => "pong",
            Kind::Ack => "ack",
        };
        return Heard::Other(format!("{}番の{kind}", p.from));
    }
    if let Some(t) = Text::decode(data) {
        return Heard::Other(format!("{}番の文字", t.from));
    }
    match assembler.feed(data) {
        Piece::Other => Heard::Unreadable,
        _ => Heard::Other(format!("{}番のIP", data[2])),
    }
}

struct Dongle {
    name: String,
    connected: bool,
    received: u32,
    noise: Option<(u64, i16)>,
    assembler: Assembler,
}

/// The last one of a kind, and how many there were.
#[derive(Default)]
struct Count {
    count: u32,
    last: Option<(u64, String, Option<i16>)>,
}

impl Count {
    fn add(&mut self, at: u64, what: String, rssi: Option<i16>) {
        self.count += 1;
        self.last = Some((at, what, rssi));
    }
}

struct Listener {
    tally: Tally,
    dongles: Vec<Dongle>,
    logs: Option<Logs>,
    /// The log can't be written.
    log_error: Option<String>,
    /// The last beacon.
    last: Option<(u64, Beacon, Option<i16>)>,
    other: Count,
    unreadable: Count,
    /// Without a terminal: each event as a line.
    lines: bool,
}

pub fn run(args: &mut Args) -> Result<()> {
    let every_ms = every(args)?;
    let logs = Logs::from_args(args)?;
    let shared = args.text("shared").is_some();
    let mut config = Config::range_test(0);
    args.radio(&mut config)?;
    args.finish()?;
    config.check()?;
    if args.ports.is_empty() {
        return Err("PORT is missing".into());
    }
    let screen = std::io::stdout().is_terminal();
    let mut l = Listener::new(&args.ports, every_ms, logs, !screen);
    let (send, receive) = mpsc::channel();
    let now = clock();
    for (i, port) in args.ports.iter().cloned().enumerate() {
        let send = send.clone();
        std::thread::spawn(move || dongle(i, &port, (!shared).then_some(config), now, &send));
    }
    std::thread::spawn(move || {
        // Ends with the input, as when there is none.
        for line in std::io::stdin().lines().map_while(std::io::Result::ok) {
            if send.send(Message::Line(line)).is_err() {
                return;
            }
        }
    });
    catch_stop();
    l.log(unix_ms(), "", "start", None, None, None, "", false);
    let result = l.watch(&receive, screen);
    l.log(unix_ms(), "", "stop", None, None, None, "", true);
    l.draw(unix_ms()).iter().for_each(|line| println!("{line}"));
    result
}

/// Hands on what one dongle receives, forever. Without `config`, `port` is
/// where `net` tells what it hears.
fn dongle(index: usize, port: &str, config: Option<Config>, now: impl Fn() -> u64, send: &Sender<Message>) {
    let tell = |at, news| send.send(Message::Dongle(index, at, news)).is_ok();
    let mut told = false;
    loop {
        let mut connected = || {
            told = false;
            tell(unix_ms(), News::Connected);
        };
        let result = match config {
            Some(config) => SerialPort::open(port, config.baud).map_err(Into::into).and_then(|serial| {
                connected();
                session(index, serial, config, &now, tell)
            }),
            None => UnixStream::connect(port).map_err(Into::into).and_then(|socket| {
                connected();
                shared_session(socket, tell)
            }),
        };
        match result {
            Ok(()) => return,
            Err(e) if !told => {
                told = true;
                tell(unix_ms(), News::Lost(e.to_string()));
            }
            Err(_) => {}
        }
        std::thread::sleep(RETRY);
    }
}

fn shared_session(socket: UnixStream, tell: impl Fn(u64, News) -> bool) -> Result<()> {
    writeln!(&socket, "listen")?;
    for line in BufReader::new(socket).lines() {
        let line = line?;
        let words: Vec<_> = line.split(' ').collect();
        let bytes = |s| unhex(s).ok_or("bad line from lora0");
        let (at, news) = match words[..] {
            ["heard", at, rssi, data] => {
                let rssi = Some(rssi.parse()?).filter(|&r| r != 0);
                (at, News::Received(Frame::Packet(e220::Packet { to: None, data: bytes(data)?, rssi })))
            }
            ["damaged", at, data] => (at, News::Received(Frame::Damaged(bytes(data)?))),
            ["noise", at, dbm] => (at, News::Noise(dbm.parse()?)),
            _ => return Err(line.into()),
        };
        if !tell(at.parse()?, news) {
            return Ok(());
        }
    }
    Err("lora0 が止まった".into())
}

/// Until the port fails, or nobody wants the news any more.
fn session(
    index: usize,
    port: SerialPort,
    config: Config,
    now: impl Fn() -> u64,
    tell: impl Fn(u64, News) -> bool,
) -> Result<()> {
    let mut modem = Modem::new(port, config)?;
    // Not all dongles at the same time: one of them should hear the packet.
    let (mut ask_at, mut asked) = (now() + 1000 + 7000 * index as u64, None);
    loop {
        let t = now();
        while let Some(e) = modem.poll(t)? {
            let go_on = match e {
                Event::Received { at_ms, item } => {
                    let beacon = matches!(&item, Frame::Packet(p) if Beacon::decode(&p.data).is_some());
                    if beacon && asked.is_none_or(|a| t >= a + ASK_AFTER_BEACON_MS) {
                        ask_at = t;
                    }
                    tell(unix_ms().saturating_sub(t.saturating_sub(at_ms)), News::Received(item))
                }
                Event::Status(s) => tell(unix_ms(), News::Noise(s.ambient_rssi)),
                _ => true,
            };
            if !go_on {
                return Ok(());
            }
        }
        if t >= ask_at {
            match modem.ask_status(t, MayLosePacket) {
                Ok(()) => (ask_at, asked) = (t + ASK_MS, Some(t)),
                Err(Error::Busy { until_ms }) => ask_at = until_ms.max(t + 1),
                Err(Error::Transport(e)) => return Err(e.into()),
                // This modem doesn't tell.
                Err(_) => ask_at = u64::MAX,
            }
        }
        // Short enough to notice the pause after a packet.
        modem.wait(20);
    }
}

impl Listener {
    fn new(ports: &[String], every_ms: u64, logs: Option<Logs>, lines: bool) -> Self {
        let dongle = |port: &String| Dongle {
            name: port.clone(),
            connected: false,
            received: 0,
            noise: None,
            assembler: Assembler::default(),
        };
        Self {
            tally: Tally::new(every_ms),
            dongles: ports.iter().map(dongle).collect(),
            logs,
            log_error: None,
            last: None,
            other: Count::default(),
            unreadable: Count::default(),
            lines,
        }
    }

    fn watch(&mut self, receive: &mpsc::Receiver<Message>, screen: bool) -> Result<()> {
        let mut out = std::io::stdout();
        if screen {
            // Another screen; back again at the end.
            write!(out, "\x1b[?1049h")?;
        }
        // Stands still while the computer sleeps, as the dongles do.
        let mut before = Instant::now();
        let (mut size, mut draw_at) = (0, before);
        while !stopped() {
            let message = receive.recv_timeout(Duration::from_millis(200));
            let now = Instant::now();
            if self.dongles.iter().any(|d| d.connected) {
                self.tally.listened((now - before).as_millis() as u64);
            }
            before = now;
            let mut typed = false;
            match message {
                Ok(Message::Dongle(i, at, news)) => {
                    if self.news(i, at, news) && screen {
                        write!(out, "\x07")?;
                    }
                    draw_at = now;
                }
                Ok(Message::Line(line)) => {
                    self.place(&line);
                    typed = true;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("no dongle left".into()),
            }
            if !screen || !(typed || now >= draw_at || rows() != size) {
                continue;
            }
            draw_at = now + Duration::from_secs(1);
            // The last row is for typing. What is typed there stays: the
            // cursor goes back, and only a new line or size clears it.
            let fresh = typed || rows() != size;
            size = rows();
            let lines = self.draw(unix_ms());
            let mut text = String::from(if fresh { "\x1b[2J" } else { "\x1b7" });
            // Long lines are cut, not wrapped.
            text += "\x1b[?7l\x1b[H";
            for i in 0..size.saturating_sub(2) {
                text += lines.get(i).map_or("", |l| l);
                text += "\x1b[K\r\n";
            }
            text += "\x1b[?7h";
            text += &if fresh { format!("\x1b[{size};1H場所を書いてEnter> ") } else { "\x1b8".into() };
            write!(out, "{text}")?;
            out.flush()?;
        }
        if screen {
            write!(out, "\x1b[?1049l")?;
        }
        Ok(())
    }

    fn place(&mut self, line: &str) {
        let name = printable(line.trim());
        if name.is_empty() {
            return;
        }
        self.tally.go(&name);
        self.log(unix_ms(), "", "place", None, None, None, "", true);
        if self.lines {
            println!("場所: {name}");
        }
    }

    /// True for a new beacon.
    fn news(&mut self, index: usize, at: u64, news: News) -> bool {
        let port = self.dongles[index].name.clone();
        let dongle = &mut self.dongles[index];
        match news {
            News::Connected => {
                dongle.connected = true;
                self.say(at, &format!("{port}: つながった"));
                self.log(at, &port, "connect", None, None, None, "", false);
            }
            News::Lost(why) => {
                dongle.connected = false;
                self.say(at, &format!("{port}: 使えない ({why})。つなぎ直しを続ける"));
                self.log(at, &port, "disconnect", None, None, None, &why, false);
            }
            News::Noise(dbm) => {
                dongle.noise = Some((at, dbm));
                self.say(at, &format!("ノイズ {dbm} dBm"));
                self.log(at, &port, "noise", None, None, Some(dbm), "", false);
            }
            News::Received(Frame::Damaged(b)) => {
                self.unreadable.add(at, String::new(), None);
                self.say(at, &format!("読めない電波 {}", hex(&b)));
                self.log(at, &port, "unreadable", None, None, None, &hex(&b), false);
            }
            News::Received(Frame::Packet(p)) => match read(&p.data, &mut dongle.assembler) {
                Heard::Beacon(b) => {
                    dongle.received += 1;
                    let noise = dongle.noise.map(|n| n.1);
                    self.last = Some((at, b, p.rssi));
                    let new = self.tally.beacon(at, b, p.rssi);
                    self.say(at, &format!("ビーコン #{} 値{} {}", b.seq, b.value, level(p.rssi)));
                    self.log(at, &port, "beacon", Some(b), p.rssi, noise, "", true);
                    return new;
                }
                Heard::Other(what) => {
                    self.say(at, &format!("{what} {}", level(p.rssi)));
                    self.log(at, &port, "other", None, p.rssi, None, &what, false);
                    self.other.add(at, what, p.rssi);
                }
                Heard::Unreadable => {
                    self.say(at, &format!("読めない電波 {} {}", level(p.rssi), hex(&p.data)));
                    self.log(at, &port, "unreadable", None, p.rssi, None, &hex(&p.data), false);
                    self.unreadable.add(at, String::new(), p.rssi);
                }
            },
        }
        false
    }

    fn say(&self, at: u64, text: &str) {
        if self.lines {
            println!("{} {}", time(at), printable(text));
        }
    }

    /// With `safely`, also a loss of power doesn't take it away.
    #[allow(clippy::too_many_arguments)]
    fn log(
        &mut self,
        at: u64,
        port: &str,
        event: &str,
        beacon: Option<Beacon>,
        rssi: Option<i16>,
        noise: Option<i16>,
        detail: &str,
        safely: bool,
    ) {
        let Some(logs) = &self.logs else { return };
        let line = [
            at.to_string(),
            time(at),
            port.into(),
            event.into(),
            field(beacon.map(|b| b.seq)),
            field(beacon.map(|b| b.value)),
            field(rssi),
            field(noise),
            self.tally.places[self.tally.here].name.clone(),
            printable(detail),
        ]
        .join("\t");
        let add = if safely { Logs::add_safely } else { Logs::add };
        self.log_error = add(logs, "beacon-listen", "tsv", HEADER, at, &line).err().map(|e| e.to_string());
        if let (Some(e), true) = (&self.log_error, self.lines) {
            eprintln!("記録できない: {e}");
        }
    }

    fn draw(&self, now: u64) -> Vec<String> {
        let t = &self.tally;
        let ago = |at: u64| format!("{} ({}前)", time(at), span(now.saturating_sub(at)));
        let title = format!("LoRa ビーコン受信   {}   聞いた時間 {}", time(now), span(t.total_ms()));
        let mut out = vec![color(&title, &[BOLD]), String::new()];

        let (values, confirmed) = (t.values(), t.confirmed());
        let counts = values.iter().map(|(v, n)| format!("{v}が{n}回")).collect::<Vec<_>>().join("、");
        out.push(match &confirmed[..] {
            [] if values.is_empty() => "値      まだ".into(),
            [] => format!("値      {}   未確定。同じ値がもう1回来れば確定", color(&counts, &[BOLD, YELLOW])),
            [v] => {
                let bits = format!("{v} (2進 {v:04b})   確定");
                format!("値      {}   {}", color(&bits, &[BOLD, GREEN]), color(&counts, &[DIM]))
            }
            _ => format!("値      {}", color(&format!("確定した値が2つ以上ある: {counts}"), &[BOLD, RED])),
        });
        out.push(match self.last {
            None => "受信    0".into(),
            Some((at, b, rssi)) => {
                format!("受信    {}   最後 {}  {}  連番 {}", t.received, ago(at), level(rssi), b.seq)
            }
        });
        let every = t.interval_ms() / 1000.0;
        out.push(match t.steps() {
            None => format!("受信率  2つ受けるとわかる (送信は約{every:.1}秒おきのはず)"),
            Some(s) => {
                let percent = percent(s.received as f64, s.sent as f64);
                format!("受信率  {percent} (連番で {} / {})   送信は{every:.2}秒おき", s.received, s.sent)
            }
        });

        out.push(String::new());
        for d in &self.dongles {
            let noise = d.noise.map_or("ノイズ ?".into(), |(at, n)| format!("ノイズ {n} dBm ({})", time(at)));
            let state =
                if d.connected { noise } else { color("つながっていない。つなぎ直している", &[RED]) };
            out.push(format!("{}   受信 {}   {state}", d.name, d.received));
        }

        out.push(String::new());
        let extra = |c: &Count| match &c.last {
            None => "0".into(),
            Some((at, what, rssi)) => format!("{}   最後 {}  {}  {what}", c.count, ago(*at), level(*rssi)),
        };
        out.push(format!("ほかの自分たちの電波  {}", color(&extra(&self.other), &[CYAN])));
        out.push(format!("読めない電波          {}", extra(&self.unreadable)));

        out.extend([String::new(), color("場所ごと (送信数は時間から計算)", &[DIM])]);
        // The place in use first, then the latest.
        let here = std::iter::once(t.here);
        for i in here.chain((0..t.places.len()).rev().filter(|&i| i != t.here)) {
            let p = &t.places[i];
            let name = if p.name.is_empty() { "(名前なし)" } else { &p.name };
            let expected = t.expected(p.ms);
            let best = if p.received > 0 { format!("   最強 {}", level(p.best_rssi)) } else { String::new() };
            let line = format!(
                "{} {name}   {}   受信 {} / 約{expected:.0}   {}{best}",
                if i == t.here { "▶" } else { " " },
                span(p.ms),
                p.received,
                percent(p.received as f64, expected),
            );
            out.push(if i == t.here { color(&line, &[BOLD]) } else { line });
        }
        match (&self.logs, &self.log_error) {
            (_, Some(e)) => out.insert(1, color(&format!("記録できない: {e}"), &[BOLD, RED])),
            (None, _) => out.insert(1, color("記録していない (--logs も ./logs もない)", &[YELLOW])),
            _ => {}
        }
        out
    }
}

fn time(ms: u64) -> String {
    Local::at((ms / 1000) as u32).time()
}

/// 1:02:03
fn span(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn percent(part: f64, whole: f64) -> String {
    if whole < 1.0 {
        "-".into()
    } else {
        format!("{:.1}%", (100.0 * part / whole).min(100.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e220::Packet;

    const START: u64 = 1_800_000_000_000;

    fn listener() -> Listener {
        let mut l = Listener::new(&["/dev/a".into(), "/dev/b".into()], 2000, None, false);
        l.news(0, START, News::Connected);
        l
    }

    fn give(l: &mut Listener, dongle: usize, seconds: u64, data: &[u8], rssi: i16) -> bool {
        let packet = Packet { to: Some(0xFFFF), data: data.to_vec(), rssi: Some(rssi) };
        l.news(dongle, START + seconds * 1000, News::Received(Frame::Packet(packet)))
    }

    fn screen(l: &Listener) -> String {
        l.draw(START + 100_000).join("\n")
    }

    fn beacon(value: u8, seq: u16) -> [u8; 6] {
        Beacon { value, seq }.encode()
    }

    #[test]
    fn from_nothing_to_confirmed() {
        let mut l = listener();
        assert!(screen(&l).contains("値      まだ") && screen(&l).contains("/dev/b   受信 0"));
        assert!(give(&mut l, 0, 10, &beacon(9, 500), -137));
        assert!(screen(&l).contains("未確定") && screen(&l).contains("-137 dBm  連番 500"));
        assert!(!give(&mut l, 1, 10, &beacon(9, 500), -135));
        assert!(screen(&l).contains("未確定") && screen(&l).contains("受信    1 "));
        assert!(give(&mut l, 0, 30, &beacon(9, 510), -138));
        let s = screen(&l);
        assert!(s.contains("9 (2進 1001)   確定") && s.contains("10.0% (連番で 1 / 10)"), "{s}");
        give(&mut l, 0, 40, &beacon(3, 515), -138);
        assert!(screen(&l).contains("9 (2進 1001)   確定") && screen(&l).contains("3が1回、9が2回"));
        give(&mut l, 0, 50, &beacon(3, 520), -138);
        assert!(screen(&l).contains("確定した値が2つ以上"));
    }

    #[test]
    fn other_packets_are_no_beacons() {
        let mut l = listener();
        assert!(!give(&mut l, 0, 1, &protocol::Packet::ping(3, 1, 7, 0).encode(), -99));
        assert!(screen(&l).contains("ほかの自分たちの電波") && screen(&l).contains("-99 dBm  3番のping"));
        give(&mut l, 0, 2, &e220::ip::split(&[1; 30], 2, 0, 190).unwrap()[0], -98);
        assert!(screen(&l).contains("-98 dBm  2番のIP"));
        let mut bad = beacon(9, 1);
        bad[4] ^= 1;
        give(&mut l, 0, 3, &bad, -139);
        l.news(0, START + 4000, News::Received(Frame::Damaged(vec![1, 2])));
        assert!(screen(&l).contains("読めない電波          2 ") && screen(&l).contains("値      まだ"));
        assert_eq!((l.other.count, l.unreadable.count, l.tally.received), (2, 2, 0));
    }

    #[test]
    fn places_and_dongles() {
        let mut l = listener();
        l.tally.listened(60_000);
        l.place(" 窓1 右\t ");
        l.tally.listened(200_000);
        give(&mut l, 0, 1, &beacon(9, 1), -130);
        l.news(0, START, News::Noise(-104));
        assert!(screen(&l).contains("ノイズ -104 dBm"));
        l.news(0, START, News::Lost("unplugged".into()));
        let s = screen(&l);
        assert!(s.contains("▶ 窓1 右   0:03:20   受信 1 / 約100   1.0%   最強 -130 dBm"), "{s}");
        assert!(s.contains("  (名前なし)   0:01:00   受信 0 / 約30   0.0%"), "{s}");
        assert!(s.contains("つながっていない"));
        l.place("");
        assert_eq!(l.tally.places.len(), 2);
    }
}

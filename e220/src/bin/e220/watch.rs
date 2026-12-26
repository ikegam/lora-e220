//! `watch`: the state of the range test on one screen. Only reads the logs, of
//! this computer and over ssh of others, and leaves the dongles alone.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use crate::logs::{unix_ms, Local, Logs};
use crate::{catch_stop, stopped, unix, Args, Result};

/// Pings of which the share that arrived is shown.
const SPAN: i64 = 40;
const MARKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
/// A receiver without news for this long is taken off, unless all are.
const GONE_MS: u64 = 300_000;

pub const GREEN: u8 = 32;
pub const YELLOW: u8 = 33;
pub const RED: u8 = 31;
pub const CYAN: u8 = 36;
pub const DIM: u8 = 90;
pub const BOLD: u8 = 1;

struct Ping {
    ms: u64,
    seq: i64,
    rssi: Option<i64>,
}

struct Message {
    ms: u64,
    direction: String,
    peer: String,
    rssi: String,
    text: String,
}

#[derive(Default)]
struct Screen {
    receivers: BTreeMap<String, VecDeque<Ping>>,
    messages: VecDeque<Message>,
    notes: VecDeque<(u64, String, u8)>,
    /// Other computers that can't be reached.
    unreachable: BTreeMap<String, ()>,
    /// Messages that `home` keeps.
    waiting: usize,
}

fn push<T>(list: &mut VecDeque<T>, item: T, max: usize) {
    list.push_back(item);
    if list.len() > max {
        list.pop_front();
    }
}

impl Screen {
    fn ping(&mut self, name: String, ping: Ping) {
        let list = self.receivers.entry(name).or_default();
        // A number much lower than before: the Tab5 has started again.
        if list.back().is_some_and(|last| ping.seq < last.seq - 5) {
            list.clear();
        }
        push(list, ping, 400);
    }

    /// A line of home-*.csv.
    fn home(&mut self, host: &str, line: &str) {
        let f: Vec<_> = line.split(',').collect();
        let (Some(ms), [_, event, _, seq, rssi, ..]) = (time(line), &f[..]) else { return };
        let (text, color) = match *event {
            "ping" => {
                let Ok(seq) = seq.parse() else { return };
                return self.ping(format!("{host} 返事役"), Ping { ms, seq, rssi: rssi.parse().ok() });
            }
            "busy" => ("混雑のため送信をやめた".into(), YELLOW),
            "bench" => (format!("速度測定に答えた ({seq}個受信)"), CYAN),
            "disconnect" => ("返事役のドングルが外れた".into(), RED),
            "connect" => ("返事役のドングルにつながった".into(), DIM),
            _ => return,
        };
        push(&mut self.notes, (ms, text, color), 50);
    }

    /// A line of listen-*.csv.
    fn listen(&mut self, host: &str, line: &str) {
        let f: Vec<_> = line.split(',').collect();
        let (Some(ms), [_, port, "ping", _, _, seq, rssi]) = (time(line), &f[..]) else { return };
        let Ok(seq) = seq.parse() else { return };
        let port = port.rsplit('/').next().unwrap_or(port);
        self.ping(format!("{host} {}", printable(port)), Ping { ms, seq, rssi: rssi.parse().ok() });
    }

    /// A line of messages-*.tsv.
    fn message(&mut self, line: &str) {
        let f: Vec<_> = line.splitn(5, '\t').collect();
        let (Some(ms), [_, direction, peer, rssi, text]) = (time(line), &f[..]) else { return };
        let [direction, peer, rssi, text] = [direction, peer, rssi, text].map(|s| printable(s));
        push(&mut self.messages, Message { ms, direction, peer, rssi, text }, 50);
    }

    fn draw(&self, now: u64) -> Vec<String> {
        let mut out = vec![color(&format!("LoRa 受信状況   {}", clock(now)), &[BOLD]), String::new()];
        let latest = |l: &VecDeque<Ping>| l.back().map_or(0, |p| p.ms);
        match self.receivers.values().map(latest).max() {
            None => out.push("まだTab5の電波を受けていません".into()),
            Some(newest) => self.draw_receivers(now, newest, &mut out),
        }
        for name in self.unreachable.keys() {
            out.push(color(&format!("{name}: つながりません。つなぎ直しています"), &[YELLOW]));
        }
        let waiting = match self.waiting {
            0 => String::new(),
            n => color(&format!("   家で預かり中 {n}通"), &[YELLOW]),
        };
        out.extend([String::new(), color("メッセージ (新しい順)", &[DIM]) + &waiting]);
        if self.messages.is_empty() {
            out.push(color("まだありません", &[DIM]));
        }
        for m in self.messages.iter().rev().take(8) {
            let to = |c| color(&format!("家 → {}番", m.peer), &[c]);
            let line = match &m.direction[..] {
                "in" => {
                    let rssi = if m.rssi.is_empty() { String::new() } else { format!("{}dBm", m.rssi) };
                    let from = color(&format!("{}番 → 家", m.peer), &[CYAN]);
                    format!("{from}  {}  {}", color(&m.text, &[BOLD]), color(&rssi, &[DIM]))
                }
                "out" => format!("{}  {}  {}", to(GREEN), m.text, color("届いた", &[DIM])),
                _ => format!("{}  {}  {}", to(RED), m.text, color("届かなかった", &[RED])),
            };
            out.push(format!("{}  {line}", clock(m.ms)));
        }
        out.extend([String::new(), color("できごと", &[DIM])]);
        out.extend(self.notes.iter().rev().take(4).map(|(ms, t, c)| format!("{}  {}", clock(*ms), color(t, &[*c]))));
        out
    }

    fn draw_receivers(&self, now: u64, newest: u64, out: &mut Vec<String>) {
        let last = |l: &VecDeque<Ping>| l.back().map_or((0, 0), |p| (p.ms, p.seq));
        let shown: Vec<_> = self.receivers.iter().filter(|(_, l)| newest - last(l).0 <= GONE_MS).collect();
        let top = shown.iter().map(|(_, l)| last(l).1).max().unwrap_or(0);
        let age = now.saturating_sub(newest) / 1000;
        out.push(match age {
            0..=8 => color(&format!("● 受信中   ping #{top}   {age}秒前"), &[GREEN, BOLD]),
            9..=30 => color(&format!("▲ 途切れています   最後は{age}秒前 #{top}"), &[YELLOW, BOLD]),
            _ => color(&format!("✕ 届いていません   最後は{}分{}秒前 #{top}", age / 60, age % 60), &[RED, BOLD]),
        });
        out.push(String::new());
        let share = format!("直近{SPAN}回");
        let head = pad("受信機", 20) + &pad("強さ", 10) + &pad(&share, 14) + "強さの変化 (新しいほど右、×は抜け)";
        out.push(color(&head, &[DIM]));
        let start = shown.iter().filter_map(|(_, l)| l.front()).map(|p| p.seq).min().unwrap_or(0);
        let start = start.max(top - SPAN + 1);
        for (name, list) in shown {
            let got: BTreeMap<_, _> = list.iter().map(|p| (p.seq, p.rssi)).collect();
            let graph: String = (start..=top)
                .map(|seq| match got.get(&seq) {
                    None => color("×", &[RED]),
                    Some(rssi) => {
                        let mark = rssi.map_or(7, |r| ((r + 130) * 8).div_euclid(110).clamp(0, 7));
                        color(&MARKS[mark as usize].to_string(), &[level(*rssi)])
                    }
                })
                .collect();
            let strength = match got.get(&top) {
                None => color("抜け", &[RED]),
                Some(None) => color("強すぎ", &[DIM]),
                Some(Some(r)) => color(&format!("{r}dBm"), &[level(Some(*r))]),
            };
            let share = format!("{}/{}", got.range(start..=top).count(), top - start + 1);
            out.push(pad(name, 20) + &pad(&strength, 10) + &pad(&share, 14) + &graph);
        }
    }
}

/// The time at the start of a line. None for headers and half lines.
fn time(line: &str) -> Option<u64> {
    line.split([',', '\t']).next()?.parse().ok()
}

pub fn printable(s: &str) -> String {
    s.replace(char::is_control, ".")
}

fn clock(ms: u64) -> String {
    Local::at((ms / 1000) as u32).time()
}

fn level(rssi: Option<i64>) -> u8 {
    match rssi {
        None => DIM,
        Some(r) if r > -90 => GREEN,
        Some(r) if r > -115 => YELLOW,
        Some(_) => RED,
    }
}

pub fn color(text: &str, codes: &[u8]) -> String {
    let codes: Vec<_> = codes.iter().map(u8::to_string).collect();
    format!("\x1b[{}m{text}\x1b[0m", codes.join(";"))
}

/// Columns on the terminal: Japanese takes two, colors none.
fn width(text: &str) -> usize {
    let mut escape = false;
    let mut width = 0;
    for c in text.chars() {
        match c {
            '\x1b' => escape = true,
            'm' if escape => escape = false,
            _ if escape => {}
            '\u{2E80}'..='\u{FFEF}' => width += 2,
            _ => width += 1,
        }
    }
    width
}

pub fn pad(text: &str, size: usize) -> String {
    text.to_string() + &" ".repeat(size.saturating_sub(width(text)))
}

/// Today's file of one kind, as it grows.
struct Follow {
    kind: &'static str,
    extension: &'static str,
    day: String,
    position: u64,
}

impl Follow {
    fn new(kind: &'static str, extension: &'static str) -> Self {
        Self { kind, extension, day: String::new(), position: 0 }
    }

    /// The lines that are new.
    fn lines(&mut self, logs: &Logs) -> Vec<String> {
        let today = Local::at(unix()).day();
        // The end of yesterday's first.
        let mut lines = self.read(logs).unwrap_or_default();
        if self.day != today {
            self.day = today;
            self.position = 0;
            lines.extend(self.read(logs).unwrap_or_default());
        }
        lines
    }

    fn read(&mut self, logs: &Logs) -> Option<Vec<String>> {
        let mut file = std::fs::File::open(logs.0.join(format!("{}-{}.{}", self.kind, self.day, self.extension))).ok()?;
        if file.metadata().ok()?.len() < self.position {
            self.position = 0; // another file
        }
        file.seek(SeekFrom::Start(self.position)).ok()?;
        let mut new = Vec::new();
        file.read_to_end(&mut new).ok()?;
        new.truncate(new.iter().rposition(|&b| b == b'\n')? + 1);
        self.position += new.len() as u64;
        Some(String::from_utf8_lossy(&new).lines().map(Into::into).collect())
    }
}

/// Lines of listen-*.csv on another computer; None when it can't be reached.
fn follow_remote(host: &str, send: &Sender<(String, Option<String>)>) {
    let name = host.trim_end_matches(".local").to_string();
    loop {
        let day = Local::at(unix()).day();
        let child = Command::new("ssh")
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "ServerAliveInterval=10", "--", host])
            .arg(format!("tail -n 400 -F work/lora-e220/logs/listen-{day}.csv"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            for line in child.stdout.take().into_iter().flat_map(|out| BufReader::new(out).split(b'\n')) {
                let Ok(line) = line else { break };
                let line = String::from_utf8_lossy(&line).into_owned();
                if send.send((name.clone(), Some(line))).is_err() || Local::at(unix()).day() != day {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        if Local::at(unix()).day() == day && send.send((name.clone(), None)).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

pub fn rows() -> usize {
    // SAFETY: winsize is plain data that the call fills in.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size);
        size
    };
    if size.ws_row > 0 { size.ws_row as usize } else { 24 }
}

pub fn run(args: &mut Args) -> Result<()> {
    let logs = Logs::from_args(args)?.ok_or("--logs DIR is missing, and there is no folder ./logs")?;
    args.finish()?;
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    let (send, receive) = mpsc::channel();
    for host in args.ports.clone() {
        let send = send.clone();
        std::thread::spawn(move || follow_remote(&host, &send));
    }
    catch_stop();
    let (mut home, mut listen) = (Follow::new("home", "csv"), Follow::new("listen", "csv"));
    let mut messages = Follow::new("messages", "tsv");
    let mut screen = Screen::default();
    let mut out = std::io::stdout();
    // Another screen, without a cursor; back again at the end.
    write!(out, "\x1b[?1049h\x1b[?25l")?;
    let mut result = Ok(());
    while !stopped() && result.is_ok() {
        home.lines(&logs).iter().for_each(|l| screen.home(&host, l));
        listen.lines(&logs).iter().for_each(|l| screen.listen(&host, l));
        messages.lines(&logs).iter().for_each(|l| screen.message(l));
        for (name, line) in receive.try_iter() {
            match line {
                Some(line) => {
                    screen.unreachable.remove(&name);
                    screen.listen(&name, &line);
                }
                None => {
                    screen.unreachable.insert(name, ());
                }
            }
        }
        screen.waiting = std::fs::read(logs.0.join("outbox.tsv")).map_or(0, |b| b.lines().count());
        let lines: String = screen.draw(unix_ms()).iter().take(rows() - 1).map(|l| format!("{l}\x1b[K\n")).collect();
        result = write!(out, "\x1b[H{lines}\x1b[J").and_then(|_| out.flush());
        std::thread::sleep(Duration::from_millis(500));
    }
    write!(out, "\x1b[?25h\x1b[?1049l")?;
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(screen: &Screen, now: u64) -> String {
        let text = screen.draw(now).join("\n");
        let mut parts = text.split('\x1b');
        let first = parts.next().unwrap().to_string();
        first + &parts.map(|p| p.split_once('m').unwrap().1).collect::<String>()
    }

    #[test]
    fn shows_what_the_logs_say() {
        let mut s = Screen::default();
        assert!(plain(&s, 0).contains("まだTab5の電波を受けていません"));
        s.home("lager", "unix_ms,event,from,seq,rssi_home_dbm,home_count");
        for (i, rssi) in [(1, "-50"), (2, "-130"), (4, "")] {
            s.home("lager", &format!("{},ping,3,{i},{rssi},{i}", i * 5000));
        }
        s.listen("lager", "15000,/dev/ttyUSB1,ping,3,1,3,-100");
        s.listen("lager", "15000,/dev/ttyUSB1,text,3,1,900,-100");
        s.home("lager", "16000,busy,,,,");
        s.message("17000\tin\t3\t-60\t公園\x1b[2J");
        s.message("18000\tlost\t3\t\tx\ty");
        s.waiting = 2;
        let text = plain(&s, 23_000);
        for want in [
            "● 受信中   ping #4   3秒前",
            "lager ttyUSB1       抜け      1/4           ××▃×",
            "lager 返事役        強すぎ    3/4           ▆▁×█",
            "3番 → 家  公園.[2J  -60dBm",
            "家 → 3番  x.y  届かなかった",
            "家で預かり中 2通",
            "混雑のため送信をやめた",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert!(plain(&s, 40_000).contains("▲ 途切れています   最後は20秒前"));
        assert!(plain(&s, 145_000).contains("✕ 届いていません   最後は2分5秒前"));
        // A receiver that was unplugged goes, and a restart begins anew.
        s.home("lager", "400000,ping,3,1,-50,9");
        let text = plain(&s, 400_000);
        assert!(text.contains("1/1 ") && !text.contains("ttyUSB1"), "{text}");
    }

    #[test]
    fn follows_a_growing_file() {
        let dir = std::env::temp_dir().join(format!("e220-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let logs = Logs(dir.clone());
        let mut f = Follow::new("home", "csv");
        assert!(f.lines(&logs).is_empty());
        logs.add("home", "csv", "head\n", unix_ms(), "1,a").unwrap();
        assert_eq!(f.lines(&logs), ["head", "1,a"]);
        assert!(f.lines(&logs).is_empty());
        let path = dir.join(format!("home-{}.csv", f.day));
        let mut file = std::fs::File::options().append(true).open(path).unwrap();
        file.write_all(b"2,").unwrap();
        assert!(f.lines(&logs).is_empty());
        file.write_all(b"b\n").unwrap();
        assert_eq!(f.lines(&logs), ["2,b"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

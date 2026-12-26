//! `e220 beacon` in both directions, with made-up modems on pseudo terminals.
//! No hardware.
#![cfg(all(feature = "linux", target_os = "linux"))]

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use e220::beacon::Beacon;
use e220::linux::Pty;
use e220::protocol::Packet;

const ASK: [u8; 5] = [0xFF, 0xFF, 0xC1, 0xA0, 5];
const CLEAR: [u8; 4] = [0xFF, 0xFF, 0xF0, 0xA1];

/// Held while a pseudo terminal is made or a program started. Otherwise a
/// program of another test could inherit the terminal, which then stays open
/// after it was "unplugged" here.
static STARTING: Mutex<()> = Mutex::new(());

fn open(link: &Path) -> Pty {
    let _alone = STARTING.lock().unwrap();
    Pty::open(link).unwrap()
}

/// A modem in Strict Mode, as far as the beacon needs one.
struct Modem {
    link: PathBuf,
    pty: Option<Pty>,
    /// Register 0xA1.
    flags: u8,
    /// Drops the next packets, as on a busy channel.
    busy: u32,
    silent: bool,
    questions: u32,
}

impl Modem {
    fn new(link: PathBuf) -> Self {
        let pty = Some(open(&link));
        // Old flags must not be taken for new ones.
        Self { link, pty, flags: 4, busy: 0, silent: false, questions: 0 }
    }

    fn plug(&mut self) {
        self.pty = Some(open(&self.link));
    }

    fn frame(&mut self, body: &[u8]) {
        let mut b = vec![body.len() as u8 + 1];
        b.extend(body);
        b.push(b.iter().fold(0, |x, y| x ^ y));
        self.pty.as_mut().unwrap().write(&b);
    }

    fn receive(&mut self, data: &[u8], rssi: i16) {
        self.frame(&[&[0xFF, 0xFF], data, &[e220::rssi_byte(rssi)]].concat());
    }

    /// Answers questions; returns the packets that go on the air.
    fn run(&mut self) -> Vec<Vec<u8>> {
        let mut sent = vec![];
        let mut buf = [0; 512];
        while let Some(n) = self.pty.as_mut().and_then(|p| p.read(&mut buf).unwrap()) {
            let b = &buf[..n];
            if b == ASK || b == CLEAR {
                self.questions += 1;
                if self.silent {
                    continue;
                }
                let status = [0, self.flags, 0, e220::rssi_byte(-105), e220::rssi_byte(-60)];
                if b == ASK {
                    self.frame(&[&ASK[..], &status].concat());
                } else {
                    self.flags = 0;
                    self.frame(&[&CLEAR[..], &[0]].concat());
                }
            } else if self.busy > 0 {
                self.busy -= 1;
                self.flags = 4;
            } else {
                assert_eq!(b[..3], [0xFF, 0xFF, 0], "to everyone, on channel 0");
                sent.push(b[3..].to_vec());
            }
        }
        sent
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("e220-beacon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// The columns of the lines of a log.
    fn log(&self, kind: &str) -> Vec<Vec<String>> {
        let Ok(files) = std::fs::read_dir(self.0.join("logs")) else { return vec![] };
        let mut files: Vec<_> = files.map(|f| f.unwrap().path()).collect();
        files.sort();
        files.retain(|f| f.file_name().unwrap().to_str().unwrap().starts_with(kind));
        let text: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
        let lines = text.lines().filter(|l| !l.starts_with("unix_ms"));
        lines.map(|l| l.split('\t').map(String::from).collect()).collect()
    }

    fn events(&self, kind: &str, event: &str) -> Vec<Vec<String>> {
        let column = if kind == "beacon-send" { 2 } else { 3 };
        self.log(kind).into_iter().filter(|l| l[column] == event).collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Program(Child);

impl Program {
    fn start(dir: &Path, options: &str, ports: &[&Path]) -> Self {
        let mut words = options.split_whitespace();
        let out = File::create(dir.join(format!("{}.txt", options.split(' ').next().unwrap()))).unwrap();
        let _alone = STARTING.lock().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_e220"))
            .args(["beacon", words.next().unwrap()])
            .args(ports)
            .args(words)
            .arg("--logs")
            .arg(dir.join("logs"))
            .stdin(Stdio::piped())
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        Self(child)
    }

    fn type_line(&mut self, line: &str) {
        writeln!(self.0.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    fn stop(mut self) {
        // SAFETY: our own child, not waited for yet.
        unsafe { libc::kill(self.0.id() as i32, libc::SIGTERM) };
        assert!(self.0.wait().unwrap().success());
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Repeats `f` until it is true.
fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn from_one_side_to_the_other() {
    let dir = Dir::new("both");
    let (mut a, mut b, mut c) = (Modem::new(dir.0.join("a")), Modem::new(dir.0.join("b")), Modem::new(dir.0.join("c")));
    let mut listener = Program::start(&dir.0, "listen --every 1", &[&b.link, &c.link]);
    until("not listening", || dir.events("beacon-listen", "connect").len() == 2);
    listener.type_line("窓1 右");
    until("no place", || dir.events("beacon-listen", "place").len() == 1);
    let sender = Program::start(&dir.0, "send --value 9 --every 1", &[&a.link]);

    // The second one gets lost on the way; both dongles hear the others.
    let mut air = vec![];
    until("nothing sent", || {
        for packet in a.run() {
            if air.len() != 1 {
                b.receive(&packet, -131);
                c.receive(&packet, -133);
            }
            air.push(packet);
        }
        b.run();
        c.run();
        air.len() == 3 && dir.events("beacon-listen", "beacon").len() == 4
    });
    b.receive(&Packet::ping(3, 1, 5, 0).encode(), -99);
    b.receive(b"noise!", -139);
    until("not logged", || {
        b.run();
        dir.events("beacon-listen", "other").len() == 1 && dir.events("beacon-listen", "unreadable").len() == 1
    });
    until("no noise", || {
        b.run();
        c.run();
        !dir.events("beacon-listen", "noise").is_empty()
    });
    sender.stop();
    listener.stop();

    let sent: Vec<_> = air.iter().map(|p| Beacon::decode(p).unwrap()).collect();
    assert!(sent.windows(2).all(|w| w[1].seq == w[0].seq.wrapping_add(1) && w[1].value == 9));
    // The two dongles may be heard in either order.
    let heard = dir.events("beacon-listen", "beacon");
    let heard: Vec<_> = heard.iter().filter(|l| l[2] == b.link.to_str().unwrap()).collect();
    assert_eq!(heard[0][4..7], [sent[0].seq.to_string(), "9".into(), "-131".into()]);
    assert_eq!(heard[0][8], "窓1 右");
    assert_eq!(dir.events("beacon-listen", "noise")[0][7], "-105");
    let shown = std::fs::read_to_string(dir.0.join("listen.txt")).unwrap();
    for text in ["9 (2進 1001)   確定", "受信    2 ", "連番で 1 / 2", "▶ 窓1 右", "3番のping"] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
}

#[test]
fn a_busy_channel_uses_up_no_number() {
    let dir = Dir::new("busy");
    let mut modem = Modem::new(dir.0.join("a"));
    modem.busy = 1;
    let sender = Program::start(&dir.0, "send --value 0 --every 1", &[&modem.link]);
    let mut air = vec![];
    until("nothing sent", || {
        air.extend(modem.run());
        dir.events("beacon-send", "sent").len() == 2
    });
    sender.stop();
    let (busy, sent) = (dir.events("beacon-send", "busy"), dir.events("beacon-send", "sent"));
    assert_eq!((busy.len(), &busy[0][3]), (1, &sent[0][3]));
    assert_eq!(Beacon::decode(&air[1]).unwrap().seq.to_string(), sent[1][3]);
    assert_eq!(dir.events("beacon-send", "stop").len(), 1);
}

#[test]
fn goes_on_after_the_dongle_was_out() {
    let dir = Dir::new("plug");
    let (mut a, mut b) = (Modem::new(dir.0.join("a")), Modem::new(dir.0.join("b")));
    let _listener = Program::start(&dir.0, "listen --every 1", &[&b.link]);
    let _sender = Program::start(&dir.0, "send --value 5 --every 1", &[&a.link]);
    let mut air = vec![];
    until("nothing sent", || {
        air.extend(a.run());
        b.run();
        dir.events("beacon-send", "sent").len() == 1 && dir.events("beacon-listen", "connect").len() == 1
    });
    (a.pty, b.pty) = (None, None);
    until("not noticed", || {
        dir.events("beacon-send", "disconnect").len() == 1 && dir.events("beacon-listen", "disconnect").len() == 1
    });
    sleep(Duration::from_millis(2500));
    a.plug();
    b.plug();
    until("no second packet", || {
        for packet in a.run() {
            b.receive(&packet, -120);
            air.push(packet);
        }
        b.run();
        dir.events("beacon-listen", "beacon").len() == 1
    });
    let seq: Vec<_> = air.iter().map(|p| Beacon::decode(p).unwrap().seq).collect();
    assert_eq!(seq[1], seq[0].wrapping_add(1), "keeps counting");
}

#[test]
fn sends_even_if_the_modem_says_nothing() {
    let dir = Dir::new("silent");
    let mut modem = Modem::new(dir.0.join("a"));
    modem.silent = true;
    let _sender = Program::start(&dir.0, "send --value 5 --every 1", &[&modem.link]);
    let mut air = vec![];
    until("nothing sent", || {
        air.extend(modem.run());
        air.len() == 2
    });
    assert!(modem.questions >= 2);
    assert_ne!(Beacon::decode(&air[0]), Beacon::decode(&air[1]));
}

#[test]
fn wrong_options() {
    for (options, message) in [
        ("send x --value 16", "0 to 15"),
        ("send x", "--value is missing"),
        ("send x --value 1 --every 0.5", "bad value"),
        ("listen", "PORT is missing"),
        ("shout x", "beacon send PORT"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_e220")).arg("beacon").args(options.split(' ')).output().unwrap();
        let text = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success() && text.contains(message), "{options}: {text}");
    }
}

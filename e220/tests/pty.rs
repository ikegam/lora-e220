//! The Linux port and the command line tool against a made-up modem on a pty.
//! What the modem does is taken from the datasheet and exp/; no hardware.
#![cfg(all(feature = "linux", target_os = "linux"))]

use std::ffi::CStr;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::FromRawFd;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use e220::linux::SerialPort;
use e220::protocol::{Decoder, Kind, Packet, Rx, Text};
use e220::{Baud, Config, Configurator, Event, Frame, MayLosePacket, Modem, SetupError, Strict, Target, Transport};

fn xor(b: &[u8]) -> u8 {
    b.iter().fold(0, |x, b| x ^ b)
}

/// Registers and habits of the made-up modem.
struct Fake {
    registers: [u8; 256],
    config_mode: bool,
    /// Ignores writes to this register.
    stuck: Option<u8>,
    /// Reads and writes of the tag must be one register at a time.
    single_tag: bool,
    /// Every packet written, with its header.
    sent: Vec<Vec<u8>>,
    /// Drops the next n packets because the channel is busy (Strict Mode).
    busy: u32,
    /// Answers pings and texts like `home`; the first n packets get lost.
    home: Option<u32>,
}

impl Fake {
    fn new(config_mode: bool) -> Self {
        let mut registers = [0; 256];
        registers[..11].copy_from_slice(&[0, 3, 0xE8, 0x21, 0, 0xC3, 0xFF, 0xFF, 0x20, 0x14, 0x0D]);
        registers[0xA0..0xA5].copy_from_slice(&[0, 2, 9, 0x92, 0xC7]);
        registers[0xE0..0xF0].fill(0xFF);
        Self { registers, config_mode, stuck: None, single_tag: false, sent: Vec::new(), busy: 0, home: None }
    }

    fn strict(&self) -> bool {
        self.registers[9] & 0x40 != 0
    }

    /// Adds size and checksum if they are on.
    fn frame(&self, body: &[u8]) -> Vec<u8> {
        let mut b = body.to_vec();
        if self.strict() {
            let checksum = self.registers[9] >> 3 & 1;
            if self.registers[9] & 4 != 0 {
                b.insert(0, body.len() as u8 + checksum);
            }
            if checksum == 1 {
                b.push(xor(&b));
            }
        }
        b
    }

    fn radio(&self, payload: &[u8]) -> Vec<u8> {
        let to: &[u8] = if self.strict() && self.registers[9] & 0x20 != 0 { &[0, 3] } else { &[] };
        self.frame(&[to, payload, &[0xC7]].concat())
    }

    /// Reacts to one write.
    fn answer(&mut self, mut b: Vec<u8>) -> Vec<u8> {
        if self.strict() && self.registers[9] & 0x10 != 0 {
            if xor(&b) != 0 {
                return if self.config_mode { self.frame(&[0xFF; 3]) } else { vec![] };
            }
            b.pop();
        }
        if self.config_mode {
            let error = self.frame(&[0xFF; 3]);
            let &[command, start, n, ref values @ ..] = &b[..] else { return error };
            let range = start as usize..start as usize + n as usize;
            match command {
                _ if self.single_tag && start >= 0xE0 && n > 1 => return error,
                0xC1 if values.is_empty() => {}
                // Two registers from 0x09 at once are refused (strict.rb).
                0xC0 if values.len() == n as usize && !(start == 9 && n > 1) => {
                    for (r, &v) in range.clone().zip(values) {
                        if self.stuck != Some(r as u8) {
                            self.registers[r] = v;
                        }
                    }
                }
                _ => return error,
            }
            let mut shown = self.registers;
            shown[6..8].fill(0); // the key can't be read
            return self.frame(&[&[0xC1, start, n], &shown[range]].concat());
        }
        match b[..] {
            [0xFF, 0xFF, 0xC1, start, n] if self.strict() => {
                self.frame(&[&b[..], &self.registers[start as usize..][..n as usize]].concat())
            }
            [0xFF, 0xFF, 0xF0, register] if self.strict() => {
                self.registers[register as usize] = 0;
                self.frame(&[&b[..], &[0]].concat())
            }
            _ if self.busy > 0 => {
                self.busy -= 1;
                self.registers[0xA1] |= 4;
                self.registers[0xA2] += 1;
                vec![]
            }
            [0xC0, 0xC1, 0xC2, 0xC3, 0, 2] if !self.strict() => vec![0xC1, 0, 2, 0x92, 0xC7],
            _ => {
                self.sent.push(b.clone());
                self.home(&b[3..]).map_or(vec![], |p| self.radio(&p))
            }
        }
    }

    fn home(&mut self, payload: &[u8]) -> Option<Vec<u8>> {
        let lose = self.home.as_mut()?;
        if *lose > 0 {
            *lose -= 1;
            return None;
        }
        let (kind, from, to, seq) = match (Packet::decode(payload), Text::decode(payload)) {
            (Some(p), _) if p.kind == Kind::Ping => (Kind::Pong, p.to, p.from, p.seq),
            (_, Some(t)) => (Kind::Ack, t.to, t.from, t.seq),
            _ => return None,
        };
        let p = Packet { kind, from, to, seq, unix: 1_798_254_000, home_rssi: Some(-64), home_count: 1 };
        Some(p.encode().to_vec())
    }
}

/// Runs a [`Fake`] on the master side.
struct Pty {
    path: String,
    master: File,
    fake: Arc<Mutex<Fake>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Pty {
    fn new(fake: Fake) -> Self {
        // SAFETY: plain calls; the descriptor and the name buffer are valid.
        let (master, path) = unsafe {
            let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC);
            assert!(fd >= 0 && libc::grantpt(fd) == 0 && libc::unlockpt(fd) == 0);
            let mut name = [0; 64];
            assert_eq!(libc::ptsname_r(fd, name.as_mut_ptr(), name.len()), 0);
            (File::from_raw_fd(fd), CStr::from_ptr(name.as_ptr()).to_str().unwrap().to_string())
        };
        let fake = Arc::new(Mutex::new(fake));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (mut port, fake, stop) = (master.try_clone().unwrap(), fake.clone(), stop.clone());
            thread::spawn(move || {
                let mut got = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    let mut buf = [0; 512];
                    match port.read(&mut buf) {
                        Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                        // A pause ends what was written.
                        _ if !got.is_empty() => {
                            let reply = fake.lock().unwrap().answer(std::mem::take(&mut got));
                            let _ = port.write_all(&reply);
                        }
                        // EIO: nobody has the port open.
                        _ => {}
                    }
                    thread::sleep(Duration::from_millis(3));
                }
            })
        };
        Self { path, master, fake, stop, thread: Some(thread) }
    }

    fn open(&self, baud: Baud) -> SerialPort {
        SerialPort::open(&self.path, baud).unwrap()
    }

    fn setup(&self) -> Configurator<SerialPort, impl FnMut() -> u64> {
        Configurator::new(self.open(Baud::B9600), clock())
    }

    fn registers(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        self.fake.lock().unwrap().registers[range].to_vec()
    }

    /// Output of the tool and whether it succeeded.
    fn cli(&self, command: &str, options: &str) -> (bool, String) {
        let Output { status, stdout, stderr } = Command::new(env!("CARGO_BIN_EXE_e220"))
            .args([command, &self.path])
            .args(options.split_whitespace())
            .output()
            .unwrap();
        (status.success(), String::from_utf8([stdout, stderr].concat()).unwrap())
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn clock() -> impl Fn() -> u64 + Copy {
    let start = Instant::now();
    move || start.elapsed().as_millis() as u64
}

/// The next event within 2 s.
fn next<F: e220::Framer>(m: &mut Modem<SerialPort, F>, now: impl Fn() -> u64) -> Event<F::Item> {
    let end = now() + 2000;
    while now() < end {
        if let Some(e) = m.poll(now()).unwrap() {
            return e;
        }
        m.wait(10);
    }
    panic!("nothing came");
}

fn strict_config() -> Config {
    Config { strict: Some(Strict::default()), ..Config::new(3) }
}

fn strict_fake(config_mode: bool) -> Fake {
    let mut f = Fake::new(config_mode);
    f.registers[9..11].copy_from_slice(&[0x6C, 0x60]);
    f
}

#[test]
fn settings_round_trip() {
    let pty = Pty::new(Fake::new(true));
    let mut setup = pty.setup();
    let m = setup.read().unwrap();
    assert_eq!((m.version, m.config()), (0x20, Ok(Config::new(3))));
    for config in [strict_config(), Config { address: 9, ..strict_config() }, Config::new(4)] {
        setup.write(&config).unwrap();
        assert_eq!(setup.read().unwrap().config(), Ok(config));
    }
    assert_eq!(pty.registers(0..11), [0, 4, 0xE8, 0x21, 0, 0xC3, 0xFF, 0xFF, 0x20, 0x14, 0x0D]);
    // With checksums on commands, and a new Configurator that doesn't know.
    let s = Strict { tx_checksum: true, ..Strict::default() };
    setup.write(&Config { strict: Some(s), ..Config::new(4) }).unwrap();
    drop(setup);
    let mut setup = pty.setup();
    assert_eq!(setup.read().unwrap().config().unwrap().strict, Some(s));
    setup.write(&Config::new(4)).unwrap();
    assert_eq!(pty.registers(9..11), [0x14, 0x0D]);
}

#[test]
fn failed_writes_are_noticed() {
    // Strict Mode doesn't stay on if the carrier sense time can't be set.
    let pty = Pty::new(Fake { stuck: Some(10), ..Fake::new(true) });
    let got = pty.setup().write(&strict_config());
    assert!(matches!(got, Err(SetupError::NotWritten { register: 10 })), "{got:?}");
    assert_eq!(pty.registers(9..11), [0x14, 0x0D]);

    let mut other = Fake::new(true);
    other.registers[8] = 0x28;
    let pty = Pty::new(other);
    assert!(matches!(pty.setup().write(&Config::new(1)), Err(SetupError::Version(0x28))));
    assert_eq!(pty.registers(0..2), [0, 3]);

    let pty = Pty::new(Fake::new(false));
    assert!(matches!(pty.setup().read(), Err(SetupError::NoReply)));
}

#[test]
fn packets_in_both_modes() {
    for (config, fake) in [(Config::new(3), Fake::new(false)), (strict_config(), strict_fake(false))] {
        let pty = Pty::new(fake);
        let now = clock();
        let mut m = Modem::new(pty.open(config.baud), config).unwrap();
        // All byte values get through the port unchanged.
        let all: Vec<u8> = (0..=255).collect();
        for data in [&all[..128], &all[128..]] {
            let bytes = pty.fake.lock().unwrap().radio(data);
            let (a, b) = bytes.split_at(50);
            (&pty.master).write_all(a).unwrap();
            thread::sleep(Duration::from_millis(5));
            (&pty.master).write_all(b).unwrap();
            let Event::Received { item: Frame::Packet(p), .. } = next(&mut m, now) else { panic!() };
            assert_eq!((&p.data[..], p.rssi), (data, Some(-57)));
            assert_eq!(p.to, config.strict.map(|_| 3));
        }
        thread::sleep(Duration::from_millis(60));
        m.ask_status(now(), MayLosePacket).unwrap();
        let Event::Status(s) = next(&mut m, now) else { panic!() };
        assert_eq!((s.ambient_rssi, s.last_rssi), (-110, Some(-57)));
        assert_eq!(s.send_overflow(), config.strict.map(|_| true));
        m.send(now(), Target::Address { address: 1, channel: 0 }, &all[..197]).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(pty.fake.lock().unwrap().sent, [[&[0, 1, 0], &all[..197]].concat()]);
    }
}

#[test]
fn ping_and_pong_through_the_library() {
    for (config, fake) in [(Config::new(3), Fake::new(false)), (strict_config(), strict_fake(false))] {
        let pty = Pty::new(Fake { home: Some(0), ..fake });
        let now = clock();
        let mut m = Modem::with_framer(pty.open(config.baud), config, Decoder::new(&config)).unwrap();
        m.send(now(), Target::Address { address: 1, channel: 0 }, &Packet::ping(3, 1, 7, 0).encode()).unwrap();
        let Event::Received { item: Rx::Packet(p, rssi), .. } = next(&mut m, now) else { panic!() };
        assert_eq!((p.kind, p.seq, p.home_rssi, rssi), (Kind::Pong, 7, Some(-64), Some(-57)));
    }
}

#[test]
fn a_closed_port_is_an_error() {
    let pty = Pty::new(Fake::new(false));
    let mut port = pty.open(Baud::B115200);
    assert_eq!(port.read(&mut [0; 8]).unwrap(), 0);
    // Nobody else gets in meanwhile (root would).
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(SerialPort::open(&pty.path, Baud::B9600).err().unwrap().raw_os_error(), Some(libc::EBUSY));
    }
    drop(pty);
    // Another test's child process may hold the other end until it has started.
    let end = Instant::now() + Duration::from_secs(2);
    let e = loop {
        match port.read(&mut [0; 8]) {
            Err(e) => break e,
            Ok(_) if Instant::now() < end => thread::sleep(Duration::from_millis(5)),
            Ok(n) => panic!("still open, {n} bytes"),
        }
    };
    assert!(e.kind() == ErrorKind::UnexpectedEof || e.raw_os_error() == Some(libc::EIO), "{e}");
}

#[test]
fn cli_settings() {
    let pty = Pty::new(Fake::new(true));
    let (ok, text) = pty.cli("info", "");
    assert!(ok && text.contains("SF7 / 125 kHz") && text.contains("strict     off"), "{text}");
    let (ok, _) = pty.cli("config", "--address 7 --sf 9 --dry-run");
    assert!(ok);
    assert_eq!(pty.registers(0..3), [0, 3, 0xE8]);
    let (ok, text) = pty.cli("config", "--address 7 --sf 9 --power 10 --strict on");
    assert!(ok, "{text}");
    assert_eq!(pty.registers(0..6), [0, 7, 0xF0, 0x2D, 0, 0xC3]);
    assert_eq!(pty.registers(9..11), [0x6C, 0x60]);
    let (ok, text) = pty.cli("config", "--carrier 5000");
    assert!(ok && pty.registers(9..11) == [0x6C, 0xFF], "{text}");
    for bad in ["--sf 10", "--channel 38", "--power 14", "--adress 1", "--rssi maybe", "--sf", "--carrier 0"] {
        let (ok, text) = pty.cli("config", bad);
        assert!(!ok && !text.contains("after"), "{bad}: {text}");
    }
    assert_eq!(pty.registers(0..3), [0, 7, 0xF0]);
}

#[test]
fn cli_strict_options() {
    let pty = Pty::new(strict_fake(true));
    let all = "--destination off --size off --rx-checksum off --tx-checksum on --aux-wait 512 --low-voltage off";
    let (ok, text) = pty.cli("config", all);
    assert!(ok && text.contains("destination off, size off, rx-checksum off, tx-checksum on"), "{text}");
    assert!(text.contains("aux-wait 512 ms, low-voltage off"), "{text}");
    assert_eq!(pty.registers(9..11), [0xD1, 0x60]);
    // From there, with checksums on commands, back to the standard.
    let (ok, text) = pty.cli("config", "--standard --sf 7 --wor 500 --power 11");
    assert!(ok, "{text}");
    assert_eq!(pty.registers(0..6), [0, 3, 0xE8, 0x2E, 0, 0xC0]);
    assert_eq!(pty.registers(9..11), [0x6C, 0x60]);
    for bad in ["--strict off --size on", "--strict off --aux-wait 0", "--aux-wait 3", "--standard on"] {
        let (ok, text) = pty.cli("config", bad);
        assert!(!ok && !text.contains("after"), "{bad}: {text}");
    }
    assert_eq!(pty.registers(9..11), [0x6C, 0x60]);
    // A dongle without a time limit for the free channel isn't taken over.
    pty.fake.lock().unwrap().registers[10] = 0;
    let (ok, text) = pty.cli("config", "--sf 9");
    assert!(!ok && pty.registers(2..3) == [0xE8], "{text}");
    let (ok, text) = pty.cli("config", "--sf 9 --carrier 100");
    assert!(ok && pty.registers(10..11) == [0x60], "{text}");
}

#[test]
fn cli_key_and_tag() {
    for (fake, single_tag) in [(strict_fake(true), true), (Fake::new(true), false)] {
        let pty = Pty::new(Fake { single_tag, ..fake });
        let before = pty.registers(0..11);
        assert!(pty.cli("info", "").1.contains("tag        none"));
        let (ok, text) = pty.cli("config", "--key 12aB --tag lager-1 --dry-run");
        assert!(ok && pty.registers(0..11) == before && !text.to_lowercase().contains("12ab"), "{text}");
        let (ok, text) = pty.cli("config", "--key 12aB --tag lager-1");
        assert!(ok && text.contains("tag        lager-1") && text.contains("can't be read back"), "{text}");
        assert!(!text.to_lowercase().contains("12ab"), "{text}");
        assert_eq!(pty.registers(6..8), [0x12, 0xAB]);
        assert_eq!(pty.registers(0xE0..0xF0), b"lager-1\0\0\0\0\0\0\0\0\0");
        // Other settings leave both alone.
        assert!(pty.cli("config", "--power 5").0);
        assert_eq!((pty.registers(6..8), pty.registers(0xE0..0xE2)), (vec![0x12, 0xAB], b"la".to_vec()));
        for bad in ["--key 1", "--key 12345", "--tag 0123456789abcdefg"] {
            assert!(!pty.cli("config", bad).0, "{bad}");
        }
    }
    let pty = Pty::new(Fake { stuck: Some(0xE3), ..strict_fake(true) });
    let (ok, text) = pty.cli("config", "--tag lager-1");
    assert!(!ok && text.contains("0xe3 was not written"), "{text}");
}

#[test]
fn cli_several_ports() {
    let (a, b) = (Pty::new(strict_fake(true)), Pty::new(strict_fake(false)));
    let (ok, text) = a.cli("info", &b.path);
    assert!(!ok && text.contains("SF7 / 125") && text.contains("1 of 2 failed"), "{text}");
    let (ok, text) = a.cli("config", &format!("{} --address 5", b.path));
    assert!(!ok && a.registers(0..2) == [0, 3], "{text}");
}

#[test]
fn cli_messages_and_pings() {
    let pty = Pty::new(Fake { home: Some(1), ..strict_fake(false) });
    let (ok, text) = pty.cli("send", "--from 3 --to 1 --text hello");
    assert!(ok && text.contains("attempt 2") && text.contains("there -64 dBm"), "{text}");
    {
        let sent = &pty.fake.lock().unwrap().sent;
        assert_eq!((sent.len(), &sent[0]), (2, &sent[1]));
        assert_eq!(Text::decode(&sent[0][3..]).unwrap().text, "hello");
    }
    let (ok, text) = pty.cli("ping", "--from 3 --to 1 --count 1");
    assert!(ok && text.contains("1 of 1 answered") && text.contains("here -57 dBm"), "{text}");
    let (ok, _) = pty.cli("send", "--to 65535 --hex 00ff1b");
    assert!(ok);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(pty.fake.lock().unwrap().sent.last().unwrap(), &[0xFF, 0xFF, 0, 0, 0xFF, 0x1B]);
    let (ok, text) = pty.cli("status", "");
    assert!(ok && text.contains("noise -110 dBm"), "{text}");
}

#[test]
fn cli_repeats_when_the_channel_is_busy() {
    // A flag from an earlier overflow is set, too.
    let pty = Pty::new(Fake { busy: 1, home: Some(0), ..strict_fake(false) });
    let (ok, text) = pty.cli("send", "--to 1 --hex 0102");
    assert!(ok && text.contains("busy, attempt 1") && text.contains("sent, attempt 2"), "{text}");
    {
        let mut fake = pty.fake.lock().unwrap();
        assert_eq!((&fake.sent[..], fake.registers[0xA1]), (&[vec![0, 1, 0, 1, 2]][..], 0));
        fake.busy = 1;
    }
    let (ok, text) = pty.cli("ping", "--from 3 --to 1 --count 2");
    assert!(ok && text.contains("#1 not sent") && text.contains("1 of 2 answered"), "{text}");
    // Without Strict Mode there is no question for flags.
    let pty = Pty::new(Fake::new(false));
    let (ok, text) = pty.cli("send", "--to 1 --hex 0102 --strict off");
    assert!(ok && text.contains("ms on air"), "{text}");
}

#[test]
fn cli_listen() {
    let pty = Pty::new(strict_fake(false));
    thread::scope(|s| {
        let tool = s.spawn(|| pty.cli("listen", "--seconds 2"));
        thread::sleep(Duration::from_millis(500));
        for payload in [&Packet::ping(2, 3, 5, 0).encode()[..], b"a\x1bb"] {
            let bytes = pty.fake.lock().unwrap().radio(payload);
            (&pty.master).write_all(&bytes).unwrap();
            thread::sleep(Duration::from_millis(100));
        }
        let (ok, text) = tool.join().unwrap();
        assert!(ok && text.contains("Ping 2 -> 3 #5 -57 dBm") && text.contains("| a.b"), "{text}");
        assert!(!text.contains('\x1b'));
    });
}

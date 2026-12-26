//! `e220 home`, `listen` and `coap` with a made-up modem on a pseudo terminal
//! and other stations on 127.0.N.0. No hardware.
#![cfg(all(feature = "linux", target_os = "linux"))]

use std::fs::File;
use std::io::Write;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use e220::coap::{request, Handled, Post, Server};
use e220::linux::Pty;
use e220::protocol::{Kind, Packet, Text};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + ms(8000);
    while Instant::now() < end {
        if let Some(v) = f() {
            return v;
        }
        sleep(ms(10));
    }
    panic!("{what}");
}

/// What the modem hands over in Strict Mode.
fn frame(data: &[u8], rssi: i16) -> Vec<u8> {
    let mut b = vec![data.len() as u8 + 4, 0, 1];
    b.extend(data);
    b.push(e220::rssi_byte(rssi));
    b.push(b.iter().fold(0, |x, y| x ^ y));
    b
}

fn ping(seq: u16) -> Vec<u8> {
    Packet::ping(3, 1, seq, 0).encode().to_vec()
}

fn text(seq: u16, text: &str) -> Vec<u8> {
    Text { from: 3, to: 1, seq, text: text.into() }.encode()
}

/// A folder with a modem, and `home` with number 1 using it.
struct Home {
    dir: PathBuf,
    strict: bool,
    options: Vec<String>,
    modem: Option<Pty>,
    child: Option<Child>,
    keys: Option<ChildStdin>,
}

impl Home {
    fn new(name: &str, options: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("e220-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let options: Vec<_> = options.split_whitespace().map(String::from).collect();
        let strict = !options.contains(&"--strict".into());
        let mut home = Self { dir, strict, options, modem: None, child: None, keys: None };
        home.plug();
        home.start();
        home
    }

    fn plug(&mut self) {
        self.modem = Some(Pty::open(self.dir.join("port")).unwrap());
    }

    fn start(&mut self) {
        let before = self.count("connect");
        let out = File::options().create(true).append(true).open(self.dir.join("out.txt")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_e220"))
            .arg("home")
            .arg(self.dir.join("port"))
            .args(["--address", "1", "--logs"])
            .arg(self.dir.join("logs"))
            .args(&self.options)
            .stdin(Stdio::piped())
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        self.keys = child.stdin.take();
        self.child = Some(child);
        wait_for("no connection", || (!self.port_exists() || self.count("connect") > before).then_some(()));
        sleep(ms(50));
    }

    fn port_exists(&self) -> bool {
        self.modem.is_some()
    }

    fn stop(&mut self, signal: i32) {
        let mut child = self.child.take().unwrap();
        // SAFETY: our own child, not waited for yet.
        unsafe { libc::kill(child.id() as i32, signal) };
        assert!(child.wait().unwrap().success(), "{}", self.output());
    }

    fn type_line(&mut self, line: &str) {
        writeln!(self.keys.as_mut().unwrap(), "{line}").unwrap();
    }

    fn write(&mut self, bytes: &[u8]) {
        self.modem.as_mut().unwrap().write(bytes);
    }

    /// Something from the radio, with -90 dBm.
    fn give(&mut self, data: &[u8]) {
        let bytes = if self.strict { frame(data, -90) } else { [data, &[0xA6]].concat() };
        self.write(&bytes);
    }

    /// All that is written to the modem within some time.
    fn collect(&mut self, time: u64) -> Vec<Vec<u8>> {
        let (end, mut all, mut buf) = (Instant::now() + ms(time), vec![], [0; 512]);
        while Instant::now() < end {
            match self.modem.as_mut().unwrap().read(&mut buf).unwrap() {
                Some(n) => all.push(buf[..n].to_vec()),
                None => sleep(ms(5)),
            }
        }
        all
    }

    /// The next thing written to the modem.
    fn next(&mut self) -> Vec<u8> {
        let mut buf = [0; 512];
        let modem = self.modem.as_mut().unwrap();
        let n = wait_for("nothing was sent", || modem.read(&mut buf).unwrap());
        buf[..n].to_vec()
    }

    /// The next packet for number 3.
    fn answer(&mut self) -> Packet {
        let b = self.next();
        assert_eq!((b.len(), &b[..3]), (19, &[0, 3, 0][..]));
        Packet::decode(&b[3..]).unwrap()
    }

    fn output(&self) -> String {
        std::fs::read_to_string(self.dir.join("out.txt")).unwrap_or_default()
    }

    /// All lines of the files of one kind, in fields.
    fn rows(&self, kind: &str, separator: char) -> Vec<Vec<String>> {
        let files = std::fs::read_dir(self.dir.join("logs")).into_iter().flatten().flatten();
        let mut files: Vec<_> = files.map(|f| f.path()).collect();
        files.retain(|f| f.file_name().unwrap().to_str().unwrap().starts_with(kind));
        files.sort();
        let text: String = files.iter().map(|f| std::fs::read_to_string(f).unwrap()).collect();
        text.lines().map(|l| l.split(separator).map(String::from).collect()).collect()
    }

    /// Fields 2 to 5 (from, seq, rssi, count) of one kind of event.
    fn events(&self, name: &str) -> Vec<String> {
        self.rows("home-", ',').iter().filter(|r| r[1] == name).map(|r| r[2..].join(",")).collect()
    }

    fn count(&self, name: &str) -> usize {
        self.events(name).len()
    }

    /// Direction, whom, RSSI and text of the messages.
    fn messages(&self) -> Vec<String> {
        self.rows("messages-", '\t').iter().map(|r| r[1..].join(" ")).collect()
    }

    fn outbox(&self) -> String {
        std::fs::read_to_string(self.dir.join("logs/outbox.tsv")).unwrap_or_default()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[test]
fn pings_and_messages_without_strict_mode() {
    let mut h = Home::new("compat", "--strict off");
    h.give(&ping(258));
    let p = h.answer();
    assert_eq!((p.kind, p.from, p.seq, p.home_rssi, p.home_count), (Kind::Pong, 1, 258, Some(-90), 1));
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert!((p.unix as u64).abs_diff(unix) <= 2);

    // After noise and a damaged packet, too; not to those for someone else.
    sleep(ms(700));
    let mut broken = ping(259);
    broken[6] = 99;
    let other = Packet::ping(3, 2, 260, 0).encode().to_vec();
    h.write(&[b"noise\xC0", &broken[..], b"\xA6", &other, b"\xA6", &ping(261), b"\xA6"].concat());
    let p = h.answer();
    assert_eq!((p.seq, p.home_count), (261, 2));
    assert!(h.collect(1300).is_empty()); // no question either

    // Unplugged and plugged in again.
    h.modem = None;
    wait_for("not noticed", || (h.count("disconnect") == 1).then_some(()));
    h.plug();
    wait_for("not connected", || (h.count("connect") == 2).then_some(()));
    h.give(&ping(262));
    assert_eq!(h.answer().home_count, 3);

    // A repeat is acknowledged again, but shown once.
    for _ in 0..2 {
        sleep(ms(700));
        h.give(&text(7, "公園\x1b[2J"));
        let p = h.answer();
        assert_eq!((p.kind, p.from, p.to, p.seq, p.home_rssi), (Kind::Ack, 1, 3, 7, Some(-90)));
    }
    wait_for("no repeat", || (h.count("text_again") == 1).then_some(()));
    assert_eq!((h.count("text"), h.output().matches("公園 [2J").count()), (1, 1));

    // What is typed goes to who was heard last. The end of the input is no end.
    h.type_line("おかえり");
    h.keys = None;
    let t = Text::decode(&h.next()[3..]).unwrap();
    assert_eq!((t.from, t.to, &t.text[..]), (1, 3, "おかえり"));
    sleep(ms(200));
    h.give(&Packet { kind: Kind::Ack, ..Packet::ping(3, 1, t.seq, 0) }.encode());
    wait_for("not delivered", || (h.count("text_ok") == 1).then_some(()));
    assert!(h.collect(300).is_empty());

    h.stop(libc::SIGINT);
    assert_eq!(h.events("ping"), ["3,258,-90,1", "3,261,-90,2", "3,262,-90,3"]);
    assert_eq!(h.events("pong"), h.events("ping"));
    assert_eq!((h.events("other"), h.events("stop")), (vec!["3,260,-90,1".to_string()], vec![",,,".to_string()]));
    assert_eq!(h.rows("home-", ',')[0].join(","), "unix_ms,event,from,seq,rssi_home_dbm,home_count");
    assert_eq!(h.rows("home-", ',').iter().filter(|r| r[0] == "unix_ms").count(), 1);
    assert_eq!(h.messages(), ["in 3 -90 公園 [2J", "out 3 -90 おかえり"]);
}

#[test]
fn asks_whether_the_channel_was_busy_but_not_while_a_message_is_out() {
    let mut h = Home::new("strict", "");
    h.give(&ping(5));
    let sent = Instant::now();
    assert_eq!(h.answer().seq, 5);
    assert_eq!(h.next(), [0xFF, 0xFF, 0xC1, 0xA0, 5]);
    assert!(sent.elapsed() > ms(900));
    let framed = |body: &[u8]| {
        let mut b = [&[body.len() as u8 + 1], body].concat();
        b.push(b.iter().fold(0, |x, y| x ^ y));
        b
    };
    h.write(&framed(&[0xFF, 0xFF, 0xC1, 0xA0, 5, 0, 4, 1, 0x92, 0xC7]));
    assert_eq!(h.next(), [0xFF, 0xFF, 0xF0, 0xA1]);
    h.write(&framed(&[0xFF, 0xFF, 0xF0, 0xA1, 0]));
    wait_for("not logged", || (h.count("busy") == 1).then_some(()));

    h.type_line("a");
    h.give(&ping(6));
    let sent = h.collect(3500);
    let from = sent.iter().position(|b| Text::decode(&b[3..]).is_some()).expect("no message");
    assert!(sent[from..].iter().all(|b| !b.starts_with(&[0xFF, 0xFF])), "{sent:x?}");
}

fn throughput_test(name: &str, options: &str) {
    let mut h = Home::new(name, options);
    h.give(&ping(1));
    assert_eq!(h.answer().kind, Kind::Pong);
    sleep(ms(600));
    h.type_line("a"); // has to wait for the end
    for i in 0..2 {
        let mut data = vec![b'x'; 197];
        data[..7].copy_from_slice(&[b'L', b'B', b'E', i, 3, 0, 7]);
        h.give(&data);
        // Nor any question to the modem.
        assert_eq!(h.collect(1700), [[&[0, 3, 0], &data[..]].concat()]);
    }
    assert_eq!((h.count("bench"), h.count("data")), (0, 0));
    h.give(&ping(2));
    let sent = h.collect(2000);
    assert_eq!(Packet::decode(&sent[0][3..]).unwrap().seq, 2);
    assert!(sent.iter().any(|b| Text::decode(&b[3..]).is_some()), "{sent:x?}");
    assert_eq!(h.events("bench"), ["3,2,-90,1"]);

    let last = Instant::now();
    h.give(b"LBS\x03\x10\x03");
    let mut at = vec![];
    for i in 0..3 {
        let b = h.next();
        assert_eq!((b.len(), &b[..7]), (19, &[0, 3, 0, b'L', b'B', b'D', i][..]));
        at.push(last.elapsed().as_millis());
    }
    // 316 ms each on the air.
    assert!(at.windows(2).all(|w| (400..600).contains(&(w[1] - w[0]))), "{at:?}");
}

#[test]
fn throughput_test_strict() {
    throughput_test("bench", "");
}

#[test]
fn throughput_test_without_strict_mode() {
    throughput_test("bench-compat", "--strict off");
}

#[test]
fn messages_over_coap() {
    let mut h = Home::new("coap", "--net 127.0.21");
    let tab5 = UdpSocket::bind("127.0.21.3:5683").unwrap();
    tab5.set_read_timeout(Some(ms(8000))).unwrap();
    let mut buf = [0; 1500];
    let hour_ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32 - 3600;
    // The same message twice, as after a lost answer and a restart.
    for mid in [5, 6] {
        let post = Post { id: Some(0x1234ABCD), written: hour_ago, text: "公園".into() };
        tab5.send_to(&post.request(mid), "127.0.21.1:5683").unwrap();
        let n = tab5.recv(&mut buf).unwrap();
        assert_eq!(buf[..n], [0x60, 0x44, 0, mid as u8]);
    }
    // And once more as a TEXT packet.
    h.give(&text(0xABCD, "公園"));
    assert_eq!(h.answer().kind, Kind::Ack);
    wait_for("no repeats", || (h.count("text_again") == 2).then_some(()));
    let messages = h.messages();
    assert!(messages.len() == 1 && messages[0].starts_with("in 3  ("), "{messages:?}");
    assert!(messages[0].ends_with("に書いた) 公園"), "{messages:?}");

    // Kept until someone is heard, also over a restart.
    h.type_line("いち");
    h.type_line("に");
    wait_for("not kept", || (h.outbox().lines().count() == 2).then_some(()));
    h.stop(libc::SIGTERM);
    h.start();
    assert!(h.output().contains("預かっているメッセージ: 2通"));
    tab5.set_read_timeout(Some(ms(1500))).unwrap();
    assert!(tab5.recv(&mut buf).is_err());
    tab5.set_read_timeout(Some(ms(8000))).unwrap();
    h.give(&ping(1));
    let mut got = vec![];
    for now in 0..2 {
        let (n, from) = tab5.recv_from(&mut buf).unwrap();
        assert_eq!(from.to_string(), "127.0.21.1:5683");
        let mut server = Server::default();
        let Handled::Request { reply, post } = server.receive(now, ([127, 0, 21, 1], 5683), &buf[..n], "") else {
            panic!("no request")
        };
        got.push(post.unwrap().text);
        tab5.send_to(&reply.unwrap(), from).unwrap();
    }
    assert_eq!(got, ["いち", "に"]);
    wait_for("still kept", || h.outbox().is_empty().then_some(()));
    assert_eq!(h.messages()[1..], ["out 3  いち", "out 3  に"]);
    // With CoAP, the modem is never asked.
    assert!(h.collect(1500).iter().all(|b| !b.starts_with(&[0xFF, 0xFF])));

    // Typed without a dongle, just before the end.
    h.modem = None;
    wait_for("not noticed", || (h.count("disconnect") == 1).then_some(()));
    h.type_line("さん");
    sleep(ms(200));
    h.stop(libc::SIGINT);
    assert!(h.outbox().ends_with("\tさん\n"), "{}", h.outbox());
}

fn e220(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_e220")).args(args).output().unwrap();
    (out.status.success(), String::from_utf8([out.stdout, out.stderr].concat()).unwrap())
}

#[test]
fn single_coap_requests() {
    let mut h = Home::new("get", "--net 127.0.0");
    h.give(&ping(1));
    wait_for("no ping", || (h.count("ping") == 1).then_some(()));
    let (ok, text) = e220(&["coap", "get", "127.0.0.1/status"]);
    assert!(ok && text.starts_with("2.05 rssi=-90 waiting=0 uptime="), "{text}");
    let (ok, text) = e220(&["coap", "post", "coap://127.0.0.1/msg", "こんにちは"]);
    assert!(ok && text.starts_with("2.04 ") && text.contains("1回目"), "{text}");
    let (ok, text) = e220(&["coap", "get", "127.0.0.2/status"]);
    assert!(!ok && text.contains("動いていません"), "{text}");
    // Only stations on lora0 are answered.
    let me = UdpSocket::bind("127.0.23.9:0").unwrap();
    me.send_to(&request("status", None, 1), "127.0.0.1:5683").unwrap();
    me.set_read_timeout(Some(ms(500))).unwrap();
    assert!(me.recv(&mut [0; 100]).is_err());
    let me = UdpSocket::bind("127.0.0.9:0").unwrap();
    me.send_to(&request("cfg", None, 1), "127.0.0.1:5683").unwrap();
    me.set_read_timeout(Some(ms(3000))).unwrap();
    let mut buf = [0; 100];
    let n = me.recv(&mut buf).unwrap();
    assert_eq!(buf[..n], [0x60, 0x84, 0, 1]);
    for bad in [&["get"][..], &["get", "host"], &["post", "127.0.0.1/msg", ""], &["put", "a/b", "c"]] {
        assert!(!e220(&[&["coap"], bad].concat()).0, "{bad:?}");
    }
}

/// Keeps `lora0-raw` usable after a program on it was killed.
#[test]
fn a_killed_program_does_not_lock_a_pseudo_terminal() {
    let mut h = Home::new("kill", "");
    let port = h.dir.join("port");
    let (ok, text) = e220(&["status", port.to_str().unwrap()]);
    assert!(!ok && text.contains("busy"), "{text}");
    let mut child = h.child.take().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    h.start();
    h.give(&ping(1));
    assert_eq!(h.answer().seq, 1);
}

#[test]
fn needs_a_folder_for_the_logs() {
    let (ok, text) = e220(&["home", "/nowhere", "--address", "1"]);
    assert!(!ok && text.contains("--logs"), "{text}");
}

#[test]
fn listen_logs_several_ports() {
    let dir = std::env::temp_dir().join(format!("e220-listen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let paths = ["a", "b"].map(|n| dir.join(n).to_str().unwrap().to_string());
    let mut a = Pty::open(&paths[0]).unwrap();
    let logs = dir.join("logs");
    std::thread::scope(|s| {
        let args = ["listen", &paths[0], &paths[1], "--logs", logs.to_str().unwrap(), "--seconds", "4"];
        let tool = s.spawn(move || e220(&args));
        sleep(ms(600));
        // This one is plugged in later.
        let mut b = Pty::open(&paths[1]).unwrap();
        a.write(&frame(&ping(7), -57));
        a.write(&frame(&text(8, "公園"), -58));
        a.write(&frame(b"data", -58));
        sleep(ms(2200));
        b.write(&frame(&ping(9), -59));
        let (ok, text) = tool.join().unwrap();
        assert!(ok && text.contains("a Ping 3 -> 1 #7 -57 dBm") && text.contains("b Ping"), "{text}");
        let mut buf = [0; 10];
        assert!(a.read(&mut buf).unwrap().is_none() && b.read(&mut buf).unwrap().is_none());
    });
    let file = std::fs::read_dir(&logs).unwrap().next().unwrap().unwrap().path();
    assert!(file.file_name().unwrap().to_str().unwrap().starts_with("listen-2"));
    let log = std::fs::read_to_string(file).unwrap();
    let rows: Vec<_> = log.lines().map(|l| l.split_once(',').unwrap().1.to_string()).collect();
    let [a, b] = paths;
    let want = ["port,kind,from,to,seq,rssi_dbm".into(), format!("{a},ping,3,1,7,-57"), format!("{a},text,3,1,8,-58"), format!("{b},ping,3,1,9,-59")];
    assert_eq!(rows, want);
    std::fs::remove_dir_all(dir).unwrap();
}

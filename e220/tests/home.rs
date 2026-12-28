//! `e220 home` and `coap` with a made-up `net` and other stations on
//! 127.0.N.0, and `listen` with a made-up modem. No hardware.
#![cfg(all(feature = "linux", target_os = "linux"))]

use std::fs::File;
use std::io::{Read, Write};
use std::net::UdpSocket;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use e220::coap::{request, Handled, Post, Server};
use e220::linux::Pty;
use e220::protocol::{Packet, Text};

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

/// A folder with a made-up `net`, and `home` with number 1 on top of it.
struct Home {
    dir: PathBuf,
    options: Vec<String>,
    net: Option<(UnixListener, UnixStream)>,
    child: Option<Child>,
    keys: Option<ChildStdin>,
}

impl Home {
    fn new(name: &str, options: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("e220-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let options = options.split_whitespace().map(String::from).collect();
        let mut home = Self { dir, options, net: None, child: None, keys: None };
        home.start();
        home.up();
        home
    }

    /// lora0 comes up, and `home` asks to be told.
    fn up(&mut self) {
        let path = self.dir.join("l2");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let (mut stream, _) = wait_for("no connection", || listener.accept().ok());
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(ms(3000))).unwrap();
        let mut request = [0; 6];
        stream.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"watch\n");
        self.net = Some((listener, stream));
    }

    fn start(&mut self) {
        let out = File::options().create(true).append(true).open(self.dir.join("out.txt")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_e220"));
        // Tests in the background have Ctrl-C ignored, and `e220` keeps to that.
        // SAFETY: only a call that is allowed after fork.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                Ok(())
            })
        };
        let mut child = command
            .args(["home", "--address", "1", "--l2"])
            .arg(self.dir.join("l2"))
            .arg("--logs")
            .arg(self.dir.join("logs"))
            .args(&self.options)
            .stdin(Stdio::piped())
            .stdout(out.try_clone().unwrap())
            .stderr(out)
            .spawn()
            .unwrap();
        self.keys = child.stdin.take();
        self.child = Some(child);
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

    /// Something that `net` tells.
    fn tell(&mut self, line: &str) {
        writeln!(self.net.as_mut().unwrap().1, "{line}").unwrap();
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
fn logs_what_net_tells() {
    let mut h = Home::new("told", "--net 127.0.22");
    h.tell("ping 3 258 -90 1");
    h.tell("text 3 7 -91 e585ace59c921b5b324a"); // with an escape sequence
    h.tell("text 3 7 -91 e585ace59c921b5b324a");
    h.tell("bench 3 6 5 -92");
    h.tell("something new");
    wait_for("no bench", || (h.count("bench") == 1).then_some(()));
    // lora0 goes down, and comes back.
    h.net = None;
    wait_for("not noticed", || (h.count("disconnect") == 1).then_some(()));
    h.up();
    h.tell("ping 3 259 0 1");
    wait_for("no ping", || (h.count("ping") == 2).then_some(()));
    h.stop(libc::SIGINT);
    assert_eq!(h.events("ping"), ["3,258,-90,1", "3,259,,1"]);
    assert_eq!((h.events("text"), h.count("text_again")), (vec!["3,7,-91,1".to_string()], 1));
    assert_eq!((h.events("bench"), h.count("connect")), (vec!["3,6,-92,1".to_string()], 2));
    assert_eq!(h.messages(), ["in 3 -91 公園 [2J"]);
    assert_eq!(h.rows("home-", ',')[0].join(","), "unix_ms,event,from,seq,rssi_home_dbm,home_count");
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
    h.tell(&format!("text 3 {} -90 e585ace59c92", 0xABCD));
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
    h.up();
    assert!(h.output().contains("預かっているメッセージ: 2通"));
    tab5.set_read_timeout(Some(ms(1500))).unwrap();
    assert!(tab5.recv(&mut buf).is_err());
    tab5.set_read_timeout(Some(ms(8000))).unwrap();
    h.tell("ping 3 1 -90 1");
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

    // Typed without lora0, just before the end.
    h.net = None;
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
    h.tell("ping 3 1 -90 1");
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

#[test]
fn needs_a_folder_for_the_logs() {
    let (ok, text) = e220(&["home", "--l2", "/nowhere", "--address", "1"]);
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

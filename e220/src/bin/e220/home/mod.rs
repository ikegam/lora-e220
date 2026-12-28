//! `home`: keeps text messages for others, sends and takes them over CoAP on
//! lora0, and logs them and the pings that `net` tells of (spec/log-format.md).

mod mailbox;

use std::io::{self, BufRead, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};

use e220::coap::{self, Answer, Handled, Server};
use e220::sixlowpan;
use e220::linux::wait_any;

use crate::logs::{field, unix_ms, Local, Logs};
use crate::{catch_stop, clock, loraping, random, stopped, unhex, unix, Args, Result};
use mailbox::{clean, dated, Mailbox};

const HEADER: &str = "unix_ms,event,from,seq,rssi_home_dbm,home_count\n";
/// Longest wait. What was typed is looked for this often.
const WAIT_MS: u32 = 200;
/// Between attempts to reach `net`, and to get the address for CoAP.
const RETRY_MS: u64 = 2000;

/// What a line in the log is about.
#[derive(Default, Clone, Copy)]
struct About {
    from: Option<u8>,
    seq: Option<u16>,
    rssi: Option<i16>,
}

fn about(from: u8, seq: u16, rssi: Option<i16>) -> About {
    About { from: Some(from), seq: Some(seq), rssi }
}

/// What `net` tells, line by line.
struct Watch {
    stream: UnixStream,
    buf: Vec<u8>,
}

impl Watch {
    fn open(path: &str) -> io::Result<Self> {
        let mut stream = UnixStream::connect(path)?;
        stream.write_all(b"watch\n")?;
        stream.set_nonblocking(true)?;
        Ok(Self { stream, buf: vec![] })
    }

    /// The next line, if it is there. An error when `net` is gone.
    fn line(&mut self) -> io::Result<Option<String>> {
        loop {
            if let Some(end) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                return Ok(Some(String::from_utf8_lossy(&line[..end]).into_owned()));
            }
            let mut buf = [0; 1024];
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.buf.extend(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

struct Home {
    me: u8,
    logs: Logs,
    /// First three bytes of the addresses on lora0.
    net: [u8; 3],
    /// Pings that `net` received.
    count: u16,
    last_rssi: Option<i16>,
    server: Server,
    mail: Mailbox,
    typed: Receiver<String>,
    socket: Option<UdpSocket>,
    /// Only if lora0 has the IPv6 address.
    socket6: Option<UdpSocket>,
}

pub fn run(args: &mut Args) -> Result<()> {
    if !args.ports.is_empty() {
        return Err("home works on top of lora0, without PORT".into());
    }
    let me = args.needed("address")?;
    let net = args.network()?.unwrap_or([10, 220, 0]);
    let path = loraping::socket(args)?;
    let logs = Logs::from_args(args)?.ok_or("--logs DIR is missing, and there is no folder ./logs")?;
    args.finish()?;

    catch_stop();
    let mail = Mailbox::open(&logs.0, random)?;
    let (server, typed) = (Server::default(), read_lines());
    let mut home = Home { me, net, count: 0, last_rssi: None, server, mail, typed, socket: None, socket6: None, logs };
    home.event("start", &format!("開始: アドレス{me}、記録は {}", home.logs.0.display()), None);
    if home.mail.len() > 0 {
        println!("預かっているメッセージ: {}通", home.mail.len());
    }
    let now = clock();
    let (mut watch, mut retry_at, mut told) = (None::<Watch>, 0, false);
    while !stopped() {
        let t = now();
        if t >= retry_at && (watch.is_none() || home.socket.is_none()) {
            retry_at = t + RETRY_MS;
            if watch.is_none() {
                match Watch::open(&path) {
                    Ok(w) => {
                        home.event("connect", "lora0につながりました", None);
                        watch = Some(w);
                    }
                    Err(e) if !told => home.event("disconnect", &format!("{path}: {e}。lora0を待っています"), None),
                    Err(_) => {}
                }
            }
            if home.socket.is_none() {
                home.open_coap(!told);
            }
            told = true;
        }
        while let Some(w) = &mut watch {
            match w.line() {
                Ok(Some(line)) => home.told(&line, t),
                Ok(None) => break,
                Err(_) => {
                    home.event("disconnect", "lora0が止まりました。戻るのを待っています", None);
                    watch = None;
                    // Its address may be gone, too.
                    home.socket = None;
                }
            }
        }
        home.keep_typed();
        home.receive_coap(t);
        if home.socket.is_some() {
            home.send_mail(t);
        }
        let watched = watch.iter().map(|w| w.stream.as_raw_fd());
        let fds: Vec<_> = watched.chain(home.socket.iter().chain(&home.socket6).map(|s| s.as_raw_fd())).collect();
        wait_any(&fds, WAIT_MS);
    }
    home.keep_typed();
    home.event("stop", &format!("終了: 受けたping {}個", home.count), None);
    Ok(())
}

/// Lines from standard input. When there is none, or it can't be read, as in
/// the background of a terminal, there just are no lines.
fn read_lines() -> Receiver<String> {
    // SAFETY: plain call. Otherwise, reading in the background stops us.
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if send.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
            line.clear();
        }
    });
    receive
}

impl Home {
    /// A line from `net`.
    fn told(&mut self, line: &str, now: u64) {
        let words: Vec<_> = line.split(' ').collect();
        let (Some(from), Some(seq)) = (words.get(1).and_then(|w| w.parse().ok()), words.get(2).and_then(|w| w.parse().ok()))
        else {
            return println!("lora0: {line}");
        };
        let rssi = |w: &str| w.parse().ok().filter(|&r| r != 0);
        match words[..] {
            ["ping", _, _, level, count] => {
                self.count = count.parse().unwrap_or(self.count);
                self.last_rssi = rssi(level);
                self.mail.heard(from, now, true);
                let text = format!("ping #{seq} {from}から {} 累計{}", dbm(self.last_rssi), self.count);
                self.event("ping", &text, Some(about(from, seq, self.last_rssi)));
            }
            ["text", _, _, level, text] => {
                self.mail.heard(from, now, false);
                let text = clean(&String::from_utf8_lossy(&unhex(text).unwrap_or_default()));
                let row = about(from, seq, rssi(level));
                if saved(self.mail.is_new(from, &text, None, seq), true) {
                    self.event("text", &format!("★ {from}から {}: {text}", dbm(row.rssi)), Some(row));
                    self.keep("in", from, row.rssi, &text);
                } else {
                    self.event("text_again", &format!("再送を受信 #{seq}"), Some(row));
                }
            }
            ["bench", _, _, sent, level] => {
                let row = about(from, seq, rssi(level));
                let text = format!("速度測定に答えました: {from}から{seq}個、{sent}個を返送 {}", dbm(row.rssi));
                self.event("bench", &text, Some(row));
            }
            _ => println!("lora0: {line}"),
        }
    }

    /// What was typed, for as long as there is room.
    fn keep_typed(&mut self) {
        for line in self.typed.try_iter() {
            if !saved(self.mail.say(&line, unix()), true) {
                println!("いっぱいなので預かれません");
            }
        }
    }

    fn open_coap(&mut self, tell: bool) {
        let [a, b, c] = self.net;
        let bind = UdpSocket::bind((Ipv4Addr::new(a, b, c, self.me), coap::PORT));
        let ready = |s: UdpSocket| s.set_nonblocking(true).map(|_| s);
        match bind.and_then(ready) {
            Ok(socket) => {
                let six = Ipv6Addr::from(sixlowpan::address(self.me));
                self.socket6 = UdpSocket::bind((six, coap::PORT)).and_then(ready).ok();
                if self.socket6.is_some() {
                    println!("CoAPを待っています: coap://[{six}]/msg");
                }
                println!("CoAPを待っています: coap://{a}.{b}.{c}.{}/msg", self.me);
                self.socket = Some(socket);
            }
            Err(e) if tell => println!("CoAPはまだ使えません ({e})"),
            Err(_) => {}
        }
    }

    fn send_coap(&self, data: &[u8], station: u8, port: u16) {
        let ([a, b, c], Some(socket)) = (self.net, &self.socket) else { return };
        if let Err(e) = socket.send_to(data, (Ipv4Addr::new(a, b, c, station), port)) {
            println!("CoAPを送れません ({e})");
        }
    }

    fn receive_coap(&mut self, now: u64) {
        let mut buf = [0; 1500];
        while let Some(Ok((n, from))) = self.socket.as_ref().map(|s| s.recv_from(&mut buf)) {
            let IpAddr::V4(ip) = from.ip() else { continue };
            if ip.octets().starts_with(&self.net) {
                self.coap(&buf[..n], ip.octets()[3], from, now);
            }
        }
        while let Some(Ok((n, from))) = self.socket6.as_ref().map(|s| s.recv_from(&mut buf)) {
            let IpAddr::V6(ip) = from.ip() else { continue };
            if let Some(station) = sixlowpan::station(&ip.octets()) {
                self.coap(&buf[..n], station, from, now);
            }
        }
    }

    fn coap(&mut self, data: &[u8], station: u8, from: SocketAddr, now: u64) {
        // One name for each sender; the first byte tells the two kinds apart.
        let address = [from.is_ipv6() as u8, 0, 0, station];
        let status = format!("rssi={} waiting={} uptime={}", self.last_rssi.map_or("none".into(), |r| r.to_string()), self.mail.len(), now / 1000);
        let (reply, post) = match self.server.receive(now, (address, from.port()), data, &status) {
            Handled::Other => return self.answered(station, data, now),
            Handled::Request { reply, post } => (reply, post),
        };
        if let Some(reply) = reply {
            let socket = if from.is_ipv6() { &self.socket6 } else { &self.socket };
            if let Some(Err(e)) = socket.as_ref().map(|s| s.send_to(&reply, from)) {
                println!("CoAPを送れません ({e})");
            }
            self.mail.heard(station, now, false);
        }
        let Some(post) = post else { return };
        let text = clean(&post.text);
        let row = About { from: Some(station), seq: post.id.map(|id| id as u16), rssi: None };
        // Without an id, there is no telling.
        let new = match post.id {
            Some(id) => saved(self.mail.is_new(station, &text, Some(id), id as u16), true),
            None => true,
        };
        if !new {
            return self.event("text_again", &format!("再送を受信 (CoAP) #{}", field(row.seq)), Some(row));
        }
        let shown = dated(&text, post.written, unix());
        self.event("text", &format!("★ {station}から (CoAP): {shown}"), Some(row));
        self.keep("in", station, None, &shown);
    }

    /// Something that is no request: the answer to a message of ours?
    fn answered(&mut self, station: u8, data: &[u8], now: u64) {
        let Some((answer, letter)) = saved(self.mail.answer(station, data, now), None) else { return };
        self.mail.heard(station, now, false);
        let (seq, text) = (letter.seq(), &letter.text);
        let row = Some(about(station, seq, None));
        match answer {
            Answer::Taken => {
                self.event("text_ok", &format!("届きました #{seq}: {text}"), row);
                self.keep("out", station, None, text);
            }
            Answer::Refused => {
                self.event("text_lost", &format!("断られました #{seq}: {text}"), row);
                self.keep("lost", station, None, text);
            }
            Answer::NotNow => {
                self.event("text_wait", &format!("相手が受け付けないので預かります #{seq}: {text}"), row);
            }
        }
    }

    /// Messages that wait, over CoAP.
    fn send_mail(&mut self, now: u64) {
        if let Some(late) = self.mail.timeout(now).cloned() {
            let text = format!("返事がないので預かります #{}: {}", late.seq(), late.text);
            return self.event("text_wait", &text, None);
        }
        let Some((letter, data)) = self.mail.next(now) else { return };
        let (letter, data) = (letter.clone(), data.to_vec());
        self.send_coap(&data, letter.to, coap::PORT);
        let text = format!("{}へ送信 (CoAP) #{}: {}", letter.to, letter.seq(), letter.text);
        self.event("text_sent", &text, Some(about(letter.to, letter.seq(), None)));
    }

    /// The text of a message, for `watch`. One line: time, direction, whom,
    /// RSSI, text.
    fn keep(&self, direction: &str, peer: u8, rssi: Option<i16>, text: &str) {
        let ms = unix_ms();
        let line = format!("{ms}\t{direction}\t{peer}\t{}\t{}", field(rssi), text.replace(char::is_control, "."));
        saved(self.logs.add("messages", "tsv", "", ms, &line), ());
    }

    /// Shows and logs something.
    fn event(&self, name: &str, text: &str, about: Option<About>) {
        let ms = unix_ms();
        let row = about.unwrap_or_default();
        let count = about.map(|_| self.count);
        let line = format!("{ms},{name},{},{},{},{}", field(row.from), field(row.seq), field(row.rssi), field(count));
        saved(self.logs.add("home", "csv", HEADER, ms, &line), ());
        println!("{} {text}", Local::at((ms / 1000) as u32).time());
    }
}

/// With a full disk, going on is better than no answers at all.
fn saved<T>(result: io::Result<T>, otherwise: T) -> T {
    result.unwrap_or_else(|e| {
        println!("保存できません: {e}");
        otherwise
    })
}

fn dbm(rssi: Option<i16>) -> String {
    format!("{}dBm", rssi.map_or("?".into(), |r| r.to_string()))
}

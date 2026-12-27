//! `home`: the side of the range test that stays in place. Answers pings, takes
//! and sends text messages, over CoAP where there is lora0, answers the
//! throughput test, and logs it all (docs/log-format.md).

mod bench;
mod chat;
mod mailbox;

use std::collections::VecDeque;
use std::io::{self, BufRead};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use e220::coap::{self, Answer, Handled, Server};
use e220::linux::{wait_any, SerialPort};
use e220::protocol::{split_rssi, Decoder, Kind, Packet, Rx, Text};
use e220::{Config, Error, Event, MayLosePacket, Modem, Target};

use crate::logs::{field, unix_ms, Local, Logs};
use crate::{catch_stop, clock, hex, random, stopped, unix, Args, Result};
use bench::{Bench, Run};
use chat::{clean, Chat};
use mailbox::{dated, Mailbox};

const HEADER: &str = "unix_ms,event,from,seq,rssi_home_dbm,home_count\n";
/// Longest wait. What was typed is looked for this often.
const WAIT: u64 = 200;
/// After an answer, until the question whether the channel was too busy for
/// it: it is out by then, and the next ping isn't here yet.
const CHECK: u64 = 1000;
/// An answer that couldn't go out by then would come too late.
const ANSWER_AGE: u64 = 1500;
/// Between attempts to open the port, and to get the address for CoAP.
const RETRY: Duration = Duration::from_secs(2);
const RETRY_COAP: u64 = 10_000;
/// Pause after a packet of the throughput test.
const BENCH_MARGIN: u64 = 150;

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

/// The modem while it is connected.
struct Link {
    modem: Modem<SerialPort, Decoder>,
    /// Answers for which the modem wasn't free, and since when.
    answers: VecDeque<(u64, Packet)>,
    /// When it is free, as far as known.
    free_at: u64,
    /// When to ask whether the channel was too busy.
    check: Option<u64>,
}

impl Link {
    fn new(port: &str, config: Config) -> Result<Self> {
        let modem = Modem::with_framer(SerialPort::open(port, config.baud)?, config, Decoder::new(&config))?;
        Ok(Self { modem, answers: VecDeque::new(), free_at: 0, check: None })
    }

    /// Returns when the packet will be out, or None if the modem isn't free.
    fn send(&mut self, now: u64, to: u8, data: &[u8]) -> Result<Option<u64>> {
        let channel = self.modem.config().channel;
        match self.modem.send(now, Target::Address { address: to as u16, channel }, data) {
            Ok(us) => Ok(Some(now + us as u64 / 1000)),
            Err(Error::Busy { until_ms }) => {
                self.free_at = until_ms;
                Ok(None)
            }
            Err(Error::Transport(e)) => Err(e.into()),
            // Trying again wouldn't help.
            Err(e) => {
                println!("送れません: {e}");
                Ok(Some(now))
            }
        }
    }
}

struct Home {
    me: u8,
    /// Whether to answer pings.
    pong: bool,
    logs: Logs,
    /// First three bytes of the addresses on lora0. None: messages go out as
    /// TEXT packets, not over CoAP.
    net: Option<[u8; 3]>,
    /// Pings received.
    count: u16,
    last_rssi: Option<i16>,
    chat: Chat,
    bench: Bench,
    server: Server,
    mail: Option<Mailbox>,
    typed: Receiver<String>,
    socket: Option<UdpSocket>,
}

pub fn run(args: &mut Args) -> Result<()> {
    let port = args.port()?;
    let me = args.needed("address")?;
    let on_lora0 = port.rsplit('/').next() == Some("lora0-raw");
    let net = args.network()?.or(on_lora0.then_some([10, 220, 0]));
    let pong = args.switch("pong")?.unwrap_or(true);
    let logs = Logs::from_args(args)?.ok_or("--logs DIR is missing, and there is no folder ./logs")?;
    let mut config = Config::range_test(me as u16);
    args.radio(&mut config)?;
    args.finish()?;
    config.check()?;

    catch_stop();
    let mail = net.map(|_| Mailbox::open(&logs.0, random)).transpose()?;
    let mut home = Home {
        me,
        pong,
        net,
        count: 0,
        last_rssi: None,
        chat: Chat::new(me, random() as u16, random),
        bench: Bench::new(me),
        server: Server::default(),
        mail,
        typed: read_lines(),
        socket: None,
        logs,
    };
    home.event("start", &format!("開始: {port} アドレス{me}、記録は {}", home.logs.0.display()), None);
    if let Some(n) = home.mail.as_ref().map(Mailbox::len).filter(|&n| n > 0) {
        println!("預かっているメッセージ: {n}通");
    }
    let now = clock();
    let mut waiting = false;
    while !stopped() {
        let result = Link::new(&port, config).and_then(|link| {
            waiting = false;
            home.serve(link, now)
        });
        if let Err(e) = result {
            if !waiting {
                let retry = RETRY.as_secs();
                home.event("disconnect", &format!("ドングルを使えません ({e})。{retry}秒ごとにつなぎ直します"), None);
            }
            waiting = true;
            home.keep_typed();
            std::thread::sleep(RETRY);
        }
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
    fn serve(&mut self, mut link: Link, now: impl Fn() -> u64) -> Result<()> {
        self.event("connect", "接続しました。pingを待っています", None);
        self.bench.stop();
        self.socket = None;
        self.open_coap(true);
        let mut coap_at = now() + RETRY_COAP;
        let mut arriving = 0;
        while !stopped() {
            let t = now();
            while let Some(e) = link.modem.poll(t)? {
                match e {
                    Event::Received { item, .. } => self.receive(&mut link, item, t)?,
                    Event::Status(s) if s.carrier_sense_timeout() == Some(true) => {
                        self.event("busy", "混雑のため、モデムが送信をやめました", None);
                    }
                    _ => {}
                }
            }
            self.answer_waiting(&mut link, t)?;
            if self.net.is_some() && self.socket.is_none() && t >= coap_at {
                self.open_coap(false);
                coap_at = t + RETRY_COAP;
            }
            // Messages and questions to the modem would cost the test packets.
            let testing = self.bench(&mut link, t)?;
            if !testing {
                self.take_typed();
                self.receive_coap(t);
                if self.socket.is_none() || !self.chat.is_idle() {
                    self.chat(&mut link, t)?;
                } else {
                    self.send_mail(t);
                }
                self.check_busy(&mut link, t)?;
            }

            let mut wait = if t < arriving { 20 } else { WAIT };
            if !link.answers.is_empty() || self.bench.next().is_some() {
                wait = wait.min(link.free_at.saturating_sub(t).max(1));
            }
            let mut fds = vec![link.modem.transport().as_raw_fd()];
            // What isn't read would end every wait.
            fds.extend(self.socket.as_ref().filter(|_| !testing).map(|s| s.as_raw_fd()));
            wait_any(&fds, wait as u32);
            if now() < t + wait {
                // Perhaps part of a packet, whose end the driver must notice.
                arriving = now() + 100;
            }
        }
        Ok(())
    }

    fn receive(&mut self, link: &mut Link, item: Rx, now: u64) -> Result<()> {
        let (from, to, seq, rssi) = match &item {
            Rx::Packet(p, rssi) => (p.from, p.to, p.seq, *rssi),
            Rx::Text(t, rssi) => (t.from, t.to, t.seq, *rssi),
            Rx::Raw(raw) => {
                let (data, rssi) = split_rssi(raw);
                if self.bench.receive(data, rssi, now, self.chat.peer) {
                    link.check = None;
                    let before = self.bench.replaced();
                    self.log_bench(before);
                } else {
                    let start = hex(&data[..data.len().min(24)]);
                    self.event("data", &format!("ほかのデータ {}バイト: {start}", data.len()), None);
                }
                return Ok(());
            }
        };
        let row = about(from, seq, rssi);
        let kind = match &item {
            Rx::Packet(p, _) if p.kind == Kind::Ping => "ping",
            Rx::Packet(p, _) if p.kind == Kind::Pong => "pong",
            Rx::Packet(..) => "text_ack",
            _ => "text",
        };
        let ours = to == self.me;
        if ours && self.bench.peer() == Some(from) {
            // Back to normal.
            let run = self.bench.stop();
            self.log_bench(run);
        }
        match item {
            Rx::Packet(p, _) if ours && p.kind == Kind::Ping => self.ping(link, p, row, now),
            Rx::Text(t, _) if ours => self.text(link, t, row, now),
            Rx::Packet(p, _) if ours && p.kind == Kind::Ack => {
                if let Some(t) = self.chat.ack(&p) {
                    self.event("text_ok", &format!("届きました #{seq}: {}", t.text), Some(row));
                    self.keep("out", from, rssi, &t.text);
                }
                Ok(())
            }
            _ => {
                self.event("other", &format!("自分あてのpingではない: {kind} {from}→{to} #{seq}"), Some(row));
                Ok(())
            }
        }
    }

    fn ping(&mut self, link: &mut Link, p: Packet, row: About, now: u64) -> Result<()> {
        self.count = self.count.wrapping_add(1);
        self.last_rssi = row.rssi;
        self.heard(p.from, now, true);
        // The answer first, then the log. If it fails, the ping is logged, too.
        let result = if self.pong { self.answer(link, Kind::Pong, row, self.count, now) } else { Ok(false) };
        let text = format!("ping #{} {}から {} 累計{}", p.seq, p.from, dbm(row.rssi), self.count);
        self.event("ping", &text, Some(row));
        if result? {
            self.log_pong(row);
        }
        Ok(())
    }

    fn log_pong(&self, row: About) {
        let (to, seq) = (row.from.unwrap_or(0), row.seq.unwrap_or(0));
        self.event("pong", &format!("pong #{seq} {to}へ"), Some(row));
    }

    /// Acknowledges repeats as well: the first acknowledgement got lost.
    fn text(&mut self, link: &mut Link, mut t: Text, row: About, now: u64) -> Result<()> {
        self.heard(t.from, now, false);
        let result = self.answer(link, Kind::Ack, row, 0, now);
        t.text = clean(&t.text);
        let new = match &mut self.mail {
            Some(mail) => saved(mail.is_new(t.from, &t.text, None, t.seq), true),
            None => self.chat.is_new(&t),
        };
        if new {
            self.event("text", &format!("★ {}から {}: {}", t.from, dbm(row.rssi), t.text), Some(row));
            self.keep("in", t.from, row.rssi, &t.text);
        } else {
            self.event("text_again", &format!("再送を受信 #{}", t.seq), Some(row));
        }
        result.map(|_| ())
    }

    fn heard(&mut self, from: u8, now: u64, ping: bool) {
        self.chat.heard(from, now, ping);
        if let Some(mail) = &mut self.mail {
            mail.heard(from, now, ping);
        }
    }

    /// Sends it now, or as soon as the modem is free. Returns whether it did.
    fn answer(&mut self, link: &mut Link, kind: Kind, to: About, count: u16, now: u64) -> Result<bool> {
        let (station, seq) = (to.from.unwrap_or(0), to.seq.unwrap_or(0));
        let packet =
            Packet { kind, from: self.me, to: station, seq, unix: unix(), home_rssi: to.rssi, home_count: count };
        link.answers.push_back((now, packet));
        // With one before it, this has to wait.
        Ok(link.answers.len() == 1 && self.answer_next(link, now)?.is_some())
    }

    fn answer_next(&mut self, link: &mut Link, now: u64) -> Result<Option<Packet>> {
        let Some(&(_, packet)) = link.answers.front() else { return Ok(None) };
        if link.send(now, packet.to, &packet.encode())?.is_none() {
            return Ok(None);
        }
        link.answers.pop_front();
        // A CoAP message comes right after the answer, and a question would
        // cost it. An acknowledgement shows by itself that all went well.
        let strict = link.modem.config().strict.is_some();
        link.check = (strict && self.socket.is_none() && !self.chat.is_waiting()).then_some(now + CHECK);
        Ok(Some(packet))
    }

    /// Sends the answers that had to wait.
    fn answer_waiting(&mut self, link: &mut Link, now: u64) -> Result<()> {
        link.answers.retain(|a| now < a.0 + ANSWER_AGE);
        while let Some(p) = self.answer_next(link, now)? {
            if p.kind == Kind::Pong {
                self.log_pong(about(p.to, p.seq, p.home_rssi));
            }
        }
        Ok(())
    }

    /// Asks the modem whether it dropped the last answer. That costs what is
    /// arriving at that moment.
    fn check_busy(&mut self, link: &mut Link, now: u64) -> Result<()> {
        if link.check.is_some_and(|t| now >= t) {
            match link.modem.ask_status(now, MayLosePacket) {
                Err(Error::Busy { .. }) => return Ok(()),
                Err(Error::Transport(e)) => return Err(e.into()),
                _ => link.check = None,
            }
        }
        Ok(())
    }

    /// Whether a throughput test is on.
    fn bench(&mut self, link: &mut Link, now: u64) -> Result<bool> {
        if let Some((to, data)) = self.bench.next() {
            if let Some(end) = link.send(now, to, data)? {
                self.bench.sent(end + BENCH_MARGIN);
            }
        }
        let run = self.bench.finished(now);
        self.log_bench(run);
        Ok(self.bench.is_active())
    }

    fn log_bench(&self, run: Option<Run>) {
        let Some(r) = run else { return };
        let text = format!(
            "速度測定に答えました: {}から{}個、{}個を返送 {}",
            r.from,
            r.received,
            r.sent,
            dbm(r.rssi)
        );
        self.event("bench", &text, Some(about(r.from, r.received, r.rssi)));
    }

    /// What was typed while there is no dongle, or just before the end.
    fn keep_typed(&mut self) {
        if let Some(mail) = &mut self.mail {
            for line in self.typed.try_iter() {
                if !saved(mail.say(&line, unix()), true) {
                    println!("いっぱいなので預かれません");
                }
            }
        }
    }

    fn take_typed(&mut self) {
        if self.socket.is_some() {
            return self.keep_typed();
        }
        for line in self.typed.try_iter() {
            self.chat.say(&line);
            if self.chat.peer.is_none() {
                println!("まだだれからも受信していません。受信したら送ります");
            }
        }
    }

    /// TEXT packets: given up after four times.
    fn chat(&mut self, link: &mut Link, now: u64) -> Result<()> {
        if let Some(lost) = self.chat.timeout(now) {
            let row = about(lost.from, lost.seq, None);
            self.event("text_lost", &format!("届きませんでした: {}", lost.text), Some(row));
            self.keep("lost", lost.to, None, &lost.text);
        }
        let Some(message) = self.chat.next(now).cloned() else { return Ok(()) };
        if link.send(now, message.to, &message.encode())?.is_some() {
            self.chat.sent(now);
            // What isn't confirmed is repeated, so there is no need to ask.
            link.check = None;
            let Text { from, to, seq, text } = message;
            self.event("text_sent", &format!("{to}へ送信 #{seq}: {text}"), Some(about(from, seq, None)));
        }
        Ok(())
    }

    fn open_coap(&mut self, tell: bool) {
        let Some([a, b, c]) = self.net else { return };
        let bind = UdpSocket::bind((Ipv4Addr::new(a, b, c, self.me), coap::PORT));
        match bind.and_then(|s| s.set_nonblocking(true).map(|_| s)) {
            Ok(socket) => {
                println!("CoAPを待っています: coap://{a}.{b}.{c}.{}/msg", self.me);
                self.socket = Some(socket);
            }
            Err(e) if tell => println!("CoAPは使えません ({e})。文字は従来の形式で送ります"),
            Err(_) => {}
        }
    }

    fn send_coap(&self, data: &[u8], station: u8, port: u16) {
        let (Some(socket), Some([a, b, c])) = (&self.socket, self.net) else { return };
        if let Err(e) = socket.send_to(data, (Ipv4Addr::new(a, b, c, station), port)) {
            println!("CoAPを送れません ({e})");
        }
    }

    fn receive_coap(&mut self, now: u64) {
        let mut buf = [0; 1500];
        while let Some(Ok((n, from))) = self.socket.as_ref().map(|s| s.recv_from(&mut buf)) {
            let SocketAddr::V4(from) = from else { continue };
            let address = from.ip().octets();
            if self.net.is_some_and(|net| address.starts_with(&net)) {
                self.coap(&buf[..n], address, from.port(), now);
            }
        }
    }

    fn coap(&mut self, data: &[u8], address: [u8; 4], port: u16, now: u64) {
        let station = address[3];
        let waiting = self.mail.as_ref().map_or(0, Mailbox::len);
        let status = format!("rssi={} waiting={waiting} uptime={}", self.last_rssi.map_or("none".into(), |r| r.to_string()), now / 1000);
        let (reply, post) = match self.server.receive(now, (address, port), data, &status) {
            Handled::Other => return self.answered(station, data, now),
            Handled::Request { reply, post } => (reply, post),
        };
        if let Some(reply) = reply {
            self.send_coap(&reply, station, port);
            if let Some(mail) = &mut self.mail {
                mail.heard(station, now, false);
            }
        }
        let Some(post) = post else { return };
        let text = clean(&post.text);
        let row = About { from: Some(station), seq: post.id.map(|id| id as u16), rssi: None };
        // Without an id, there is no telling.
        let new = match (post.id, &mut self.mail) {
            (Some(id), Some(mail)) => saved(mail.is_new(station, &text, Some(id), id as u16), true),
            _ => true,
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
        let Some(mail) = &mut self.mail else { return };
        let Some((answer, letter)) = saved(mail.answer(station, data, now), None) else { return };
        mail.heard(station, now, false);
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
        let Some(mail) = &mut self.mail else { return };
        if let Some(late) = mail.timeout(now).cloned() {
            let text = format!("返事がないので預かります #{}: {}", late.seq(), late.text);
            return self.event("text_wait", &text, None);
        }
        let Some((letter, data)) = mail.next(now) else { return };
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

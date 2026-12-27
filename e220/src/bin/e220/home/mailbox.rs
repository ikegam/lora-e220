//! Keeps messages for others until they are heard, and in a file until they
//! are delivered. Times are ms, except for when something was written.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use e220::coap::{Answer, Exchange, Post};
use e220::protocol::TEXT_MAX;

use crate::logs::{field, Local};

/// Messages kept.
const MAX: usize = 64;
/// Messages received that are remembered to recognize a repeat.
const REMEMBER: usize = 64;
/// Someone heard this recently can hear us, too: the Tab5 pings every 5 s.
const IN_RANGE: u64 = 8000;
/// Lets the Tab5 go first, which sends right after its ping.
const GAP: u64 = 1300;
const JITTER: u64 = 600;
/// Seconds between writing and arriving from which on the time is shown.
const LATE: u32 = 60;

/// Started this long after a ping, a message is over before the next one, 5 s
/// later (SF9).
const SLOT: u64 = 2800;
/// No ping for this long: no need to wait for one.
const SILENT: u64 = 6000;

/// Whether what is sent now would meet the next ping.
fn meets_ping(last_ping: Option<u64>, now: u64) -> bool {
    last_ping.is_some_and(|t| (SLOT..=SILENT).contains(&now.saturating_sub(t)))
}

/// A line in pieces that fit into a message, without control characters.
fn split(line: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for c in clean(line).trim().chars() {
        match parts.last_mut() {
            Some(p) if p.len() + c.len_utf8() <= TEXT_MAX => p.push(c),
            _ => parts.push(c.into()),
        }
    }
    parts
}

/// Texts come from anyone: no control characters, which could upset the
/// terminal, and none that turn the writing direction.
pub fn clean(s: &str) -> String {
    let bad =
        |c: char| c.is_control() || matches!(c, '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    s.replace(bad, " ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Letter {
    id: u32,
    /// 0: for whoever is heard first.
    pub to: u8,
    written: u32,
    pub text: String,
}

impl Letter {
    /// The number that a TEXT packet with the same message has.
    pub fn seq(&self) -> u16 {
        self.id as u16
    }
}

/// A message received.
struct Seen {
    from: u8,
    /// None if it came as a TEXT packet.
    id: Option<u32>,
    /// Lower half of the id.
    seq: u16,
    text: String,
}

pub struct Mailbox {
    outbox: PathBuf,
    inbox: PathBuf,
    random: fn() -> u32,
    waiting: VecDeque<Letter>,
    seen: VecDeque<Seen>,
    heard: HashMap<u8, u64>,
    gave_up: HashMap<u8, u64>,
    /// Who sent the last ping, and when.
    last_ping: Option<(u8, u64)>,
    ready: u64,
    mid: u16,
    exchange: Option<Exchange>,
}

impl Mailbox {
    /// With what is in the files in `dir`: `outbox.tsv` (id, to, written,
    /// text) and `inbox.tsv` (from, id, number, text).
    pub fn open(dir: &Path, random: fn() -> u32) -> io::Result<Self> {
        let (outbox, inbox) = (dir.join("outbox.tsv"), dir.join("inbox.tsv"));
        let letter = |[id, to, written, text]: [&str; 4]| {
            let id = u32::from_str_radix(id, 16).ok()?;
            Some(Letter { id, to: to.parse().ok()?, written: written.parse().ok()?, text: text.into() })
        };
        let seen = |[from, id, seq, text]: [&str; 4]| {
            let id = if id.is_empty() { None } else { Some(u32::from_str_radix(id, 16).ok()?) };
            Some(Seen { from: from.parse().ok()?, id, seq: seq.parse().ok()?, text: text.into() })
        };
        Ok(Self {
            waiting: load(&outbox, letter)?,
            seen: load(&inbox, seen)?,
            outbox,
            inbox,
            random,
            heard: HashMap::new(),
            gave_up: HashMap::new(),
            last_ping: None,
            ready: 0,
            mid: random() as u16,
            exchange: None,
        })
    }

    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// Takes a line that was typed, for whoever sent the last ping. False if
    /// there is no room.
    pub fn say(&mut self, line: &str, written: u32) -> io::Result<bool> {
        let parts = split(line);
        if parts.is_empty() {
            return Ok(true);
        }
        if self.waiting.len() + parts.len() > MAX {
            return Ok(false);
        }
        let (to, random) = (self.last_ping.map_or(0, |p| p.0), self.random);
        self.waiting.extend(parts.into_iter().map(|text| Letter { id: random(), to, written, text }));
        self.save_outbox()?;
        Ok(true)
    }

    /// Something valid came from there. The answer goes out right after.
    pub fn heard(&mut self, from: u8, now: u64, ping: bool) {
        self.heard.insert(from, now);
        self.ready = self.ready.max(now + GAP + (self.random)() as u64 % JITTER);
        if ping {
            self.last_ping = Some((from, now));
            self.waiting.iter_mut().filter(|l| l.to == 0).for_each(|l| l.to = from);
        }
    }

    /// What to send now, if anything. Counts it as sent.
    pub fn next(&mut self, now: u64) -> Option<(&Letter, &[u8])> {
        let letter = self.waiting.front()?;
        if now < self.ready || meets_ping(self.last_ping.map(|p| p.1), now) {
            return None;
        }
        if self.exchange.is_none() {
            let heard = *self.heard.get(&letter.to)?;
            if now >= heard + IN_RANGE || self.gave_up.get(&letter.to).is_some_and(|&t| heard <= t) {
                return None;
            }
            self.mid = self.mid.wrapping_add(1);
            let post = Post { id: Some(letter.id), written: letter.written, text: letter.text.clone() };
            self.exchange = Some(Exchange::new(&post, self.mid, (self.random)()));
        }
        let exchange = self.exchange.as_mut().filter(|e| e.due(now))?;
        exchange.sent(now);
        Some((letter, exchange.packet()))
    }

    /// If `data` answers the message on its way: what became of it.
    pub fn answer(&mut self, from: u8, data: &[u8], now: u64) -> io::Result<Option<(Answer, Letter)>> {
        let Some(letter) = self.waiting.front().filter(|l| l.to == from).cloned() else { return Ok(None) };
        let Some(answer) = self.exchange.as_ref().and_then(|e| e.answer(data)) else { return Ok(None) };
        self.exchange = None;
        if answer == Answer::NotNow {
            self.gave_up.insert(from, now);
        } else {
            self.waiting.pop_front();
            self.save_outbox()?;
        }
        Ok(Some((answer, letter)))
    }

    /// The message, when there was no answer to the last repeat either. It
    /// waits until the other side is heard again.
    pub fn timeout(&mut self, now: u64) -> Option<&Letter> {
        self.exchange.take_if(|e| e.dead(now))?;
        let letter = self.waiting.front()?;
        self.gave_up.insert(letter.to, now);
        Some(letter)
    }

    /// Whether this message is not a repeat, however it came. Notes it. `seq`
    /// alone is for TEXT packets.
    pub fn is_new(&mut self, from: u8, text: &str, id: Option<u32>, seq: u16) -> io::Result<bool> {
        let same = |s: &Seen| {
            (s.from, s.seq, &s.text[..]) == (from, seq, text) && (s.id.is_none() || id.is_none() || s.id == id)
        };
        if self.seen.iter().any(same) {
            return Ok(false);
        }
        self.seen.push_back(Seen { from, id, seq, text: text.into() });
        while self.seen.len() > REMEMBER {
            self.seen.pop_front();
        }
        let id = |s: &Seen| field(s.id.map(|id| format!("{id:08x}")));
        save(&self.inbox, self.seen.iter().map(|s| format!("{}\t{}\t{}\t{}\n", s.from, id(s), s.seq, s.text)))?;
        Ok(true)
    }

    fn save_outbox(&self) -> io::Result<()> {
        let line = |l: &Letter| format!("{:08x}\t{}\t{}\t{}\n", l.id, l.to, l.written, l.text);
        save(&self.outbox, self.waiting.iter().map(line))
    }
}

/// Puts the time it was written before a text that comes late.
pub fn dated(text: &str, written: u32, now: u32) -> String {
    let age = now.saturating_sub(written);
    if written == 0 || age < LATE {
        return text.into();
    }
    let at = Local::at(written);
    let day = if age < 12 * 3600 { String::new() } else { at.date() + " " };
    format!("({day}{}に書いた) {text}", at.minute())
}

fn load<T>(path: &Path, parse: impl Fn([&str; 4]) -> Option<T>) -> io::Result<VecDeque<T>> {
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(VecDeque::new()),
        other => other.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?,
    };
    let mut all = VecDeque::new();
    for line in String::from_utf8_lossy(&bytes).lines() {
        let mut fields = line.splitn(4, '\t');
        let item = std::array::from_fn(|_| fields.next().unwrap_or(""));
        // Going on would lose it with the next message.
        let item = parse(item).filter(|_| line.matches('\t').count() >= 3);
        all.push_back(item.ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidData, format!("{}: 読めない行があります: {line}", path.display()))
        })?);
    }
    Ok(all)
}

/// Stopped at any moment, this leaves either the old file or the new one.
fn save(path: &Path, lines: impl Iterator<Item = String>) -> io::Result<()> {
    let new = path.with_extension("tsv.new");
    let mut file = File::create(&new)?;
    file.write_all(lines.collect::<String>().as_bytes())?;
    file.sync_all()?;
    std::fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for each test.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("e220-mailbox-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// No jitter, and a ping from 3 at 0.
        fn mailbox(&self) -> Mailbox {
            let mut m = Mailbox::open(&self.0, || 0).unwrap();
            m.heard(3, 0, true);
            m
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn send(m: &mut Mailbox, now: u64) -> Option<(Letter, Vec<u8>)> {
        m.next(now).map(|(l, b)| (l.clone(), b.to_vec()))
    }

    fn reply(request: &[u8], kind: u8, code: u8) -> Vec<u8> {
        vec![kind, code, request[2], request[3]]
    }

    #[test]
    fn long_lines_are_cut_between_characters() {
        assert!(split("  \n").is_empty());
        assert_eq!(split(&format!("{}\x1b[2J\u{202e}?\n", "あ".repeat(41))), ["あ".repeat(40), "あ [2J ?".into()]);
    }

    #[test]
    fn in_order_and_kept_until_delivered() {
        let dir = Dir::new("order");
        let mut m = dir.mailbox();
        assert!(m.say("a\n", 5).unwrap() && m.say(&"い".repeat(41), 6).unwrap() && m.say(" \n", 6).unwrap());
        assert_eq!(send(&mut m, 1200), None);
        let (letter, request) = send(&mut m, 1400).unwrap();
        assert_eq!((letter.to, &letter.text[..], send(&mut m, 1500)), (3, "a", None));
        let taken = reply(&request, 0x60, 0x44);
        assert_eq!(m.answer(2, &taken, 1500).unwrap(), None);
        assert_eq!(m.answer(3, &taken, 1500).unwrap().unwrap().0, Answer::Taken);
        let mut m = dir.mailbox();
        assert_eq!(m.len(), 2);
        let (letter, _) = send(&mut m, 1400).unwrap();
        assert_eq!((letter.text, letter.written), ("い".repeat(40), 6));
    }

    #[test]
    fn only_to_those_who_are_heard() {
        let dir = Dir::new("heard");
        let mut m = Mailbox::open(&dir.0, || 0).unwrap();
        m.say("a", 0).unwrap();
        assert_eq!(send(&mut m, 100_000), None);
        m.heard(3, 100_000, true);
        let mut sent = vec![];
        for now in (100_000..400_000).step_by(100) {
            if m.timeout(now).is_some() {
                sent.push(0);
            }
            sent.extend(send(&mut m, now).map(|(l, _)| l.to));
        }
        assert_eq!(sent, [3, 3, 3, 0]);
        m.heard(3, 500_000, true);
        assert!(send(&mut m, 502_000).is_some());
    }

    #[test]
    fn refused_or_not_now() {
        let dir = Dir::new("refused");
        let mut m = dir.mailbox();
        m.say("a", 0).unwrap();
        m.say("b", 0).unwrap();
        for (kind, code, want) in [(0x60, 0x80, Answer::Refused), (0x70, 0, Answer::NotNow)] {
            let (_, request) = send(&mut m, 1400).unwrap();
            assert_eq!(m.answer(3, &reply(&request, kind, code), 1400).unwrap().unwrap().0, want);
        }
        assert_eq!((m.len(), send(&mut m, 1500)), (1, None));
        for i in 0..70 {
            assert_eq!(m.say("x", 0).unwrap(), i < 63, "{i}");
        }
    }

    #[test]
    fn each_message_once_however_it_comes() {
        let dir = Dir::new("once");
        let mut m = dir.mailbox();
        let coap = |m: &mut Mailbox, from, text, id: u32| m.is_new(from, text, Some(id), id as u16).unwrap();
        assert_eq!([coap(&mut m, 3, "x", 0x10001), coap(&mut m, 3, "x", 0x10001)], [true, false]);
        assert!(!m.is_new(3, "x", None, 1).unwrap());
        let mut m = dir.mailbox();
        assert_eq!([coap(&mut m, 3, "x", 0x10001), coap(&mut m, 3, "x", 0x20001)], [false, true]);
        assert_eq!([coap(&mut m, 2, "x", 0x10001), m.is_new(3, "y", None, 1).unwrap()], [true, true]);
    }

    /// Written by lib/mailbox.rb, which was here before.
    #[test]
    fn files_of_the_ruby_version() {
        let dir = Dir::new("ruby");
        let (outbox, inbox) = ("0000beef\t0\t1798254000\tこんにちは\n1234abcd\t3\t0\ta b\n", "3\t1234abcd\t43981\t公園\n2\t\t7\tx\n");
        std::fs::write(dir.0.join("outbox.tsv"), outbox).unwrap();
        std::fs::write(dir.0.join("inbox.tsv"), inbox).unwrap();
        let mut m = dir.mailbox();
        assert_eq!((m.len(), m.waiting[0].to, m.waiting[1].id), (2, 3, 0x1234ABCD));
        assert!(!m.is_new(3, "公園", None, 0xABCD).unwrap() && !m.is_new(2, "x", None, 7).unwrap());
        m.waiting[0].to = 0;
        m.save_outbox().unwrap();
        assert!(m.is_new(2, "y", None, 8).unwrap());
        assert_eq!(std::fs::read_to_string(dir.0.join("outbox.tsv")).unwrap(), outbox);
        assert_eq!(std::fs::read_to_string(dir.0.join("inbox.tsv")).unwrap(), format!("{inbox}2\t\t8\ty\n"));
        // Nothing is thrown away because one line is damaged.
        std::fs::write(dir.0.join("outbox.tsv"), format!("{outbox}zz\t3\n")).unwrap();
        assert!(Mailbox::open(&dir.0, || 0).is_err());
    }

    #[test]
    fn late_ones_say_when_they_were_written() {
        let now = 1_798_254_000;
        assert_eq!((dated("x", now - 59, now), dated("x", 0, now)), ("x".into(), "x".into()));
        let at = Local::at(now - 60).minute();
        assert_eq!(dated("x", now - 60, now), format!("({at}に書いた) x"));
        let at = Local::at(now - 90_000);
        assert_eq!(dated("x", now - 90_000, now), format!("({} {}に書いた) x", at.date(), at.minute()));
    }
}

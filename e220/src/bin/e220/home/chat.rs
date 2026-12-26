//! Text messages without CoAP: what to send when, what to repeat, and what is
//! a repeat. Used where there is no lora0. docs/protocol.md has the rules.
//! Times are ms.

use std::collections::VecDeque;

use e220::protocol::{Packet, Text, TEXT_MAX};

/// The first time and three repeats.
const TRIES: u32 = 4;
/// SF9: text about 1.1 s, acknowledgement 0.5 s, up to 2 s while the Tab5 waits
/// for a pong, and some to spare.
const ACK_TIMEOUT: u64 = 5000;
/// Until both sides have finished sending.
const GAP: u64 = 800;
/// So that two sides don't collide again and again.
const JITTER: u64 = 800;
/// Started this long after a ping, a message is over before the next one, 5 s
/// later (SF9).
pub const SLOT: u64 = 2800;
/// No ping for this long: no need to wait for one.
pub const SILENT: u64 = 6000;
/// Messages received that are remembered to recognize a repeat.
const REMEMBER: usize = 8;

/// Whether what is sent now would meet the next ping.
pub fn meets_ping(last_ping: Option<u64>, now: u64) -> bool {
    last_ping.is_some_and(|t| (SLOT..=SILENT).contains(&now.saturating_sub(t)))
}

/// A line in pieces that fit into a message, without control characters.
pub fn split(line: &str) -> Vec<String> {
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

pub struct Chat {
    me: u8,
    /// Starts at random: from 1, new messages after a restart would look like
    /// repeats.
    seq: u16,
    random: fn() -> u32,
    waiting: VecDeque<String>,
    /// Who was heard last.
    pub peer: Option<u8>,
    seen: VecDeque<Text>,
    current: Option<Text>,
    tries: u32,
    deadline: Option<u64>,
    ready: u64,
    last_ping: Option<u64>,
}

impl Chat {
    pub fn new(me: u8, seq: u16, random: fn() -> u32) -> Self {
        Self {
            me,
            seq,
            random,
            waiting: VecDeque::new(),
            peer: None,
            seen: VecDeque::new(),
            current: None,
            tries: 0,
            deadline: None,
            ready: 0,
            last_ping: None,
        }
    }

    fn jitter(&self) -> u64 {
        (self.random)() as u64 % JITTER
    }

    /// Queues a line that was typed.
    pub fn say(&mut self, line: &str) {
        self.waiting.extend(split(line));
    }

    /// A ping or message for us came from there. The answer goes out right after.
    pub fn heard(&mut self, from: u8, now: u64, ping: bool) {
        self.peer = Some(from);
        if ping {
            self.last_ping = Some(now);
        }
        self.ready = now + GAP + self.jitter();
    }

    /// Whether this message is not a repeat. Notes it.
    pub fn is_new(&mut self, message: &Text) -> bool {
        if self.seen.contains(message) {
            return false;
        }
        if self.seen.len() == REMEMBER {
            self.seen.pop_front();
        }
        self.seen.push_back(message.clone());
        true
    }

    /// What to send now, if anything. Call `sent` if it went out.
    pub fn next(&mut self, now: u64) -> Option<&Text> {
        if self.deadline.is_some() || now < self.ready || meets_ping(self.last_ping, now) {
            return None;
        }
        if self.current.is_none() {
            let text = self.waiting.front()?.clone();
            self.current = Some(Text { from: self.me, to: self.peer?, seq: self.seq, text });
        }
        self.current.as_ref()
    }

    pub fn sent(&mut self, now: u64) {
        self.tries += 1;
        self.deadline = Some(now + ACK_TIMEOUT);
    }

    /// Whether an acknowledgement may come.
    pub fn is_waiting(&self) -> bool {
        self.deadline.is_some()
    }

    /// Whether everything has been delivered or given up.
    pub fn is_idle(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The message this acknowledges, if it is the one on its way.
    pub fn ack(&mut self, p: &Packet) -> Option<Text> {
        let current = self.current.as_ref()?;
        if (p.from, p.seq) != (current.to, current.seq) {
            return None;
        }
        self.finish()
    }

    /// The message, once it is given up.
    pub fn timeout(&mut self, now: u64) -> Option<Text> {
        if now < self.deadline? {
            return None;
        }
        self.deadline = None;
        self.ready = now + self.jitter();
        if self.tries < TRIES {
            return None;
        }
        self.finish()
    }

    fn finish(&mut self) -> Option<Text> {
        self.waiting.pop_front();
        self.seq = self.seq.wrapping_add(1);
        self.tries = 0;
        self.deadline = None;
        self.current.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e220::protocol::Kind;

    fn chat() -> Chat {
        let mut c = Chat::new(1, 0xFFFF, || 0);
        c.heard(3, 0, true);
        c
    }

    fn ack(from: u8, seq: u16) -> Packet {
        Packet { kind: Kind::Ack, ..Packet::ping(from, 1, seq, 0) }
    }

    fn send(c: &mut Chat, now: u64) -> Option<Text> {
        let t = c.next(now).cloned()?;
        c.sent(now);
        Some(t)
    }

    #[test]
    fn one_after_the_other() {
        let mut c = chat();
        c.say("a\n");
        c.say("b\n");
        assert_eq!(send(&mut c, 500), None);
        assert_eq!(send(&mut c, 800), Some(Text { from: 1, to: 3, seq: 0xFFFF, text: "a".into() }));
        assert_eq!(send(&mut c, 900), None);
        assert_eq!((c.ack(&ack(3, 5)), c.ack(&ack(4, 0xFFFF))), (None, None));
        assert_eq!(c.ack(&ack(3, 0xFFFF)).unwrap().text, "a");
        assert_eq!(c.ack(&ack(3, 0xFFFF)), None);
        let b = send(&mut c, 1000).unwrap();
        assert_eq!((b.seq, &b.text[..]), (0, "b"));
    }

    #[test]
    fn waits_for_someone_and_avoids_the_next_ping() {
        let mut c = Chat::new(1, 0, || 799);
        c.say("a");
        assert_eq!(send(&mut c, 100_000), None);
        c.heard(3, 100_000, true);
        assert_eq!(send(&mut c, 101_500), None);
        assert_eq!(send(&mut c, 104_000), None);
        assert!(send(&mut c, 106_100).is_some());
        // Someone who only sent a message will do, too.
        let mut c = Chat::new(1, 0, || 0);
        c.say("a");
        c.heard(7, 0, false);
        assert_eq!(send(&mut c, 3500).unwrap().to, 7);
    }

    #[test]
    fn three_repeats() {
        let mut c = chat();
        c.say("a");
        c.say("b");
        let (mut sent, mut lost) = (vec![], None);
        for now in (10_000..60_000).step_by(500) {
            lost = c.timeout(now);
            if lost.is_some() {
                break;
            }
            sent.extend(send(&mut c, now).map(|m| (now, m.seq)));
        }
        assert!(sent.len() == 4 && sent.iter().all(|s| s.1 == 0xFFFF), "{sent:?}");
        assert!(sent.windows(2).all(|w| w[1].0 - w[0].0 >= 3500));
        assert_eq!(lost.unwrap().text, "a");
        assert_eq!(send(&mut c, 100_000).unwrap().text, "b");
    }

    #[test]
    fn repeats_are_recognized() {
        let mut c = chat();
        let m = |text: &str| Text { from: 3, to: 1, seq: 1, text: text.into() };
        assert_eq!([c.is_new(&m("x")), c.is_new(&m("x")), c.is_new(&m("y"))], [true, false, true]);
    }

    #[test]
    fn long_lines_are_cut_between_characters() {
        assert!(split("  \n").is_empty());
        assert_eq!(split(&format!("{}\x1b[2J\u{202e}?\n", "あ".repeat(41))), ["あ".repeat(40), "あ [2J ?".into()]);
    }
}

//! The answering side of the throughput test (spec/protocol.md). Times are ms.

use std::collections::VecDeque;

/// Longest packet.
const MAX: usize = 197;
/// Nothing for this long is the end. Two round trips in a row may get lost.
const QUIET: u64 = 12_000;

/// What became of one test.
#[derive(Debug, PartialEq, Eq)]
pub struct Run {
    pub from: u8,
    pub received: u16,
    pub sent: u16,
    /// Median, in dBm.
    pub rssi: Option<i16>,
}

struct Test {
    peer: u8,
    /// Number of the last packet to be echoed.
    index: Option<u8>,
    received: u16,
    sent: u16,
    queue: VecDeque<Vec<u8>>,
    levels: Vec<i16>,
    heard: u64,
}

pub struct Bench {
    me: u8,
    test: Option<Test>,
    replaced: Option<Run>,
}

impl Bench {
    pub fn new(me: u8) -> Self {
        Self { me, test: None, replaced: None }
    }

    pub fn peer(&self) -> Option<u8> {
        self.test.as_ref().map(|t| t.peer)
    }

    /// Whether `data` belongs to a test. `default` is who sent an LBS that
    /// doesn't say.
    pub fn receive(&mut self, data: &[u8], rssi: Option<i16>, now: u64, default: Option<u8>) -> bool {
        let (from, index, queue) = match *data {
            [b'L', b'B', b'E', index, from, ..] => (from, Some(index), VecDeque::from([data.to_vec()])),
            [b'L', b'B', b'S', count, size, ref from @ ..] if from.len() <= 1 => {
                let Some(from) = from.first().copied().or(default) else { return false };
                let size = (size as usize).clamp(4, MAX);
                let packet = |i: u8| {
                    let mut b = vec![i ^ 0x55; size];
                    b[..4].copy_from_slice(&[b'L', b'B', b'D', i]);
                    b
                };
                (from, None, (0..count).map(packet).collect())
            }
            [b'L', b'B', b'D', ..] => return true,
            _ => return false,
        };
        if matches!(from, 0 | 255) {
            return true;
        }
        if from == self.me {
            // An echo of our own. Sent back, it would go to and fro for ever.
            return index.is_some();
        }
        // The next number of the same test?
        let goes_on = |t: &Test| t.peer == from && matches!((t.index, index), (Some(old), Some(new)) if new > old);
        if !self.test.as_ref().is_some_and(goes_on) {
            self.replaced = self.stop();
        }
        let test = self.test.get_or_insert_with(|| Test {
            peer: from,
            index,
            received: 0,
            sent: 0,
            queue: VecDeque::new(),
            levels: Vec::new(),
            heard: now,
        });
        test.index = index;
        test.queue = queue;
        test.received = test.received.wrapping_add(1);
        test.levels.extend(rssi);
        test.heard = now;
        true
    }

    /// Whom to send what, as soon as the modem is free. Then call `sent`.
    pub fn next(&self) -> Option<(u8, &[u8])> {
        let test = self.test.as_ref()?;
        Some((test.peer, test.queue.front()?))
    }

    /// `until` is when it will be out.
    pub fn sent(&mut self, until: u64) {
        if let Some(test) = &mut self.test {
            test.queue.pop_front();
            test.sent = test.sent.wrapping_add(1);
            test.heard = until;
        }
    }

    /// The test, if it ended because nothing came any more.
    pub fn finished(&mut self, now: u64) -> Option<Run> {
        let over = |t: &Test| t.queue.is_empty() && now >= t.heard + QUIET;
        self.test.as_ref().is_some_and(over).then(|| self.stop())?
    }

    /// The test before, if a new one ended it.
    pub fn replaced(&mut self) -> Option<Run> {
        self.replaced.take()
    }

    /// Ends the test, if there is one.
    pub fn stop(&mut self) -> Option<Run> {
        let mut t = self.test.take()?;
        t.levels.sort_unstable();
        let (n, l) = (t.levels.len(), &t.levels);
        // Halves away from zero.
        let rssi = (n > 0).then(|| ((l[(n - 1) / 2] + l[n / 2]) as f32 / 2.0).round() as i16);
        Some(Run { from: t.peer, received: t.received, sent: t.sent, rssi })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lbe(index: u8, from: u8) -> Vec<u8> {
        let mut b = vec![b'x'; 197];
        b[..7].copy_from_slice(&[b'L', b'B', b'E', index, from, 0, 7]);
        b
    }

    #[test]
    fn echoes_all_but_its_own() {
        let mut b = Bench::new(1);
        let level = Some(-80);
        assert!(!b.receive(b"HELLO", level, 0, None) && !b.receive(b"LBE", level, 0, None));
        assert!(b.receive(&lbe(0, 1), level, 0, None) && !b.peer().is_some());
        assert!(b.receive(&lbe(0, 3), level, 0, None));
        assert_eq!(b.next(), Some((3, &lbe(0, 3)[..])));
        b.sent(1600);
        assert_eq!(b.next(), None);
        assert!(b.receive(&lbe(2, 3), None, 7000, None));
        assert_eq!(b.next(), Some((3, &lbe(2, 3)[..])));
        assert_eq!(b.finished(99_000), None); // still something to send
        b.sent(8600);
        assert_eq!(b.finished(20_599), None);
        assert_eq!(b.finished(20_600), Some(Run { from: 3, received: 2, sent: 2, rssi: Some(-80) }));
        assert!(b.finished(99_000).is_none() && !b.peer().is_some());
    }

    #[test]
    fn a_lower_number_is_another_test() {
        let mut b = Bench::new(1);
        for (i, level) in [(0, -80), (1, -83), (0, -80)] {
            b.receive(&lbe(i, 3), Some(level), 0, None);
        }
        let first = b.replaced().unwrap();
        assert_eq!((first.received, first.rssi), (2, Some(-82)));
        assert_eq!((b.replaced(), b.stop().unwrap().received), (None, 1));
    }

    #[test]
    fn sends_as_many_as_asked_for() {
        let mut b = Bench::new(1);
        assert!(!b.receive(b"LBS\x03\xC5", None, 0, None)); // from whom?
        assert!(b.receive(b"LBS\x03\xC5", None, 0, Some(3)));
        for i in 0..3 {
            let (to, data) = b.next().unwrap();
            assert_eq!((to, data.len(), &data[..5]), (3, 197, &[b'L', b'B', b'D', i, i ^ 0x55][..]));
            b.sent(0);
        }
        assert_eq!(b.next(), None);
        assert!(b.receive(b"LBS\x01\xFF\x05", None, 0, Some(3)));
        assert_eq!(b.next().map(|(to, d)| (to, d.len())), Some((5, 197)));
        assert!(b.receive(b"LBS\x01\x00\x05", None, 0, None));
        assert_eq!(b.next().unwrap().1, b"LBD\0");
    }
}

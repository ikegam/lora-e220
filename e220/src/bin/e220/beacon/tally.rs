//! What the received beacons say: the value, and the share that arrived.

use e220::beacon::{Beacon, MAX};

use super::JITTER;

/// Two dongles hear the same packet at about the same time.
const SAME_MS: u64 = 10_000;

/// A place where the receiver was.
#[derive(Debug, Default)]
pub struct Place {
    pub name: String,
    /// Time with a dongle listening there.
    pub ms: u64,
    pub received: u32,
    pub best_rssi: Option<i16>,
}

pub struct Tally {
    every_ms: u64,
    /// The latest packets with their time, to notice what comes twice.
    recent: Vec<(u64, Beacon)>,
    previous: Option<(u64, u16)>,
    pub received: u32,
    /// Of each value: how often it came, and the number it came with first.
    values: [(u32, Option<u16>); MAX as usize + 1],
    confirmed: [bool; MAX as usize + 1],
    steps: Steps,
    pub places: Vec<Place>,
    /// The place in use.
    pub here: usize,
}

/// From one received packet to the next, all added up, while the sender kept
/// counting.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Steps {
    pub received: u32,
    /// Going by the sequence numbers.
    pub sent: u32,
    pub ms: u64,
}

impl Tally {
    pub fn new(every_ms: u64) -> Self {
        Self {
            every_ms,
            recent: Vec::new(),
            previous: None,
            received: 0,
            values: Default::default(),
            confirmed: Default::default(),
            steps: Steps::default(),
            places: vec![Place::default()],
            here: 0,
        }
    }

    /// Counts a beacon that came at this Unix time. False if another dongle
    /// has already heard it.
    pub fn beacon(&mut self, at_ms: u64, beacon: Beacon, rssi: Option<i16>) -> bool {
        let place = &mut self.places[self.here];
        place.best_rssi = place.best_rssi.max(rssi);
        self.recent.retain(|(ms, _)| at_ms < ms + SAME_MS);
        if self.recent.iter().any(|(_, b)| *b == beacon) {
            return false;
        }
        self.recent.push((at_ms, beacon));
        self.received += 1;
        place.received += 1;

        let (count, first) = &mut self.values[beacon.value as usize];
        *count += 1;
        if *first.get_or_insert(beacon.seq) != beacon.seq {
            self.confirmed[beacon.value as usize] = true;
        }

        if let Some((ms, seq)) = self.previous.replace((at_ms, beacon.seq)) {
            let (passed, sent) = (at_ms.saturating_sub(ms), beacon.seq.wrapping_sub(seq) as u32);
            // More than can have been sent: it has started again elsewhere.
            let most = passed as f64 / (self.every_ms as f64 * (1.0 - JITTER)) + 2.0;
            if sent > 0 && sent as f64 <= most {
                self.steps.received += 1;
                self.steps.sent += sent;
                self.steps.ms += passed;
            }
        }
        true
    }

    /// The values that came at least twice, with different numbers.
    pub fn confirmed(&self) -> Vec<u8> {
        (0..=MAX).filter(|&v| self.confirmed[v as usize]).collect()
    }

    /// All values that came, and how often.
    pub fn values(&self) -> Vec<(u8, u32)> {
        (0..=MAX).map(|v| (v, self.values[v as usize].0)).filter(|v| v.1 > 0).collect()
    }

    /// None before there are two packets to compare.
    pub fn steps(&self) -> Option<Steps> {
        Some(self.steps).filter(|s| s.sent > 0)
    }

    /// Time from one packet to the next: measured if possible.
    pub fn interval_ms(&self) -> f64 {
        self.steps().map_or(self.every_ms as f64, |s| s.ms as f64 / s.sent as f64)
    }

    /// Packets probably sent in this time.
    pub fn expected(&self, ms: u64) -> f64 {
        ms as f64 / self.interval_ms()
    }

    pub fn listened(&mut self, ms: u64) {
        self.places[self.here].ms += ms;
    }

    pub fn total_ms(&self) -> u64 {
        self.places.iter().map(|p| p.ms).sum()
    }

    /// Goes to a place, also back to an earlier one.
    pub fn go(&mut self, name: &str) {
        self.here = self.places.iter().position(|p| p.name == name).unwrap_or_else(|| {
            self.places.push(Place { name: name.into(), ..Place::default() });
            self.places.len() - 1
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(packets: &[(u64, u8, u16)]) -> Tally {
        let mut t = Tally::new(2000);
        for &(seconds, value, seq) in packets {
            t.beacon(1_800_000_000_000 + seconds * 1000, Beacon { value, seq }, Some(-130));
        }
        t
    }

    #[test]
    fn confirmed_by_a_second_number() {
        assert!(tally(&[]).confirmed().is_empty());
        assert!(tally(&[(0, 9, 5)]).confirmed().is_empty());
        // The same packet from another dongle, and the same number later.
        assert!(tally(&[(0, 9, 5), (0, 9, 5), (100, 9, 5)]).confirmed().is_empty());
        // Different values don't confirm each other.
        let t = tally(&[(0, 9, 5), (10, 8, 10)]);
        assert!(t.confirmed().is_empty());
        assert_eq!(t.values(), [(8, 1), (9, 1)]);
        assert_eq!(tally(&[(0, 9, 5), (10, 8, 10), (20, 9, 15)]).confirmed(), [9]);
        assert_eq!(tally(&[(0, 0, 5), (20, 0, 15)]).confirmed(), [0]);
        // The sender was given another value.
        assert_eq!(tally(&[(0, 9, 5), (2, 9, 6), (60, 3, 700), (62, 3, 701)]).confirmed(), [3, 9]);
    }

    #[test]
    fn each_packet_counts_once() {
        let mut t = Tally::new(2000);
        let b = Beacon { value: 1, seq: 7 };
        assert!(t.beacon(1000, b, Some(-137)));
        assert!(!t.beacon(1003, b, Some(-131)));
        assert!(t.beacon(3000, Beacon { value: 1, seq: 8 }, None));
        assert!(!t.beacon(3001, Beacon { value: 1, seq: 8 }, None));
        assert_eq!((t.received, t.places[0].received, t.places[0].best_rssi), (2, 2, Some(-131)));
    }

    #[test]
    fn rate_from_the_numbers() {
        assert_eq!(tally(&[(0, 9, 100)]).steps(), None);
        assert_eq!(tally(&[(0, 9, 100)]).interval_ms(), 2000.0);
        // 3 received after the first, of 400 sent, also across the wrap.
        let t = tally(&[(0, 9, 65_400), (210, 9, 65_500), (420, 9, 64), (840, 9, 264)]);
        assert_eq!(t.steps(), Some(Steps { received: 3, sent: 400, ms: 840_000 }));
        assert_eq!((t.interval_ms(), t.expected(210_000)), (2100.0, 100.0));
    }

    #[test]
    fn a_restarted_sender_doesnt_spoil_the_rate() {
        let t = tally(&[(0, 9, 100), (20, 9, 110), (40, 9, 30_000), (60, 9, 30_010), (80, 9, 29_000)]);
        assert_eq!(t.steps(), Some(Steps { received: 2, sent: 20, ms: 40_000 }));
        assert_eq!(t.received, 5);
        // Shortest intervals all along are still possible.
        assert!(tally(&[(0, 9, 0), (1800, 9, 1000)]).steps().is_some());
    }

    #[test]
    fn places_keep_their_own_numbers() {
        let mut t = tally(&[(0, 9, 1)]);
        t.listened(1000);
        t.go("窓1");
        t.listened(5000);
        t.beacon(1_800_000_020_000, Beacon { value: 9, seq: 11 }, Some(-120));
        t.go("");
        t.listened(1000);
        let all: Vec<_> = t.places.iter().map(|p| (&p.name[..], p.ms, p.received, p.best_rssi)).collect();
        assert_eq!(all, [("", 2000, 1, Some(-130)), ("窓1", 5000, 1, Some(-120))]);
        assert_eq!((t.here, t.total_ms()), (0, 7000));
    }
}

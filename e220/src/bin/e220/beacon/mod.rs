//! `beacon`: 4 bits, one way, over a link where hardly any packet arrives
//! (exp/15). One side sends all day, the other listens.

mod listen;
mod send;
mod tally;

use crate::{Args, Result};

/// Seconds from one packet to the next, on average. The receiver has to know
/// it to tell a restarted sender from lost packets.
const EVERY: f64 = 2.0;
/// The interval varies by up to this share, so that two senders with the same
/// rhythm don't keep running into each other.
const JITTER: f64 = 0.1;

pub fn run(args: &mut Args) -> Result<()> {
    let what = if args.ports.is_empty() { String::new() } else { args.ports.remove(0) };
    match what.as_str() {
        "send" => send::run(args),
        "listen" => listen::run(args),
        _ => Err("beacon send PORT ..., or beacon listen PORT...".into()),
    }
}

/// `--every`, in ms.
fn every(args: &mut Args) -> Result<u64> {
    let seconds = args.value("every", |v| v.parse().ok().filter(|s| (1.0..=3600.0).contains(s)))?;
    Ok((seconds.unwrap_or(EVERY) * 1000.0) as u64)
}

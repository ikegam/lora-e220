//! `net`: IP between a network interface and the radio, pings and beacons below
//! IP (`l2`), less traffic than the computer asks for (`shape`), and the radio for one other program.

mod l2;
mod shape;

use std::collections::VecDeque;
use std::os::fd::AsRawFd;

use e220::ip::{self, Assembler, Filter, Piece, Repeats};
use e220::linux::{wait_any, Pty, SerialPort, Tun};
use e220::protocol::{Kind, Packet, LEN};
use e220::{Config, Error, Event, Frame, MayLosePacket, Modem, Status, Target, BROADCAST, GAP_MS};

use l2::{Item, L2};
use shape::{Action, Shaper};

use crate::{catch_stop, clock, level, random, stopped, Args, Result};

/// Longest IP packet: three radio packets.
const PIECES: usize = 3;
/// Something heard that isn't IP may get an answer from its program: ours
/// within this time, or another station's (16 bytes at SF9 take 0.4 s).
const ANSWER_MS: u64 = 600;
/// The throughput test sends one long packet after the other.
const BENCH_MS: u64 = 4000;
/// Answers older than this come too late for the range test.
const RAW_AGE_MS: u64 = 1500;
const RAW_QUEUE: usize = 8;
/// Asking the modem for its status can cost a packet, so not while IP is used.
const IP_IDLE_MS: u64 = 10_000;

/// The modem as other programs see it, for all that isn't IP: they write
/// address, channel and data, and read frames as in Strict Mode.
struct RawPort {
    pty: Pty,
    /// When it was written, to whom, and what.
    out: VecDeque<(u64, u16, u8, Vec<u8>)>,
    /// First register and count of a question for the status.
    question: Option<(u8, u8)>,
}

impl RawPort {
    fn open(path: &str) -> Result<Self> {
        let pty = Pty::open(path).map_err(|e| format!("{path}: {e}"))?;
        Ok(Self { pty, out: VecDeque::new(), question: None })
    }

    /// Like the modem, this takes what comes in one piece for one packet.
    fn take(&mut self, now: u64, max: usize) -> Result<()> {
        let mut buf = [0; 1024];
        while let Some(n) = self.pty.read(&mut buf)? {
            match buf[..n] {
                [] => break,
                [0xFF, 0xFF, 0xC1, register @ 0xA0..=0xA4, count] if (1..=0xA5 - register).contains(&count) => {
                    self.question = Some((register, count));
                }
                // The driver has cleared the flags itself.
                [0xFF, 0xFF, 0xF0, register] => self.frame(&[0xFF, 0xFF, 0xF0, register, 0]),
                [0xFF, 0xFF, 0xC1 | 0xF0, ..] => println!("raw: unknown command"),
                [hi, lo, channel, ref data @ ..] if (1..=max).contains(&data.len()) && self.out.len() < RAW_QUEUE => {
                    self.out.push_back((now, u16::from_be_bytes([hi, lo]), channel, data.to_vec()));
                }
                _ => println!("raw: ignored {n} bytes"),
            }
        }
        Ok(())
    }

    fn frame(&mut self, body: &[u8]) {
        let mut b = vec![body.len() as u8 + 1];
        b.extend(body);
        b.push(b.iter().fold(0, |x, y| x ^ y));
        self.pty.write(&b);
    }

    fn received(&mut self, to: u16, data: &[u8], rssi: Option<i16>) {
        let rssi = [rssi.map_or(0, e220::rssi_byte)];
        self.frame(&[&to.to_be_bytes(), data, &rssi].concat());
    }

    /// Answers a question for the status registers, as the modem would.
    fn status(&mut self, s: Status) {
        if let (Some((register, count)), Some([a0, a1, a2])) = (self.question.take(), s.strict) {
            let all = [a0, a1, a2, e220::rssi_byte(s.ambient_rssi), s.last_rssi.map_or(0, e220::rssi_byte)];
            let from = register as usize - 0xA0;
            self.frame(&[&[0xFF, 0xFF, 0xC1, register, count], &all[from..from + count as usize]].concat());
        }
    }
}

/// Carries IP packets between a network interface and the radio, until stopped.
pub fn run(port: &str, args: &mut Args) -> Result<()> {
    let me: u8 = args.needed("address")?;
    if matches!(me, 0 | 255) {
        return Err("--address must be 1 to 254".into());
    }
    let [a, b, c] = args.network()?.unwrap_or([10, 220, 0]);
    let name = args.text("name").unwrap_or("lora0".into());
    let list = |v: &str| v.split(',').map(|n| n.parse().ok()).collect::<Option<Vec<u16>>>();
    let filter = Filter { net: [a, b, c], me, ports: args.value("ports", list)?.unwrap_or(vec![5000, 5683]) };
    let raw = args.text("raw");
    let socket = args.text("l2");
    let verbose = args.switch("verbose")?.unwrap_or(false);
    let mut config = Config::range_test(me as u16);
    args.radio(&mut config)?;
    args.finish()?;
    if raw.is_some() && config.strict.is_none() {
        return Err("--raw needs Strict Mode".into());
    }

    let max = config.max_payload(config.channel);
    let mtu = PIECES * (max - ip::OVERHEAD);
    let mut modem = Modem::new(SerialPort::open(port, config.baud)?, config)?;
    let mut tun = Tun::open(&name)
        .map_err(|e| format!("{name}: {e} (does it exist, and is it yours? See exp/13-ip-over-lora.md)"))?;
    let mut raw = raw.map(|path| RawPort::open(&path)).transpose()?;
    let mut l2 = socket.map(|path| L2::new(me, Some(path))).transpose()?;
    println!("{name}: {a}.{b}.{c}.{me}, packets up to {mtu} bytes, ports {:?}", filter.ports);

    let mut fds = vec![modem.transport().as_raw_fd()];
    fds.extend(raw.as_ref().map(|r| r.pty.as_raw_fd()));
    fds.push(tun.as_raw_fd());
    // A packet that has begun should arrive without us talking over it.
    let hold = config.rate.airtime_us(max) as u64 / 1000 + 200;
    // After a packet, time for a short answer: we can't hear one begin.
    let turn = config.rate.airtime_us(90) as u64 / 1000 + 250;
    let mut repeats = Repeats::new(3 * hold);
    let now = clock();
    let (mut assembler, mut pieces, mut id) = (Assembler::default(), VecDeque::new(), random() as u8);
    // `send_at` is for IP only: the answers of other programs can't wait.
    let (mut send_at, mut raw_at, mut busy_until, mut ip_idle_at) = (0, 0, 0, 0);
    let mut buf = [0; 2048];
    let mut shaper = Shaper::new(random() as u16);
    // The beacon and the ping whose fate the modem is telling, and when to try
    // again to send for `l2`.
    let (mut beacon, mut asked, mut l2_at) = (None::<u32>, None::<u32>, 0);
    // The modem didn't tell its status: send the next beacon without.
    let mut silent = false;
    // To remove the link to the pseudo terminal, whose number someone else
    // will get.
    catch_stop();
    while !stopped() {
        let t = now();
        while let Some(e) = modem.poll(t)? {
            if verbose {
                println!("{t:7} {e:02x?}");
            }
            if let Some(l2) = &mut l2 {
                let busy = match &e {
                    Event::Status(s) => s.carrier_sense_timeout() == Some(true),
                    _ => false,
                };
                match &e {
                    Event::Received { .. } => {}
                    _ if beacon.is_some() => {
                        let event = match e {
                            Event::Sent => "sent",
                            Event::ChannelBusy => "busy",
                            Event::NoStatus => "unknown",
                            _ => "refused",
                        };
                        l2.result(beacon.take().unwrap_or(0), event, t);
                    }
                    _ if asked.is_some() => l2.no_answer(asked.take().unwrap_or(0), busy),
                    Event::NoStatus => silent = true,
                    _ => {}
                }
            }
            if let (Some(l2), Event::Received { item, .. }) = (&mut l2, &e) {
                l2.heard(item, t);
            }
            if let (Some(l2), Event::Status(s)) = (&mut l2, &e) {
                l2.noise(s.ambient_rssi);
            }
            let p = match (e, &mut raw) {
                (Event::Received { item: Frame::Packet(p), .. }, _) => p,
                (Event::Status(s), Some(raw)) => {
                    raw.status(s);
                    continue;
                }
                _ => continue,
            };
            busy_until = t + 100;
            let whole = ip::lengthen(&p.data, filter.net, me).filter(|_| p.to != Some(BROADCAST));
            match whole.map_or_else(|| assembler.feed(&p.data), |(from, packet)| Piece::Done { from, packet }) {
                Piece::More => {
                    send_at = t + hold;
                    ip_idle_at = t + IP_IDLE_MS;
                }
                Piece::Done { from, packet } => {
                    // The other side may be about to send, too.
                    send_at = t + GAP_MS;
                    ip_idle_at = t + IP_IDLE_MS;
                    let pass = filter.incoming(from, &packet);
                    println!(
                        "{} {} bytes, {}",
                        if pass { format!("<- {from}") } else { "dropped".into() },
                        packet.len(),
                        level(p.rssi)
                    );
                    if pass {
                        shaper.incoming(t, from, &packet);
                        tun.write(&packet)?;
                    }
                }
                Piece::Useless => {}
                Piece::Other => {
                    let quiet = if p.data.starts_with(b"LB") { BENCH_MS } else { ANSWER_MS };
                    send_at = send_at.max(t + quiet);
                    let packet = Packet::decode(&p.data).filter(|_| p.data.len() == LEN);
                    if let (Some(l2), Some(packet)) = (&mut l2, packet) {
                        l2.received(&packet, p.rssi, t);
                        match packet.kind {
                            Kind::Ping if packet.to == me => shaper.pinged(&packet),
                            Kind::Pong if packet.to == me => shaper.pong(&packet),
                            _ => {}
                        }
                    }
                    if let Some(raw) = &mut raw {
                        raw.received(p.to.unwrap_or(BROADCAST), &p.data, p.rssi);
                    }
                }
            }
        }

        if let Some(l2) = &mut l2 {
            l2.serve(t);
            if let Some(id) = l2.unanswered(t) {
                // Without asking the modem, it counts as no answer.
                if asked.is_none() && t >= ip_idle_at && modem.ask_status(t, MayLosePacket).is_ok() {
                    asked = Some(id);
                } else {
                    l2.no_answer(id, false);
                }
            }
            if l2.wants_noise(t) {
                match modem.ask_status(t, MayLosePacket) {
                    Err(Error::Transport(e)) => return Err(e.into()),
                    Err(Error::Busy { until_ms }) => l2_at = until_ms.max(t + 1),
                    _ => l2.noise_asked(t),
                }
            }
            shaper.tick(t);
            let probe = || {
                let (to, seq) = shaper.ping().filter(|_| pieces.is_empty() && t >= send_at)?;
                Some((Item::Probe(to), to as u16, l2.ping(to, seq)))
            };
            let next = l2.urgent(t).or_else(probe).or_else(|| l2.beacon(t).filter(|_| pieces.is_empty()));
            if let Some((item, address, data)) = next {
                let target = Target::Address { address, channel: config.channel };
                let result = match item {
                    Item::Pong | Item::Ping(_) | Item::Probe(_) => modem.send(t, target, &data),
                    Item::Beacon(_) if t < send_at => Err(Error::Busy { until_ms: send_at }),
                    Item::Beacon(_) if silent || config.strict.is_none() => modem.send(t, target, &data),
                    // Nobody will answer, so only the modem can tell.
                    Item::Beacon(_) => modem.send_checked(t, target, &data, MayLosePacket),
                };
                match result {
                    Ok(us) => {
                        l2.sent(item, t);
                        if let Item::Probe(to) = item {
                            shaper.ping_sent(to, t);
                        }
                        if let Item::Beacon(id) = item {
                            if silent || config.strict.is_none() {
                                l2.result(id, "unknown", t);
                            } else {
                                beacon = Some(id);
                            }
                            silent = false;
                        }
                        let answer = if matches!(item, Item::Ping(_) | Item::Probe(_)) { turn } else { 100 };
                        send_at = send_at.max(t + us as u64 / 1000 + answer);
                        continue;
                    }
                    Err(Error::Busy { until_ms }) => l2_at = until_ms.max(t + 1),
                    Err(Error::FlagsUnknown) => {
                        // An error means busy; then again.
                        let _ = modem.ask_status(t, MayLosePacket);
                        l2_at = t + 20;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }

        if let Some(raw) = &mut raw {
            raw.take(t, max)?;
            if l2.as_ref().is_some_and(L2::listening) {
                raw.out.clear();
            }
            while raw.out.front().is_some_and(|p| t > p.0 + RAW_AGE_MS) {
                raw.out.pop_front();
                println!("raw: too late for a packet");
            }
            if let Some((_, address, channel, data)) = raw.out.front() {
                match modem.send(t, Target::Address { address: *address, channel: *channel }, data) {
                    Ok(us) => {
                        // Nothing answers a pong or an acknowledgement.
                        let answer = if data.len() == LEN { 100 } else { turn };
                        let quiet = if data.starts_with(b"LB") { BENCH_MS } else { us as u64 / 1000 + answer };
                        send_at = send_at.max(t + quiet);
                        raw.out.pop_front();
                        continue;
                    }
                    Err(Error::Busy { until_ms }) => raw_at = until_ms.max(t + 1),
                    Err(Error::Transport(e)) => return Err(e.into()),
                    Err(e) => {
                        println!("raw: {e}");
                        raw.out.pop_front();
                        continue;
                    }
                }
            } else if raw.question.is_some() {
                // Without an answer, the program just doesn't know.
                if t < ip_idle_at || !pieces.is_empty() || modem.ask_status(t, MayLosePacket).is_err() {
                    raw.question = None;
                }
            }
        }

        // One at a time: what waits stays in the interface's short queue.
        while pieces.is_empty() {
            let action = match shaper.next() {
                Some(action) => action,
                None => {
                    let Some(n) = tun.read(&mut buf)? else { break };
                    let packet = &buf[..n];
                    let Some(to) = filter.outgoing(packet) else {
                        // Better than to let the program wait for nothing.
                        if let Some(answer) = ip::unreachable(packet, true) {
                            tun.write(&answer)?;
                        }
                        continue;
                    };
                    if l2.as_ref().is_some_and(L2::listening) {
                        if let Some(answer) = ip::unreachable(packet, false) {
                            tun.write(&answer)?;
                        }
                        continue;
                    }
                    if repeats.check(t, packet) {
                        continue;
                    }
                    if l2.is_none() {
                        Action::Send(to, packet.to_vec())
                    } else if let Some(action) = shaper.outgoing(t, to, packet.to_vec()) {
                        action
                    } else {
                        continue;
                    }
                }
            };
            let (to, packet) = match action {
                Action::Answer(packet) => {
                    println!("answered here, {} bytes", packet.len());
                    tun.write(&packet)?;
                    continue;
                }
                Action::Send(to, packet) => (to, packet),
            };
            id = id.wrapping_add(1);
            match shape::pieces(&packet, me, id, max, shaper.knows_short(to)) {
                Some(p) => {
                    let air: usize = p.iter().map(Vec::len).sum();
                    println!("-> {to} {} bytes, {air} in {} on air", packet.len(), p.len());
                    pieces.extend(p.into_iter().map(|p| (to, p)));
                }
                None => println!("too long: {} bytes", packet.len()),
            }
        }
        let raw_waits = raw.as_ref().is_some_and(|r| !r.out.is_empty());
        if let Some((to, piece)) = pieces.front().filter(|_| t >= send_at && !raw_waits) {
            let target = Target::Address { address: *to as u16, channel: config.channel };
            match modem.send(t, target, piece) {
                Ok(us) => {
                    if verbose {
                        println!("{t:7} sent {} bytes, {} ms on air", piece.len(), us / 1000);
                    }
                    ip_idle_at = t + IP_IDLE_MS;
                    pieces.pop_front();
                    if pieces.is_empty() {
                        send_at = t + us as u64 / 1000 + turn + random() as u64 % 200;
                    }
                    continue;
                }
                Err(Error::Busy { until_ms }) => send_at = until_ms.max(t + 1),
                Err(e) => return Err(e.into()),
            }
        }

        // While something comes in, short enough to notice the pause after it.
        let receiving = if t < busy_until { 20 } else { 1000 };
        let probe = shaper.wake().map(|w| if shaper.ping().is_some() { w.max(send_at) } else { w });
        let wake = l2.as_ref().and_then(L2::wake).into_iter().chain(probe).min();
        let wake = wake.map_or(u64::MAX, |w| w.max(l2_at));
        let receiving = receiving.min(wake.saturating_sub(t).max(1) as u32);
        let mut fds = fds.clone();
        fds.splice(0..0, l2.iter().flat_map(L2::fds));
        let until = match (raw_waits, pieces.is_empty()) {
            (true, _) => raw_at,
            (false, false) => send_at,
            (false, true) => {
                wait_any(&fds, receiving);
                continue;
            }
        };
        // What the computer wants to send waits meanwhile.
        wait_any(&fds[..fds.len() - 1], (until.saturating_sub(t) as u32).clamp(1, receiving));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn other_programs_see_a_modem() {
        let path = std::env::temp_dir().join(format!("e220-raw-{}", std::process::id()));
        let path = path.to_str().unwrap();
        // A link left behind is replaced, a file is not.
        std::os::unix::fs::symlink("/nowhere", path).unwrap();
        let mut raw = RawPort::open(path).unwrap();
        let mut program = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
        let mut buf = [0; 64];

        raw.received(0xFFFF, b"abc", Some(-42));
        let n = program.read(&mut buf).unwrap();
        assert_eq!(buf[..n - 1], [7, 0xFF, 0xFF, b'a', b'b', b'c', 0xD6]);
        assert_eq!(buf[..n].iter().fold(0, |x, y| x ^ y), 0);

        // All byte values pass, including the terminal's special ones.
        let data: Vec<u8> = (0..190).collect();
        program.write_all(&[&[0, 3, 0], &data[..]].concat()).unwrap();
        raw.take(5, 197).unwrap();
        assert_eq!(raw.out.pop_front(), Some((5, 3, 0, data)));
        for ignored in [&[0, 3, 0][..], &[1; 201], &[0xFF, 0xFF, 0xC1, 0xA3, 3], &[0xFF, 0xFF, 0xC1, 0, 6]] {
            program.write_all(ignored).unwrap();
            raw.take(5, 197).unwrap();
            assert!(raw.out.is_empty() && raw.question.is_none());
        }
        program.write_all(&[0xFF, 0xFF, 0xC1, 0xA1, 1]).unwrap();
        raw.take(5, 197).unwrap();
        assert_eq!(raw.question, Some((0xA1, 1)));
        let status = Status { ambient_rssi: -110, last_rssi: Some(-57), strict: Some([1, 4, 9]) };
        raw.status(status);
        let n = program.read(&mut buf).unwrap();
        assert_eq!(buf[..n - 1], [7, 0xFF, 0xFF, 0xC1, 0xA1, 1, 4]);
        program.write_all(&[0xFF, 0xFF, 0xC1, 0xA0, 5]).unwrap();
        raw.take(5, 197).unwrap();
        raw.status(status);
        let n = program.read(&mut buf).unwrap();
        assert_eq!(buf[..n - 1], [11, 0xFF, 0xFF, 0xC1, 0xA0, 5, 1, 4, 9, 146, 199]);
        program.write_all(&[0xFF, 0xFF, 0xF0, 0xA1]).unwrap();
        raw.take(5, 197).unwrap();
        let n = program.read(&mut buf).unwrap();
        assert_eq!(buf[..n - 1], [6, 0xFF, 0xFF, 0xF0, 0xA1, 0]);

        // It outlives the program, and doesn't block when nobody reads.
        drop(program);
        raw.take(5, 197).unwrap();
        for _ in 0..200 {
            raw.received(1, &[7; 190], None);
        }
        drop(raw);
        assert!(std::fs::symlink_metadata(path).is_err());
        std::fs::write(path, "mine").unwrap();
        assert!(RawPort::open(path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}

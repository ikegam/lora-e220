//! `net`: IP between a network interface and the radio, pings and beacons below
//! IP (`l2`), less traffic than the computer asks for (`shape`), and the answers
//! of the throughput test (`bench`).

mod bench;
mod l2;
mod shape;

use std::collections::VecDeque;
use std::net::Ipv6Addr;
use std::os::fd::AsRawFd;

use e220::ip::{self, Assembler, Filter, Piece, Repeats};
use e220::linux::{wait_any, SerialPort, Tun};
use e220::protocol::{EVERYONE, EVERYONE_MS, Kind, LEN, Packet, Text};
use e220::sixlowpan;
use e220::{Config, Error, Event, Frame, MayLosePacket, Modem, Target, BROADCAST, GAP_MS};

use bench::Bench;
use l2::{Item, L2};
use shape::{Action, Shaper};

use crate::{catch_stop, clock, level, random, stopped, Args, Result};

/// Longest IP packet: three radio packets.
const PIECES: usize = 3;
/// Something heard that isn't IP may get an answer: ours within this time, or
/// another station's (16 bytes at SF9 take 0.4 s).
const ANSWER_MS: u64 = 600;
/// The throughput test sends one long packet after the other.
const BENCH_MS: u64 = 4000;
/// Pause after each of its packets.
const BENCH_MARGIN_MS: u64 = 150;
/// Asking the modem for its status can cost a packet, so not while IP is used.
const IP_IDLE_MS: u64 = 10_000;
/// Of the four who take turns: pings for clients, our own, beacons, IP.
const IP_TURN: u8 = 3;

/// Whether a station can have this number, and isn't us.
fn is_other(from: u8, me: u8) -> bool {
    !matches!(from, 0 | 255) && from != me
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
    let socket = args.text("l2");
    let verbose = args.switch("verbose")?.unwrap_or(false);
    let mut config = Config::range_test(me as u16);
    args.radio(&mut config)?;
    args.finish()?;

    let max = config.max_payload(config.channel);
    let mtu = PIECES * (max - ip::OVERHEAD);
    let mut modem = Modem::new(SerialPort::open(port, config.baud)?, config)?;
    let mut tun = Tun::open(&name)
        .map_err(|e| format!("{name}: {e} (does it exist, and is it yours? See exp/2026-12/13-ip-over-lora.md)"))?;
    let mut l2 = socket.map(|path| L2::new(me, Some(path))).transpose()?;
    println!("{name}: {a}.{b}.{c}.{me} (packets up to {mtu} bytes) and {}, ports {:?}", Ipv6Addr::from(sixlowpan::address(me)), filter.ports);

    let mut fds = vec![modem.transport().as_raw_fd()];
    fds.push(tun.as_raw_fd());
    // A packet that has begun should arrive without us talking over it.
    let hold = config.rate.airtime_us(max) as u64 / 1000 + 200;
    // After a packet, time for a short answer: we can't hear one begin.
    let turn = config.rate.airtime_us(90) as u64 / 1000 + 250;
    let mut repeats = Repeats::new(3 * hold);
    let now = clock();
    let (mut assembler, mut pieces, mut id) = (Assembler::default(), VecDeque::new(), random() as u16);
    let mut six = sixlowpan::Assembler::default();
    // `send_at` is for IP and beacons only: the other answers can't wait.
    let (mut send_at, mut bench_at, mut busy_until, mut ip_idle_at) = (0, 0, 0, 0);
    // Whether the packet in `pieces` is partly out, and who sent last.
    let (mut begun, mut last_turn) = (false, IP_TURN);
    // Whom we pinged, and the `send_at` that waits for the answer.
    let mut ping_wait = None::<(u8, u64)>;
    // Who sent the last ping, for a test that doesn't say who asks.
    let (mut bench, mut last_ping) = (Bench::new(me), None);
    let mut buf = [0; 2048];
    let mut shaper = Shaper::new(random() as u16);
    // The beacon and the ping whose fate the modem is telling, and when to try
    // again to send for `l2`.
    let (mut beacon, mut asked, mut l2_at) = (None::<u32>, None::<u32>, 0);
    // The modem didn't tell its status: send the next beacon without.
    let mut silent = false;
    // To remove the socket.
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
            let Event::Received { item: Frame::Packet(p), .. } = e else { continue };
            busy_until = t + 100;
            let whole = ip::lengthen(&p.data, filter.net, me).filter(|_| p.to != Some(BROADCAST));
            let piece = match whole {
                Some((from, packet)) => Piece::Done { from, packet },
                // The addresses that were left out are only right for us.
                None if p.to != Some(BROADCAST) && sixlowpan::sender(&p.data).is_some() => six.feed(&p.data, me),
                None => assembler.feed(&p.data),
            };
            match piece {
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
                    let packet = Packet::decode(&p.data).filter(|_| p.data.len() == LEN);
                    if packet.is_some_and(|p| p.from == me) {
                        println!("another station has our number, {me}");
                    }
                    let packet = packet.filter(|p| is_other(p.from, me));
                    let answered = packet.as_ref().is_some_and(|a| {
                        a.kind == Kind::Pong && a.to == me && ping_wait == Some((a.from, send_at))
                    });
                    if answered {
                        // What the wait was for is here, and nobody answers a pong.
                        ping_wait = None;
                        send_at = t + GAP_MS;
                    } else {
                        send_at = send_at.max(t + quiet);
                    }
                    if let (Some(l2), Some(packet)) = (&mut l2, packet) {
                        l2.received(&packet, p.rssi, t);
                        match packet.kind {
                            Kind::Ping if packet.to == me => {
                                shaper.pinged(&packet);
                                last_ping = Some(packet.from);
                                if bench.peer() == last_ping {
                                    // Back to normal.
                                    bench.stop().iter().for_each(|r| l2.bench(r));
                                }
                            }
                            Kind::Ping if packet.to == EVERYONE => shaper.pinged(&packet),
                            Kind::Pong if packet.to == me => shaper.pong(&packet),
                            _ => {}
                        }
                    }
                    if let (Some(l2), Some(text)) = (&mut l2, Text::decode(&p.data).filter(|t| is_other(t.from, me))) {
                        l2.text(&text, p.rssi, t);
                    }
                    if bench.receive(&p.data, p.rssi, t, last_ping) {
                        if let (Some(run), Some(l2)) = (bench.replaced(), &mut l2) {
                            l2.bench(&run);
                        }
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
            if l2.listening() {
                shaper.silence();
                pieces.clear();
                begun = false;
            }
            let probe = || {
                let (to, seq) = shaper.ping()?;
                let address = if to == EVERYONE { BROADCAST } else { to as u16 };
                Some((Item::Probe(to), address, l2.ping(to, seq)))
            };
            // Whoever had the last turn is the last to get the next one, so that
            // nobody waits for ever. A packet that has begun goes on first.
            let mut next = l2.answer(t);
            for turn in (1..=4).map(|i| (last_turn + i) % 4).filter(|_| !begun && t >= send_at) {
                if next.is_some() || turn == IP_TURN && !pieces.is_empty() {
                    break;
                }
                next = match turn {
                    0 => l2.client_ping(t),
                    1 => probe(),
                    2 => l2.beacon(t),
                    _ => None,
                };
            }
            if let Some((item, address, data)) = next {
                let target = Target::Address { address, channel: config.channel };
                let result = match item {
                    Item::Pong | Item::Ping(_) | Item::Probe(_) => modem.send(t, target, &data),
                    Item::Beacon(_) if silent || config.strict.is_none() => modem.send(t, target, &data),
                    // Nobody will answer, so only the modem can tell.
                    Item::Beacon(_) => modem.send_checked(t, target, &data, MayLosePacket),
                };
                match result {
                    Ok(us) => {
                        l2.sent(item, t);
                        last_turn = match item {
                            Item::Pong => last_turn,
                            Item::Ping(_) => 0,
                            Item::Probe(_) => 1,
                            Item::Beacon(_) => 2,
                        };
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
                        let answer = match item {
                            Item::Probe(EVERYONE) => EVERYONE_MS,
                            Item::Ping(_) | Item::Probe(_) => turn,
                            _ => 100,
                        };
                        let until = t + us as u64 / 1000 + answer;
                        // Only if nothing else asks for a longer wait.
                        ping_wait = match item {
                            Item::Ping(_) | Item::Probe(_) if until >= send_at && address != BROADCAST => {
                                Some((address as u8, until))
                            }
                            _ => None,
                        };
                        send_at = send_at.max(until);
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

        let quiet = l2.as_ref().is_some_and(L2::listening);
        if let Some((to, data)) = bench.next().filter(|_| !quiet) {
            match modem.send(t, Target::Address { address: to as u16, channel: config.channel }, data) {
                Ok(us) => {
                    bench.sent(t + us as u64 / 1000 + BENCH_MARGIN_MS);
                    send_at = send_at.max(t + BENCH_MS);
                    continue;
                }
                Err(Error::Busy { until_ms }) => bench_at = until_ms.max(t + 1),
                Err(e) => return Err(e.into()),
            }
        }
        if let (Some(run), Some(l2)) = (bench.finished(t), &mut l2) {
            l2.bench(&run);
        }

        // One at a time: what waits stays in the interface's short queue.
        while pieces.is_empty() {
            let action = match shaper.next() {
                Some(action) => action,
                None => {
                    let Some(n) = tun.read(&mut buf)? else { break };
                    sixlowpan::clear_flow_label(&mut buf[..n]);
                    let packet = &buf[..n];
                    if l2.is_some() && !quiet && sixlowpan::is_ping_to_all(packet) {
                        shaper.ping_all(packet.to_vec());
                        // Goes out below, not as a packet.
                        break;
                    }
                    let Some(to) = filter.outgoing(packet) else {
                        // Better than to let the program wait for nothing.
                        if let Some(answer) = ip::unreachable(packet, true) {
                            tun.write(&answer)?;
                        }
                        continue;
                    };
                    if quiet {
                        if let Some(answer) = ip::unreachable(packet, false) {
                            tun.write(&answer)?;
                        }
                        continue;
                    }
                    if let Some(answer) = sixlowpan::too_big(packet) {
                        // Only TCP can do something about it.
                        let tcp = packet[6] == sixlowpan::TCP;
                        if let Some(answer) = if tcp { Some(answer) } else { ip::unreachable(packet, true) } {
                            tun.write(&answer)?;
                        }
                        continue;
                    }
                    if repeats.check(t, packet) {
                        continue;
                    }
                    // For something behind the station, it can't speak itself.
                    if l2.is_none() || !ip::is_direct(packet, me) {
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
            // Without the socket nobody asks what the others know: then it is up
            // to the user.
            if ip::is_ipv6(&packet) && l2.is_some() && !shaper.knows_six(to) {
                if let Some(answer) = ip::unreachable(&packet, false) {
                    tun.write(&answer)?;
                }
                continue;
            }
            id = id.wrapping_add(1);
            match shape::pieces(&packet, me, to, id, max, shaper.knows_short(to)) {
                Some(p) => {
                    let air: usize = p.iter().map(Vec::len).sum();
                    println!("-> {to} {} bytes, {air} in {} on air", packet.len(), p.len());
                    pieces.extend(p.into_iter().map(|p| (to, p)));
                }
                None => println!("too long: {} bytes", packet.len()),
            }
        }
        let bench_waits = !quiet && bench.next().is_some();
        if let Some((to, piece)) = pieces.front().filter(|_| t >= send_at && !bench_waits) {
            let target = Target::Address { address: *to as u16, channel: config.channel };
            match modem.send(t, target, piece) {
                Ok(us) => {
                    if verbose {
                        println!("{t:7} sent {} bytes, {} ms on air", piece.len(), us / 1000);
                    }
                    ip_idle_at = t + IP_IDLE_MS;
                    pieces.pop_front();
                    (begun, last_turn) = (!pieces.is_empty(), IP_TURN);
                    if !begun {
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
        let due = l2.as_ref().and_then(L2::next_due).map(|w| w.max(send_at));
        let wake = l2.as_ref().and_then(L2::wake).into_iter().chain(probe).chain(due).min();
        let wake = wake.map_or(u64::MAX, |w| w.max(l2_at));
        let receiving = receiving.min(wake.saturating_sub(t).max(1) as u32);
        let mut fds = fds.clone();
        fds.splice(0..0, l2.iter().flat_map(L2::fds));
        let until = match (bench_waits, pieces.is_empty()) {
            (true, _) => bench_at,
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

//! `listen`: shows and logs what one or several dongles receive. Sends nothing.

use std::time::Duration;

use e220::linux::SerialPort;
use e220::protocol::{Decoder, Kind, Rx};
use e220::{Config, Event, Modem};

use crate::logs::{field, unix_ms, Local, Logs};
use crate::{clock, describe, Args, Result};

const HEADER: &str = "unix_ms,port,kind,from,to,seq,rssi_dbm\n";
const RETRY: Duration = Duration::from_secs(2);

pub fn run(args: &mut Args) -> Result<()> {
    let seconds: Option<u64> = args.number("seconds")?;
    let logs = Logs::from_args(args)?;
    let mut config = Config::range_test(0);
    args.radio(&mut config)?;
    args.finish()?;
    config.check()?;
    if args.ports.is_empty() {
        return Err("PORT is missing".into());
    }
    match &logs {
        Some(logs) => println!("logging to {}", logs.0.display()),
        None => println!("not logging: no --logs, and no folder ./logs"),
    }
    let now = clock();
    let until = seconds.map_or(u64::MAX, |s| s.saturating_mul(1000));
    std::thread::scope(|s| {
        for port in &args.ports {
            let logs = logs.as_ref();
            s.spawn(move || loop {
                match listen(port, config, logs, now, until) {
                    Ok(()) => return,
                    Err(e) => println!("{port}: {e}; trying again every 2 s"),
                }
                // Says so once, not every time.
                while now() < until {
                    std::thread::sleep(RETRY);
                    if SerialPort::open(port, config.baud).is_ok() {
                        break;
                    }
                }
            });
        }
    });
    Ok(())
}

fn listen(port: &str, config: Config, logs: Option<&Logs>, now: impl Fn() -> u64, until: u64) -> Result<()> {
    let mut modem = Modem::with_framer(SerialPort::open(port, config.baud)?, config, Decoder::new(&config))?;
    println!("{port}: listening");
    let name = port.rsplit('/').next().unwrap_or(port);
    loop {
        let t = now();
        while let Some(e) = modem.poll(t)? {
            let Event::Received { item, .. } = e else { continue };
            let ms = unix_ms();
            println!("{} {name} {}", Local::at((ms / 1000) as u32).time(), describe(&item));
            if let (Some(logs), Some(row)) = (logs, row(&item)) {
                if let Err(e) = logs.add("listen", "csv", HEADER, ms, &format!("{ms},{port},{row}")) {
                    eprintln!("not logged: {e}");
                }
            }
        }
        if t >= until {
            return Ok(());
        }
        // Short enough to notice the pause after a packet.
        modem.wait((until - t).min(20) as u32);
    }
}

fn row(item: &Rx) -> Option<String> {
    let (kind, from, to, seq, rssi) = match item {
        Rx::Packet(p, rssi) => {
            let kind = match p.kind {
                Kind::Ping => "ping",
                Kind::Pong => "pong",
                Kind::Ack => "text_ack",
            };
            (kind, p.from, p.to, p.seq, rssi)
        }
        Rx::Text(t, rssi) => ("text", t.from, t.to, t.seq, rssi),
        Rx::Raw(_) => return None,
    };
    Some(format!("{kind},{from},{to},{seq},{}", field(*rssi)))
}

//! `info` and `config`: the settings, in configuration mode.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use e220::linux::SerialPort;
use e220::{Baud, Config, Configurator, Module, WakeDelay};

use crate::logs::Local;
use crate::{catch_stop, clock, hex, stopped, unix, Args, Result};

type Setup = Configurator<SerialPort, Box<dyn FnMut() -> u64>>;

fn open(port: &str) -> Result<Setup> {
    Ok(Configurator::new(SerialPort::open(port, Baud::B9600)?, Box::new(clock())))
}

/// Every USB serial port there is.
fn all_ports() -> Vec<String> {
    let entries = std::fs::read_dir("/dev").into_iter().flatten().flatten();
    let names = entries.filter_map(|e| e.file_name().into_string().ok());
    let mut ports: Vec<_> = names.filter(|n| n.starts_with("ttyUSB")).map(|n| format!("/dev/{n}")).collect();
    ports.sort_by_key(|p| (p.len(), p.clone()));
    ports
}

/// Runs `f` for each of the ports given, also if one fails.
fn each_port(args: &mut Args, f: impl Fn(&str, &mut Args) -> Result<()>) -> Result<()> {
    let ports = if args.ports == ["all"] { all_ports() } else { args.ports.clone() };
    match &ports[..] {
        [] if args.ports.is_empty() => return Err("PORT is missing".into()),
        [] => return Err("there is no /dev/ttyUSB*".into()),
        [port] => return f(port, args),
        _ => {}
    }
    let mut failed = 0;
    for port in &ports {
        println!("== {port}");
        if let Err(e) = f(port, args) {
            println!("failed: {e}");
            failed += 1;
        }
    }
    if failed > 0 {
        return Err(format!("{failed} of {} failed", ports.len()).into());
    }
    Ok(())
}

pub fn info(args: &mut Args) -> Result<()> {
    args.finish()?;
    each_port(args, |port, _| show(&mut open(port)?))
}

/// Reads and shows everything.
fn show(setup: &mut Setup) -> Result<()> {
    show_module(&setup.read()?);
    match setup.read_tag() {
        Ok(tag) => println!("tag        {}", tag_text(&tag)),
        Err(e) => println!("tag        {e}"),
    }
    Ok(())
}

/// The name in a dongle, or the bytes if they are none.
fn tag_text(tag: &[u8; 16]) -> String {
    if [[0; 16], [0xFF; 16]].contains(tag) {
        return "none".into();
    }
    let end = tag.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    match std::str::from_utf8(&tag[..end]) {
        Ok(s) if !s.contains(char::is_control) => s.into(),
        _ => hex(tag),
    }
}

fn parse_tag(s: &str) -> Option<[u8; 16]> {
    let mut tag = [0; 16];
    tag.get_mut(..s.len())?.copy_from_slice(s.as_bytes());
    (!s.contains(char::is_control)).then_some(tag)
}

/// Four hex digits, so that none can be forgotten.
fn parse_key(s: &str) -> Option<u16> {
    let s = s.strip_prefix("0x").unwrap_or(s);
    (s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u16::from_str_radix(s, 16).ok())?
}

fn show_module(m: &Module) {
    println!("version    {:#04x}", m.version);
    println!("registers  {} | 09: {}", hex(&m.main), hex(&m.strict));
    match m.config() {
        Ok(c) => show_config(&c),
        Err(e) => println!("settings   not understood: {e}"),
    }
}

fn show_config(c: &Config) {
    let on = |b| if b { "on" } else { "off" };
    let bw = c.rate.bandwidth();
    println!("address    {}", c.address);
    println!("uart       {} baud", c.baud.bps());
    println!("rate       SF{} / {} kHz", c.rate.sf(), bw.khz());
    let mhz = bw.frequency_khz(c.channel) as f64 / 1000.0;
    let band = if c.is_upper_band(c.channel) { ", upper band: long pauses" } else { "" };
    println!("channel    {} ({mhz:.1} MHz{band})", c.channel);
    let max = c.max_payload(c.channel);
    println!("payload    up to {max} bytes, {:.0} ms on air", c.rate.airtime_us(max) as f64 / 1000.0);
    println!("power      {}", c.power.dbm().map_or("setting 0".into(), |p| format!("{p} dBm")));
    println!("rssi       byte {}, ambient {}", on(c.rssi_byte), on(c.ambient_rssi));
    println!("addressing {}", if c.fixed { "fixed" } else { "transparent" });
    println!("wor        {} ms", c.wor_period.ms());
    match &c.strict {
        Some(s) => {
            println!("strict     on, waits {} ms for a free channel", s.carrier_sense_ms());
            let received = format!("destination {}, size {}", on(s.destination), on(s.rx_size));
            println!("           {received}, rx-checksum {}, tx-checksum {}", on(s.rx_checksum), on(s.tx_checksum));
            let wait = match s.wake_delay {
                WakeDelay::None => 0,
                WakeDelay::Ms2 => 2,
                WakeDelay::Ms512 => 512,
                WakeDelay::Ms1024 => 1024,
            };
            println!("           aux-wait {wait} ms, low-voltage {}", on(!s.low_voltage_off));
        }
        None => println!("strict     off"),
    }
    if let Err(e) = c.check() {
        println!("warning    {e}");
    }
}

pub fn run(args: &mut Args) -> Result<()> {
    if args.ports == ["scan"] {
        return scan(args);
    }
    each_port(args, configure)
}

fn configure(port: &str, args: &mut Args) -> Result<()> {
    let dry = args.text("dry-run").is_some();
    let standard = args.text("standard").is_some();
    let key = args.value("key", parse_key)?;
    let tag = args.value("tag", parse_tag)?;
    // Finds mistakes in the options before the port is touched.
    let strict_off = args.options.get("strict").is_some_and(|v| v == "off");
    args.all_settings(&mut if strict_off { Config::new(0) } else { Config::range_test(0) })?;
    args.finish()?;
    if args.options.is_empty() {
        return show(&mut open(port)?);
    }
    let one_only = args.options.contains_key("address") || tag.is_some();
    if one_only && (args.ports.len() > 1 || args.ports == ["all"]) {
        return Err("--address and --tag are for one dongle".into());
    }

    let mut setup = open(port)?;
    println!("before:");
    let old = setup.read()?;
    show_module(&old);
    let mut new = match standard {
        true => Config::range_test(u16::from_be_bytes([old.main[0], old.main[1]])),
        false => old.config()?,
    };
    args.all_settings(&mut new)?;
    new.check()?;
    if dry {
        println!("would write:");
        show_config(&new);
        if let Some(tag) = &tag {
            println!("tag        {}", tag_text(tag));
        }
        if key.is_some() {
            println!("key        the given one");
        }
        return Ok(());
    }
    setup.write(&new)?;
    if let Some(tag) = &tag {
        setup.write_tag(tag)?;
    }
    if let Some(key) = key {
        setup.write_key(key)?;
    }
    println!("after:");
    show(&mut setup)?;
    if key.is_some() {
        println!("key        accepted; it can't be read back, so try whether the dongles hear each other");
    }
    Ok(())
}

/// USB position and device number: another one each time a dongle is plugged in.
fn attachment(port: &str) -> Option<(String, String)> {
    let name = Path::new(port).file_name()?;
    let mut dir = Path::new("/sys/class/tty").join(name).join("device").canonicalize().ok()?;
    while !dir.join("devnum").exists() {
        dir = dir.parent()?.to_path_buf();
    }
    let number = std::fs::read_to_string(dir.join("devnum")).ok()?;
    Some((dir.file_name()?.to_str()?.into(), number.trim().into()))
}

/// Shows and saves the settings of each dongle once, whenever it is plugged in.
fn scan(args: &mut Args) -> Result<()> {
    let save: Option<PathBuf> = args.text("save").map(Into::into);
    let seconds: u64 = args.number("seconds")?.unwrap_or(1800);
    args.finish()?;
    if let Some(dir) = save.as_ref().filter(|d| !d.is_dir()) {
        return Err(format!("{}: no such folder", dir.display()).into());
    }
    catch_stop();
    let now = clock();
    let mut seen = HashSet::new();
    println!("plug in dongles with both switches OFF; Ctrl-C to stop");
    while !stopped() {
        for port in all_ports() {
            let Some(usb) = attachment(&port).filter(|u| !seen.contains(u)) else { continue };
            // Not in configuration mode, or in use: later, perhaps.
            let Ok(mut setup) = open(&port) else { continue };
            let Ok(m) = setup.read() else { continue };
            let tag = setup.read_tag().map_or(String::new(), |t| hex(&t));
            seen.insert(usb.clone());
            println!("== {port}");
            show_module(&m);
            let Some(dir) = &save else { continue };
            // Nothing in here needs escaping.
            let json = format!(
                "{{\"order\": {}, \"usb\": [\"{}\", \"{}\"], \"port\": \"{port}\", \"registers\": \"{}\", \
                 \"version\": \"{:02x}\", \"strict\": \"{}\", \"tag\": \"{tag}\"}}\n",
                seen.len(),
                usb.0,
                usb.1,
                hex(&m.main),
                m.version,
                hex(&m.strict)
            );
            let time = Local::at(unix());
            let path = dir.join(format!("scan-{}-{}-{}.json", time.day(), time.compact(), seen.len()));
            std::fs::write(&path, json).map_err(|e| format!("{}: {e}", path.display()))?;
            println!("saved      {}", path.display());
        }
        if now() >= seconds.saturating_mul(1000) {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    println!("{} found", seen.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_keys() {
        for s in ["lager-1", "0123456789abcdef", "公園"] {
            assert_eq!(tag_text(&parse_tag(s).unwrap()), s);
        }
        assert_eq!((tag_text(&parse_tag("").unwrap()), tag_text(&[0xFF; 16])), ("none".into(), "none".into()));
        assert_eq!(tag_text(&[1; 16]), ["01"; 16].join(" "));
        assert_eq!([parse_tag("0123456789abcdefg"), parse_tag("a\x1b")], [None; 2]);
        assert_eq!(["12aB", "0x0001"].map(parse_key), [Some(0x12AB), Some(1)]);
        assert_eq!(["1", "12345", "+123", "wxyz"].map(parse_key), [None; 4]);
    }
}

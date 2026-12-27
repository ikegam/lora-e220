//! `loraping`: like arping. The program behind lora0 does the work; this only
//! asks it to, and shows what it says (`net::l2`).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

use crate::{beacon, level, Args, Result};

/// Where `net` takes requests.
pub fn socket(args: &mut Args) -> Result<String> {
    Ok(match args.text("l2") {
        Some(path) => path,
        None => format!("{}/lora0.l2", std::env::var("XDG_RUNTIME_DIR").map_err(|_| "XDG_RUNTIME_DIR is not set")?),
    })
}

pub fn run(args: &mut Args) -> Result<()> {
    let socket = socket(args)?;
    if let Some(value) = args.options.remove("beacon") {
        if !args.ports.is_empty() {
            return Err("--beacon goes to everyone, without a number".into());
        }
        args.options.extend([("value".into(), value), ("shared".into(), String::new())]);
        args.ports = vec![socket];
        return beacon::send::run(args);
    }
    if args.options.remove("listen").is_some() {
        if !args.ports.is_empty() {
            return Err("--listen hears everyone, without a number".into());
        }
        args.options.insert("shared".into(), String::new());
        args.ports = vec![socket];
        return beacon::listen::run(args);
    }
    let to: u8 = match &args.ports[..] {
        [to] => to.parse().ok().filter(|n| (1..=254).contains(n)).ok_or("N must be 1 to 254")?,
        _ => return Err("loraping N, loraping --beacon VALUE, or loraping --listen".into()),
    };
    let count = args.value("count", |v| v.parse().ok().filter(|&n: &u16| n > 0))?.unwrap_or(4);
    let every = args.value("every", |v| v.parse().ok().filter(|s| (1.0..=3600.0).contains(s)))?.unwrap_or(5.0);
    args.finish()?;

    let stream = UnixStream::connect(&socket).map_err(|e| format!("{socket}: {e} (is lora0 up?)"))?;
    writeln!(&stream, "ping {to} {count} {}", (every * 1000.0) as u32)?;
    let mut lines = BufReader::new(stream).lines();
    let mut answered = 0;
    for _ in 0..count {
        let line = lines.next().ok_or("lora0 went down")??;
        match line.split(' ').collect::<Vec<_>>()[..] {
            ["pong", n, ms, here, there] => {
                answered += 1;
                let dbm = |v: &str| level(v.parse().ok().filter(|&r| r != 0));
                println!("#{n} {ms} ms, here {}, there {}", dbm(here), dbm(there));
            }
            ["busy", n] => println!("#{n} not sent, the channel was busy"),
            ["lost", n] => println!("#{n} no answer"),
            _ => return Err(line.into()),
        }
    }
    println!("{answered} of {count} answered");
    if answered == 0 {
        return Err("no answer".into());
    }
    Ok(())
}

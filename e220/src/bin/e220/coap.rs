//! `coap`: one request to a station on lora0.

use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use e220::coap::{printable, request, Exchange, PORT};
use e220::protocol::TEXT_MAX;

use crate::{clock, random, Result, USAGE};

pub fn run(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (target, text) = match args[..] {
        ["get", target] => (target, None),
        ["post", target, text] => {
            let text = printable(text.as_bytes());
            (target, Some(text.ok_or(format!("文字は1〜{TEXT_MAX}バイト (日本語なら40字まで) です"))?))
        }
        _ => return Err(USAGE.into()),
    };
    let (host, path) = target.trim_start_matches("coap://").split_once('/').ok_or("HOST/status のように書きます")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let address = (host, PORT).to_socket_addrs().map_err(|e| format!("{host}: {e}"))?;
    let address = address.into_iter().min_by_key(SocketAddr::is_ipv6).ok_or("アドレスがありません")?;
    let socket = UdpSocket::bind(if address.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" })?;
    socket.connect(address)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;

    let mid = random() as u16;
    let mut exchange = Exchange::with_packet(request(path, text.as_deref(), mid), mid, random());
    let now = clock();
    let mut buf = [0; 1500];
    while !exchange.dead(now()) {
        let result = if exchange.due(now()) {
            exchange.sent(now());
            socket.send(exchange.packet()).map(|_| 0)
        } else {
            socket.recv(&mut buf)
        };
        let n = match result {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => 0,
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
                return Err(format!("{host} では、CoAPのプログラムが動いていません").into());
            }
            Err(e) => return Err(e.into()),
        };
        let Some(reply) = exchange.reply(&buf[..n]) else { continue };
        let code = reply.code.map_or("断られました".into(), |(class, detail)| format!("{class}.{detail:02}"));
        let body = String::from_utf8_lossy(&reply.payload).replace(char::is_control, " ");
        println!("{code} {body} ({:.2}秒、{}回目)", now() as f64 / 1000.0, exchange.tries());
        return match reply.code {
            Some((2, _)) => Ok(()),
            _ => Err("受け付けられませんでした".into()),
        };
    }
    Err("返事がありません".into())
}

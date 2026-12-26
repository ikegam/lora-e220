//! The examples in docs/protocol.md, read from the document itself.

use e220::protocol::{Decoder, Kind, Packet, Rx, Text};

/// Bytes of the example that starts with `name`, which may continue on
/// further lines, in the code blocks before the section with Ruby code.
fn example(name: &str) -> Vec<u8> {
    let doc = include_str!("../../docs/protocol.md");
    let mut lines = doc.lines().skip_while(|l| !(l.starts_with(name) && !l.contains('|')));
    let bytes = lines.find_map(|l| {
        let start = l.find("4c 52")?;
        l[start..].split_whitespace().map(|b| u8::from_str_radix(b, 16).ok()).collect::<Option<Vec<_>>>()
    });
    bytes.unwrap_or_else(|| panic!("no example for {name}"))
}

#[test]
fn examples_match_the_document() {
    let ping = Packet::ping(3, 1, 1, 0);
    let pong =
        Packet { kind: Kind::Pong, from: 1, to: 3, seq: 1, unix: 1_798_254_000, home_rssi: Some(-57), home_count: 7 };
    let ack = Packet { kind: Kind::Ack, seq: 0xABCD, home_count: 0, ..pong };
    let text = Text { from: 3, to: 1, seq: 0xABCD, text: "公園".into() };
    let examples = [
        ("PING ", ping.encode().to_vec(), Rx::Packet(ping, Some(-57))),
        ("PONG ", pong.encode().to_vec(), Rx::Packet(pong, Some(-57))),
        ("TEXT (", text.encode(), Rx::Text(text, Some(-57))),
        ("ACK  (", ack.encode().to_vec(), Rx::Packet(ack, Some(-57))),
    ];
    for (name, encoded, decoded) in examples {
        let mut bytes = example(name);
        assert_eq!(encoded, bytes, "{name}");
        bytes.push(0xC7);
        let mut got = Vec::new();
        Decoder::default().feed(&bytes, |rx| got.push(rx));
        assert_eq!(got, [decoded], "{name}");
    }
}

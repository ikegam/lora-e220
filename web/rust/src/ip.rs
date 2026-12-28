//! The little IPv4 that the page needs, since a browser has no IP stack for
//! this: packets of one datagram or ping, with pipeattach's 4 bytes in front.

pub const NET: [u8; 3] = [10, 220, 0];
pub const TO_ALL: u8 = 255;
const FRONT: [u8; 4] = [0, 0, 8, 0];
const ICMP: u8 = 1;
const UDP: u8 = 17;

#[derive(Debug, PartialEq, Eq)]
pub enum What<'a> {
    Udp { from_port: u16, port: u16, data: &'a [u8] },
    /// `body` is id, number and data.
    Echo { request: bool, body: &'a [u8] },
    Other(u8),
}

/// Who sent it, to whom, and what. None if it is damaged, not from our network,
/// or in pieces: those pipeattach puts together, if it made them.
pub fn read(frame: &[u8]) -> Option<(u8, u8, What<'_>)> {
    let ip = frame.strip_prefix(&FRONT)?;
    let head = ip.get(..20)?;
    let len = u16::from_be_bytes([head[2], head[3]]) as usize;
    let whole = head[6] & 0x3f == 0 && head[7] == 0;
    if head[0] != 0x45 || !whole || sum(&[head]) != 0 || head[12..15] != NET || head[16..19] != NET {
        return None;
    }
    let (from, to, data) = (head[15], head[19], ip.get(20..len)?);
    let what = match head[9] {
        UDP => {
            let (h, text) = data.split_first_chunk::<8>()?;
            // 0 stands for no checksum.
            if h[4..6] != (data.len() as u16).to_be_bytes() || h[6..] != [0, 0] && udp_sum(from, to, data) != 0 {
                return None;
            }
            What::Udp { from_port: u16::from_be_bytes([h[0], h[1]]), port: u16::from_be_bytes([h[2], h[3]]), data: text }
        }
        ICMP if data.len() < 8 || sum(&[data]) != 0 => return None,
        ICMP if matches!(data[0], 0 | 8) => What::Echo { request: data[0] == 8, body: &data[4..] },
        protocol => What::Other(protocol),
    };
    Some((from, to, what))
}

pub fn udp(from: u8, to: u8, from_port: u16, port: u16, data: &[u8]) -> Vec<u8> {
    let len = 8 + data.len() as u16;
    let mut d: Vec<u8> = [from_port, port, len, 0].iter().flat_map(|v| v.to_be_bytes()).collect();
    d.extend(data);
    let check = match udp_sum(from, to, &d) {
        0 => 0xffff,
        sum => sum,
    };
    d[6..8].copy_from_slice(&check.to_be_bytes());
    packet(UDP, from, to, &d)
}

pub fn echo(request: bool, from: u8, to: u8, body: &[u8]) -> Vec<u8> {
    let mut d = [&[if request { 8 } else { 0 }, 0, 0, 0], body].concat();
    let check = sum(&[&d]).to_be_bytes();
    d[2..4].copy_from_slice(&check);
    packet(ICMP, from, to, &d)
}

fn packet(protocol: u8, from: u8, to: u8, data: &[u8]) -> Vec<u8> {
    let [a, b, c] = NET;
    let len = (20 + data.len() as u16).to_be_bytes();
    let mut head = [0x45, 0, len[0], len[1], 0, 0, 0x40, 0, 64, protocol, 0, 0, a, b, c, from, a, b, c, to];
    let check = sum(&[&head]).to_be_bytes();
    head[10..12].copy_from_slice(&check);
    [&FRONT[..], &head, data].concat()
}

fn udp_sum(from: u8, to: u8, data: &[u8]) -> u16 {
    let [a, b, c] = NET;
    let len = (data.len() as u16).to_be_bytes();
    sum(&[&[a, b, c, from, a, b, c, to, 0, UDP, len[0], len[1]], data])
}

/// The Internet checksum, or 0 if the one in there is right. Only the last part
/// may have an odd length.
fn sum(parts: &[&[u8]]) -> u16 {
    let words = parts.iter().flat_map(|p| p.chunks(2));
    let mut s: u32 = words.map(|w| u16::from_be_bytes([w[0], *w.get(1).unwrap_or(&0)]) as u32).sum();
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let f = udp(3, TO_ALL, 40000, 5009, b"5 1798493757\n");
        let what = What::Udp { from_port: 40000, port: 5009, data: b"5 1798493757\n" };
        assert_eq!(read(&f), Some((3, TO_ALL, what)));
        let e = echo(true, 1, 2, &[1, 2, 3, 4, 5]);
        assert_eq!(read(&e), Some((1, 2, What::Echo { request: true, body: &[1, 2, 3, 4, 5] })));
        for f in [f, e] {
            for i in 0..f.len() {
                let mut damaged = f.clone();
                damaged[i] ^= 0x10;
                assert_eq!(read(&damaged), None, "byte {i}");
                assert_eq!(read(&f[..i]), None);
            }
        }
    }

    #[test]
    fn known_checksum() {
        // RFC 1071's example
        assert_eq!(sum(&[&[0, 1, 0xf2, 3, 0xf4, 0xf5, 0xf6, 0xf7]]), !0xddf2);
    }
}

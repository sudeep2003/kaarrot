use std::net::SocketAddr;

use anyhow::Result;
use tokio::net::UdpSocket;

pub const PORT: u16 = 1053;

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const CLASS_IN: u16 = 1;
const TTL: u32 = 60;

pub async fn serve(bind: SocketAddr, tld: &str) -> Result<()> {
    let sock = UdpSocket::bind(bind).await?;
    tracing::info!("DNS responder for .{tld} listening on {bind}");
    let tld = tld.to_string();
    let mut buf = vec![0u8; 512];
    loop {
        let (n, peer) = match sock.recv_from(&mut buf).await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("dns recv error: {e}");
                continue;
            }
        };
        if let Some(resp) = build_response(&buf[..n], &tld) {
            let _ = sock.send_to(&resp, peer).await;
        }
    }
}

fn build_response(query: &[u8], tld: &str) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let id = [query[0], query[1]];
    let rd = query[2] & 0x01;
    let qdcount = u16::from_be_bytes([query[4], query[5]]);
    if qdcount != 1 {
        return None;
    }

    let (name, after_name) = parse_qname(query, 12)?;
    if after_name + 4 > query.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([query[after_name], query[after_name + 1]]);
    let qclass = u16::from_be_bytes([query[after_name + 2], query[after_name + 3]]);
    let question_end = after_name + 4;

    let in_zone = name_in_zone(&name, tld);
    let answer = in_zone && qclass == CLASS_IN && (qtype == TYPE_A || qtype == TYPE_AAAA);

    let mut resp = Vec::with_capacity(query.len() + 16);
    resp.extend_from_slice(&id);
    resp.push(0x84 | rd);
    resp.push(if in_zone { 0 } else { 3 });
    resp.extend_from_slice(&1u16.to_be_bytes());
    resp.extend_from_slice(&(if answer { 1u16 } else { 0 }).to_be_bytes());
    resp.extend_from_slice(&0u16.to_be_bytes());
    resp.extend_from_slice(&0u16.to_be_bytes());
    resp.extend_from_slice(&query[12..question_end]);

    if answer {
        resp.extend_from_slice(&[0xC0, 0x0C]);
        resp.extend_from_slice(&qtype.to_be_bytes());
        resp.extend_from_slice(&CLASS_IN.to_be_bytes());
        resp.extend_from_slice(&TTL.to_be_bytes());
        if qtype == TYPE_A {
            resp.extend_from_slice(&4u16.to_be_bytes());
            resp.extend_from_slice(&[127, 0, 0, 1]);
        } else {
            resp.extend_from_slice(&16u16.to_be_bytes());
            let mut v6 = [0u8; 16];
            v6[15] = 1;
            resp.extend_from_slice(&v6);
        }
    }
    Some(resp)
}

fn parse_qname(buf: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    loop {
        let len = *buf.get(pos)? as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xC0 != 0 {
            return None;
        }
        pos += 1;
        let end = pos.checked_add(len)?;
        if end > buf.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&buf[pos..end]).into_owned());
        pos = end;
    }
    Some((labels.join("."), pos))
}

fn name_in_zone(name: &str, tld: &str) -> bool {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let tld = tld.trim_start_matches('.').to_ascii_lowercase();
    name == tld || name.ends_with(&format!(".{tld}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&CLASS_IN.to_be_bytes());
        q
    }

    #[test]
    fn answers_in_zone_a_with_loopback() {
        let r = build_response(&query("myapp.test", TYPE_A), "test").unwrap();
        assert_eq!(&r[0..2], &[0x12, 0x34]);
        assert_eq!(r[2] & 0x80, 0x80);
        assert_eq!(r[2] & 0x04, 0x04);
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 1);
        assert_eq!(&r[r.len() - 4..], &[127, 0, 0, 1]);
    }

    #[test]
    fn answers_deep_subdomain() {
        let r = build_response(&query("a.b.c.myapp.test", TYPE_A), "test").unwrap();
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 1);
        assert_eq!(&r[r.len() - 4..], &[127, 0, 0, 1]);
    }

    #[test]
    fn out_of_zone_is_nxdomain() {
        let r = build_response(&query("evil.example.com", TYPE_A), "test").unwrap();
        assert_eq!(r[3] & 0x0f, 3);
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 0);
    }

    #[test]
    fn in_zone_non_address_is_nodata() {
        let r = build_response(&query("myapp.test", 15), "test").unwrap();
        assert_eq!(r[3] & 0x0f, 0);
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 0);
    }

    #[test]
    fn aaaa_returns_loopback_v6() {
        let r = build_response(&query("myapp.test", TYPE_AAAA), "test").unwrap();
        assert_eq!(u16::from_be_bytes([r[6], r[7]]), 1);
        let mut expected = [0u8; 16];
        expected[15] = 1;
        assert_eq!(&r[r.len() - 16..], &expected);
    }
}

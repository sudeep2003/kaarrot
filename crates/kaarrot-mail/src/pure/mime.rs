use mail_parser::{Addr, Address, Message, MessageParser, MessagePart, MimeHeaders};
use crate::types::{MailAttachment, MailDetail, MailHeader, MailSummary};

#[must_use]
pub fn summary(id: &str, raw: &[u8]) -> MailSummary {
    let msg = MessageParser::default().parse(raw).unwrap_or_default();
    MailSummary {
        id: id.to_string(),
        from: render_from(&msg),
        to: render_to(&msg),
        subject: msg.subject().unwrap_or_default().to_string(),
        date_epoch: date_epoch(&msg),
        read: false,
    }
}

#[must_use]
pub fn detail(id: &str, raw: &[u8]) -> MailDetail {
    let msg = MessageParser::default().parse(raw).unwrap_or_default();

    let headers = msg
        .headers()
        .iter()
        .map(|h| MailHeader {
            name: h.name().to_string(),
            value: raw
                .get(h.offset_start as usize..h.offset_end as usize)
                .map(|b| String::from_utf8_lossy(b).trim().to_string())
                .unwrap_or_default(),
        })
        .collect();

    let text_body = msg.body_text(0).map(std::borrow::Cow::into_owned);
    let html_body = if msg.parts.iter().any(is_html_part) {
        msg.body_html(0).map(|c| rewrite_cids(&msg, c.into_owned()))
    } else {
        None
    };

    let attachments = collect_attachments(&msg);

    MailDetail {
        id: id.to_string(),
        from: render_from(&msg),
        to: render_to(&msg),
        subject: msg.subject().unwrap_or_default().to_string(),
        date_epoch: date_epoch(&msg),
        headers,
        html_body,
        text_body,
        attachments,
    }
}

fn collect_attachments(msg: &Message<'_>) -> Vec<MailAttachment> {
    msg.attachments()
        .filter(|part| part.content_id().is_none())
        .map(|part| {
            let content_type = part.content_type().map_or_else(
                || "application/octet-stream".to_string(),
                |c| match c.subtype() {
                    Some(sub) => format!("{}/{}", c.ctype(), sub),
                    None => c.ctype().to_string(),
                },
            );
            let filename = part
                .attachment_name()
                .filter(|n| !n.is_empty())
                .unwrap_or("attachment")
                .to_string();
            let bytes = part.contents();
            MailAttachment {
                filename,
                content_type,
                size: bytes.len(),
                data: base64_encode(bytes),
            }
        })
        .collect()
}

fn is_html_part(part: &MessagePart) -> bool {
    part.content_type()
        .and_then(mail_parser::ContentType::subtype)
        .is_some_and(|s| s.eq_ignore_ascii_case("html"))
}

fn date_epoch(msg: &Message) -> u64 {
    msg.date()
        .map(mail_parser::DateTime::to_timestamp)
        .and_then(|t| u64::try_from(t).ok())
        .unwrap_or(0)
}

fn render_from(msg: &Message) -> String {
    render_addresses(msg.from())
        .into_iter()
        .next()
        .unwrap_or_default()
}

fn render_to(msg: &Message) -> Vec<String> {
    render_addresses(msg.to())
}

fn render_addresses(addr: Option<&Address>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(a) = addr {
        for mailbox in a.iter() {
            let s = render_addr(mailbox);
            if !s.is_empty() {
                out.push(s);
            }
        }
    }
    out
}

fn render_addr(addr: &Addr) -> String {
    match (addr.name(), addr.address()) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (None, Some(email)) => email.to_string(),
        (Some(name), None) => name.to_string(),
        (None, None) => String::new(),
    }
}

pub(crate) const MAX_REWRITTEN_HTML_BYTES: usize = 8 * 1024 * 1024;

fn rewrite_cids(msg: &Message, mut html: String) -> String {
    for part in msg.attachments() {
        let Some(cid) = part.content_id() else {
            continue;
        };
        let cid = cid.trim_matches(['<', '>']);
        if cid.is_empty() {
            continue;
        }
        let lower = format!("cid:{cid}");
        let upper = format!("CID:{cid}");
        let refs = html.matches(lower.as_str()).count() + html.matches(upper.as_str()).count();
        if refs == 0 {
            continue;
        }
        let ctype = part.content_type().map_or_else(
            || "application/octet-stream".to_string(),
            |c| match c.subtype() {
                Some(sub) => format!("{}/{}", c.ctype(), sub),
                None => c.ctype().to_string(),
            },
        );
        let prefix = format!("data:{ctype};base64,");
        let url_len = prefix.len() + part.contents().len().div_ceil(3) * 4;
        let grown = refs.saturating_mul(url_len.saturating_sub(lower.len()));
        if html.len().saturating_add(grown) > MAX_REWRITTEN_HTML_BYTES {
            tracing::debug!(
                cid,
                refs,
                "inline image left as a cid: link; inlining it would pass the body cap"
            );
            continue;
        }
        let data_url = prefix + &base64_encode(part.contents());
        html = html.replace(&lower, &data_url).replace(&upper, &data_url);
    }
    html
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let sextet = |v: u32| ALPHABET.get((v & 0x3f) as usize).copied().unwrap_or(b'A') as char;
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(sextet(n >> 18));
        out.push(sextet(n >> 12));
        out.push(if chunk.len() > 1 { sextet(n >> 6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(n) } else { '=' });
    }
    out
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"From: Example <hello@example.com>\r\n\
To: test@test.com\r\n\
Subject: Password Reset\r\n\
Date: Mon, 21 Jul 2025 21:07:30 +0000\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Your OTP is 416063.\r\n";

    #[test]
    fn summary_extracts_envelope() {
        let s = summary("000001", SAMPLE);
        assert_eq!(s.id, "000001");
        assert_eq!(s.from, "Example <hello@example.com>");
        assert_eq!(s.to, vec!["test@test.com".to_string()]);
        assert_eq!(s.subject, "Password Reset");
        assert!(s.date_epoch > 0, "date should parse to an epoch");
    }

    #[test]
    fn detail_decodes_text_body_and_headers() {
        let d = detail("000001", SAMPLE);
        assert_eq!(d.subject, "Password Reset");
        assert!(d.text_body.as_deref().unwrap().contains("416063"));
        assert!(d.html_body.is_none());
        assert!(d
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("subject")));
        assert!(d.attachments.is_empty(), "plain message has no attachments");
    }

    #[test]
    fn quoted_printable_html_is_decoded() {
        let raw = b"From: a@b.c\r\n\
To: d@e.f\r\n\
Subject: HTML\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\
\r\n\
<p>Hello =E2=9C=93 world</p>\r\n";
        let d = detail("000002", raw);
        let html = d.html_body.expect("html body");
        assert!(html.contains('\u{2713}'), "QP should decode: {html}");
    }

    #[test]
    fn base64_encode_matches_known_vector() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn cid_image_is_rewritten_to_data_url() {
        let raw = b"From: a@b.c\r\n\
To: d@e.f\r\n\
Subject: Inline\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/related; boundary=\"BB\"\r\n\
\r\n\
--BB\r\n\
Content-Type: text/html\r\n\
\r\n\
<img src=\"cid:img1\">\r\n\
--BB\r\n\
Content-Type: image/png\r\n\
Content-Transfer-Encoding: base64\r\n\
Content-ID: <img1>\r\n\
\r\n\
Zm9v\r\n\
--BB--\r\n";
        let d = detail("000003", raw);
        assert!(
            d.attachments.is_empty(),
            "cid-only inline image must not appear as attachment: {d:?}"
        );
        let html = d.html_body.expect("html body");
        assert!(
            html.contains("data:image/png;base64,"),
            "cid should become a data URL: {html}"
        );
        assert!(!html.contains("cid:img1"), "cid ref should be gone: {html}");
    }

    fn html_with_repeated_cid(refs: usize, image_bytes: usize) -> Vec<u8> {
        let mut raw = String::from(
            "From: a@b.c\r\nTo: d@e.f\r\nSubject: cid\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=\"BB\"\r\n\r\n\
             --BB\r\nContent-Type: text/html\r\n\r\n",
        );
        for _ in 0..refs {
            raw.push_str("<img src=\"cid:x\">");
        }
        raw.push_str(
            "\r\n--BB\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
             Content-ID: <x>\r\n\r\n",
        );
        let encoded = base64_encode(&vec![0x5a; image_bytes]);
        for line in encoded.as_bytes().chunks(76) {
            raw.push_str(std::str::from_utf8(line).unwrap());
            raw.push_str("\r\n");
        }
        raw.push_str("--BB--\r\n");
        raw.into_bytes()
    }

    #[test]
    fn repeated_references_cannot_grow_the_body_past_the_cap() {
        let raw = html_with_repeated_cid(1_000, 32 * 1024);
        let html = detail("000001", &raw).html_body.expect("html body");
        assert!(
            html.len() <= MAX_REWRITTEN_HTML_BYTES,
            "{}-byte message decoded to {} bytes of HTML",
            raw.len(),
            html.len()
        );
    }

    #[test]
    fn an_ordinary_inline_image_is_still_inlined() {
        let raw = html_with_repeated_cid(2, 32 * 1024);
        let html = detail("000001", &raw).html_body.expect("html body");
        assert_eq!(html.matches("data:image/png;base64,").count(), 2, "{}", &html[..200]);
        assert!(!html.contains("cid:x"));
    }

    #[test]
    fn multipart_mixed_attachment_is_collected() {
        let raw = b"From: sender@example.com\r\n\
To: recipient@example.com\r\n\
Subject: Invoice\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain\r\n\
\r\n\
Please find the invoice attached.\r\n\
--BOUND\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
ZmFrZS1wZGY=\r\n\
--BOUND--\r\n";
        let d = detail("000004", raw);
        assert_eq!(d.attachments.len(), 1, "expected one attachment");
        let att = &d.attachments[0];
        assert_eq!(att.filename, "invoice.pdf");
        assert_eq!(att.content_type, "application/pdf");
        assert!(att.size > 0, "size should be non-zero");
        assert!(!att.data.is_empty(), "data must not be empty");
    }

    #[test]
    fn attachment_without_filename_falls_back_to_generic_label() {
        let raw = b"From: a@b.c\r\n\
To: d@e.f\r\n\
Subject: No name\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"X\"\r\n\
\r\n\
--X\r\n\
Content-Type: text/plain\r\n\
\r\n\
body\r\n\
--X\r\n\
Content-Type: application/octet-stream\r\n\
Content-Disposition: attachment\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
AAAA\r\n\
--X--\r\n";
        let d = detail("000005", raw);
        assert_eq!(d.attachments.len(), 1);
        assert_eq!(
            d.attachments[0].filename, "attachment",
            "missing filename should fall back to \"attachment\""
        );
    }
}

//! Plain, dependency-free `.eml` reader for the files-corpus stub.
//!
//! [`extract`] renders the From/To/Cc/Subject/Date headers, a blank line and
//! the first `text/plain` part of a message, decoded. `None` means "not
//! parseable, fall back to the raw text": callers never fail because of it.
//! The parser never panics: every index is bounds-checked and every decoder
//! returns an error value instead of unwrapping.

use crate::filestore::INLINE_MAX_BYTES;

const MAX_DEPTH: usize = 8;
const MAX_PARTS: usize = 200;
const SHOWN: [(&str, &str); 5] = [
    ("from", "From"),
    ("to", "To"),
    ("cc", "Cc"),
    ("subject", "Subject"),
    ("date", "Date"),
];
/// Header names that make a first line look like a mail header block.
const KNOWN: [&str; 12] = [
    "from",
    "to",
    "cc",
    "subject",
    "date",
    "message-id",
    "mime-version",
    "content-type",
    "received",
    "return-path",
    "reply-to",
    "delivered-to",
];
const TRUNC_MARK: &str = "\n[truncated]\n";

type Headers = Vec<(String, String)>;

/// Render a message, or `None` when it does not parse as one. The first
/// header block must also contain at least one well-known mail header
/// (`KNOWN`), so a prose file that merely starts `Note: x` falls back to raw.
pub(crate) fn extract(bytes: &[u8]) -> Option<String> {
    let (headers, body) = parse_entity(bytes, true)?;
    if !headers.iter().any(|(n, _)| KNOWN.contains(&n.as_str())) {
        return None;
    }
    let mut count = 0usize;
    let text = match find_text(&headers, body, 0, &mut count) {
        Ok(Some(t)) => t,
        Ok(None) => "[no text/plain part]".to_string(),
        Err(()) => return None,
    };
    let mut out = String::new();
    for (key, label) in SHOWN {
        if let Some((_, v)) = headers.iter().find(|(n, _)| n == key) {
            out.push_str(label);
            out.push_str(": ");
            // A decoded RFC 2047 word may carry newlines; keep one line per header.
            out.push_str(&decode_words(v).replace(['\r', '\n'], " "));
            out.push('\n');
        }
    }
    out.push('\n');
    out.push_str(&text.replace("\r\n", "\n"));
    if out.trim().is_empty() {
        return None;
    }
    Some(truncate(out))
}

fn truncate(s: String) -> String {
    if s.len() <= INLINE_MAX_BYTES {
        return s;
    }
    let mut cut = INLINE_MAX_BYTES - TRUNC_MARK.len();
    while cut > 0 && !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut o = s[..cut].trim_end_matches('\n').to_string();
    o.push_str(TRUNC_MARK);
    o
}

/// Split `(headers, body)` at the first blank line. `strict` (the top level)
/// demands a real first header line; a part may start with the blank line.
fn parse_entity(bytes: &[u8], strict: bool) -> Option<(Headers, &[u8])> {
    let mut headers: Headers = Vec::new();
    let mut pos = 0usize;
    let mut body_start = bytes.len();
    let mut saw_blank = false;
    while pos < bytes.len() {
        let (line, next) = next_line(bytes, pos);
        if line.is_empty() {
            body_start = next;
            saw_blank = true;
            break;
        }
        if line[0] == b' ' || line[0] == b'\t' {
            match headers.last_mut() {
                Some((_, v)) => {
                    v.push(' ');
                    v.push_str(String::from_utf8_lossy(line).trim());
                }
                None => return fail(strict, bytes),
            }
        } else {
            let Some(colon) = line.iter().position(|&b| b == b':') else {
                return fail(strict, bytes);
            };
            let name = &line[..colon];
            if name.is_empty() || !name.iter().all(|&b| (0x21..=0x7e).contains(&b)) {
                return fail(strict, bytes);
            }
            headers.push((
                String::from_utf8_lossy(name).to_ascii_lowercase(),
                String::from_utf8_lossy(&line[colon + 1..])
                    .trim()
                    .to_string(),
            ));
        }
        pos = next;
    }
    if !saw_blank && !strict {
        // A part with no blank line: treat it all as body.
        return Some((Vec::new(), bytes));
    }
    if headers.is_empty() && strict {
        return None;
    }
    Some((headers, &bytes[body_start.min(bytes.len())..]))
}

fn fail(strict: bool, bytes: &[u8]) -> Option<(Headers, &[u8])> {
    if strict {
        None
    } else {
        Some((Vec::new(), bytes))
    }
}

/// `(line without terminator, offset of the next line)`.
fn next_line(bytes: &[u8], pos: usize) -> (&[u8], usize) {
    match bytes[pos..].iter().position(|&b| b == b'\n') {
        Some(i) => {
            let mut end = pos + i;
            let next = end + 1;
            if end > pos && bytes[end - 1] == b'\r' {
                end -= 1;
            }
            (&bytes[pos..end], next)
        }
        None => (&bytes[pos..], bytes.len()),
    }
}

fn header<'a>(h: &'a Headers, name: &str) -> Option<&'a str> {
    h.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// Value of `name=` in a header's `;`-separated parameters.
fn param(value: &str, name: &str) -> Option<String> {
    for seg in value.split(';').skip(1) {
        if let Some((k, v)) = seg.split_once('=') {
            if k.trim().eq_ignore_ascii_case(name) {
                return Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

/// `Ok(Some)` found, `Ok(None)` nothing here, `Err` the chosen part is
/// undecodable (the whole extraction falls back).
fn find_text(
    headers: &Headers,
    body: &[u8],
    depth: usize,
    count: &mut usize,
) -> Result<Option<String>, ()> {
    let ct = header(headers, "content-type").unwrap_or("text/plain");
    let media = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if media.starts_with("multipart/") {
        if depth >= MAX_DEPTH {
            return Ok(None);
        }
        let boundary = param(ct, "boundary").filter(|b| !b.is_empty()).ok_or(())?;
        for part in split_parts(body, &boundary) {
            *count += 1;
            if *count > MAX_PARTS {
                return Ok(None);
            }
            let Some((ph, pb)) = parse_entity(part, false) else {
                continue;
            };
            if let Some(t) = find_text(&ph, pb, depth + 1, count)? {
                return Ok(Some(t));
            }
        }
        return Ok(None);
    }
    if media != "text/plain" {
        return Ok(None);
    }
    if header(headers, "content-disposition")
        .map(|d| {
            d.trim_start()
                .to_ascii_lowercase()
                .starts_with("attachment")
        })
        .unwrap_or(false)
    {
        return Ok(None);
    }
    decode_body(headers, body, ct).map(Some)
}

fn split_parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delim = format!("--{boundary}");
    let close = format!("--{boundary}--");
    let mut parts = Vec::new();
    let mut cur: Option<usize> = None; // start offset of the open part
    let mut pos = 0usize;
    while pos < body.len() {
        let (line, next) = next_line(body, pos);
        // RFC 2046 allows trailing whitespace after a boundary line.
        let tline = line.trim_ascii_end();
        let is_close = tline == close.as_bytes();
        if is_close || tline == delim.as_bytes() {
            if let Some(s) = cur.take() {
                parts.push(trim_eol(&body[s..pos]));
            }
            if is_close {
                return parts;
            }
            cur = Some(next);
        }
        pos = next;
    }
    if let Some(s) = cur {
        // Unterminated boundary: take the rest.
        parts.push(&body[s.min(body.len())..]);
    }
    parts
}

fn trim_eol(b: &[u8]) -> &[u8] {
    let b = b.strip_suffix(b"\n").unwrap_or(b);
    b.strip_suffix(b"\r").unwrap_or(b)
}

fn decode_body(headers: &Headers, body: &[u8], ct: &str) -> Result<String, ()> {
    let cte = header(headers, "content-transfer-encoding")
        .unwrap_or("7bit")
        .trim()
        .to_ascii_lowercase();
    let raw: Vec<u8> = match cte.as_str() {
        "quoted-printable" => qp_decode(body, false),
        "base64" => b64_decode(body).ok_or(())?,
        _ => body.to_vec(),
    };
    let charset = param(ct, "charset").unwrap_or_default();
    Ok(charset_to_string(&raw, &charset))
}

fn charset_to_string(bytes: &[u8], charset: &str) -> String {
    match charset.trim().to_ascii_lowercase().as_str() {
        "iso-8859-1" | "latin1" | "windows-1252" | "cp1252" => {
            bytes.iter().map(|&b| b as char).collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Quoted-printable; a malformed `=` stays literal. `header_mode` maps `_`
/// to a space (RFC 2047 Q).
fn qp_decode(input: &[u8], header_mode: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if b == b'=' {
            if input.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if input.get(i + 1) == Some(&b'\r') && input.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
            if let (Some(h), Some(l)) = (
                input.get(i + 1).and_then(|&c| hex(c)),
                input.get(i + 2).and_then(|&c| hex(c)),
            ) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
            out.push(b'=');
        } else if header_mode && b == b'_' {
            out.push(b' ');
        } else {
            out.push(b);
        }
        i += 1;
    }
    out
}

/// Base64 ignoring whitespace; missing padding is fine, bad bytes are not.
fn b64_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in input {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// RFC 2047 encoded-words; whitespace between adjacent words is dropped.
fn decode_words(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    let mut last_encoded = false;
    while i < s.len() {
        let Some(off) = s[i..].find("=?") else {
            out.push_str(&s[i..]);
            break;
        };
        let p = i + off;
        let literal = &s[i..p];
        match parse_word(&s[p..]) {
            Some((len, text)) => {
                if !(last_encoded && literal.trim().is_empty()) {
                    out.push_str(literal);
                }
                out.push_str(&text);
                last_encoded = true;
                i = p + len;
            }
            None => {
                out.push_str(literal);
                out.push_str("=?");
                last_encoded = false;
                i = p + 2;
            }
        }
    }
    out
}

/// Parse one `=?charset?B|Q?text?=` at the start of `s`.
fn parse_word(s: &str) -> Option<(usize, String)> {
    let rest = s.strip_prefix("=?")?;
    let (charset, rest) = rest.split_once('?')?;
    let (enc, rest) = rest.split_once('?')?;
    let end = rest.find("?=")?;
    let text = &rest[..end];
    if text.contains(char::is_whitespace) || charset.is_empty() {
        return None;
    }
    let bytes = match enc {
        "B" | "b" => b64_decode(text.as_bytes())?,
        "Q" | "q" => qp_decode(text.as_bytes(), true),
        _ => return None,
    };
    let consumed = 2 + charset.len() + 1 + enc.len() + 1 + end + 2;
    Some((consumed, charset_to_string(&bytes, charset)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(s: &str) -> String {
        extract(s.as_bytes()).expect("parses")
    }

    #[test]
    fn simple_lf_mail_omits_absent_cc() {
        let t = ex("From: a@example.com\nTo: b@example.com\nSubject: Hi\nDate: Mon, 1 Jan 2024 10:00:00 +0000\n\nHello body\n");
        assert_eq!(
            t,
            "From: a@example.com\nTo: b@example.com\nSubject: Hi\nDate: Mon, 1 Jan 2024 10:00:00 +0000\n\nHello body\n"
        );
        assert!(!t.contains("Cc:"));
    }

    #[test]
    fn crlf_and_folded_headers_unfold() {
        let t = ex("From: a@example.com\r\nTo: b@example.com,\r\n\tc@example.com\r\nSubject: a very\r\n long subject\r\n\r\nline1\r\nline2\r\n");
        assert!(t.contains("To: b@example.com, c@example.com\n"), "{t}");
        assert!(t.contains("Subject: a very long subject\n"), "{t}");
        assert!(t.ends_with("\n\nline1\nline2\n"), "{t}");
        assert!(!t.contains('\r'));
    }

    #[test]
    fn rfc2047_subjects_decode() {
        let t = ex("Subject: =?UTF-8?B?Y2Fmw6k=?=\nFrom: a@example.com\n\nx\n");
        assert!(t.contains("Subject: café\n"), "{t}");
        let t = ex("Subject: =?ISO-8859-1?Q?caf=E9?= au =?utf-8?Q?lait?= =?utf-8?Q?_ok?=\nFrom: a@example.com\n\nx\n");
        assert!(t.contains("Subject: café au lait ok\n"), "{t}");
    }

    #[test]
    fn alternative_picks_text_quoted_and_bare_boundary() {
        for b in [
            "Content-Type: multipart/alternative; boundary=\"XX\"",
            "Content-Type: multipart/alternative; boundary=XX",
        ] {
            let m = format!("From: a@example.com\n{b}\n\n--XX\nContent-Type: text/html\n\n<p>html</p>\n--XX\nContent-Type: text/plain; charset=utf-8\n\nplain words\n--XX--\n");
            let t = ex(&m);
            assert!(t.contains("plain words"), "{t}");
            assert!(!t.contains("html"), "{t}");
        }
    }

    #[test]
    fn mixed_skips_attachment_and_walks_nested_related() {
        let m = "From: a@example.com\nContent-Type: multipart/mixed; boundary=\"M\"\n\n--M\nContent-Type: text/plain\nContent-Disposition: attachment; filename=n.txt\n\nattached secret\n--M\nContent-Type: multipart/related; boundary=\"R\"\n\n--R\nContent-Type: image/png\nContent-Transfer-Encoding: base64\n\niVBORw0K\n--R\nContent-Type: text/plain\n\nthe real body\n--R--\n--M--\n";
        let t = ex(m);
        assert!(t.contains("the real body"), "{t}");
        assert!(!t.contains("attached secret"), "{t}");
    }

    #[test]
    fn quoted_printable_body() {
        let t = ex("From: a@example.com\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\ncaf=C3=A9 is a long=\n word, 100% =ZZ ok\n");
        assert!(t.contains("café is a long word, 100% =ZZ ok"), "{t}");
    }

    #[test]
    fn base64_body_wrapped_and_unpadded() {
        // "Hello, world" = SGVsbG8sIHdvcmxk ; drop nothing but wrap, then an
        // unpadded 2-byte tail "hi" = aGk
        let t =
            ex("From: a@example.com\nContent-Transfer-Encoding: base64\n\nSGVsbG8s\nIHdvcmxk\n");
        assert!(t.ends_with("\n\nHello, world"), "{t}");
        let t = ex("From: a@example.com\nContent-Transfer-Encoding: base64\n\naGk\n");
        assert!(t.ends_with("\n\nhi"), "{t}");
    }

    #[test]
    fn latin1_body() {
        let mut m = b"From: a@example.com\nContent-Type: text/plain; charset=iso-8859-1\nContent-Transfer-Encoding: 8bit\n\ncaf".to_vec();
        m.push(0xE9);
        m.push(b'\n');
        let t = extract(&m).unwrap();
        assert!(t.contains("café"), "{t}");
    }

    #[test]
    fn html_only_has_marker() {
        let t = ex("From: a@example.com\nContent-Type: text/html\n\n<p>x</p>\n");
        assert!(t.ends_with("\n\n[no text/plain part]"), "{t}");
        assert!(!t.contains("<p>"));
    }

    #[test]
    fn malformed_inputs_never_panic() {
        assert!(extract(b"just some prose\nwith lines\n").is_none());
        assert!(extract(&vec![0u8; 100_000]).is_none());
        let garbage: Vec<u8> = (0..100_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        let _ = extract(&garbage);
        let _ = extract(b"From: a@example.com\nContent-Type: multipart/mixed; boundary=B\n\n--B\nContent-Type: text/plain\n\nno end");
        assert!(
            extract(b"From: a@example.com\nContent-Transfer-Encoding: base64\n\n!!!bad***\n")
                .is_none()
        );
        let t =
            extract(b"From: a@example.com\nContent-Transfer-Encoding: quoted-printable\n\nend=")
                .unwrap();
        assert!(t.ends_with("end="));
        let _ = extract(b"From: a@example.com\r\rSubject: x\r\r");
        let _ = extract(b"From:");
        let _ = extract(b"");
        let _ = extract(b"Subject: =?utf-8?B?");
        let _ = extract(b"Subject: =?=?=?=?\n\n");
        let mut deep = String::from("From: a@example.com\n");
        for d in 0..20 {
            deep.push_str(&format!(
                "Content-Type: multipart/mixed; boundary=B{d}\n\n--B{d}\n"
            ));
        }
        deep.push_str("Content-Type: text/plain\n\ntoo deep\n");
        let t = extract(deep.as_bytes());
        assert!(t.map(|t| !t.contains("too deep")).unwrap_or(true));
    }

    #[test]
    fn truncate_backs_off_mid_char_cut() {
        for ch in ["é", "€", "😀"] {
            let n = ch.len();
            let target = INLINE_MAX_BYTES - TRUNC_MARK.len();
            // Pad with ASCII so the cut index lands strictly inside a char.
            for pad in 0..n {
                let prefix = "a".repeat(target - (n - 1) - pad);
                let probe = format!("{prefix}{}", ch.repeat(INLINE_MAX_BYTES));
                if probe.is_char_boundary(target) {
                    continue;
                }
                let t = truncate(probe.clone());
                assert!(t.len() <= INLINE_MAX_BYTES);
                assert!(t.ends_with(TRUNC_MARK));
                let kept = t.trim_end_matches(TRUNC_MARK);
                assert!(kept.ends_with(ch) || kept.ends_with('a'), "{ch}");
                assert!(probe.starts_with(kept));
                assert!(kept.len() < target);
            }
        }
        // Guard the guard: the cut really is mid-char for the 2-byte case.
        let probe = format!(
            "{}{}",
            "a".repeat(INLINE_MAX_BYTES - TRUNC_MARK.len() - 1),
            "é".repeat(INLINE_MAX_BYTES)
        );
        assert!(!probe.is_char_boundary(INLINE_MAX_BYTES - TRUNC_MARK.len()));
        let t = truncate(probe);
        assert!(t.len() <= INLINE_MAX_BYTES);
    }

    #[test]
    fn over_cap_extract_truncates_mid_char() {
        // The rendered header block is 21 bytes; the odd "a" prefix puts the
        // cut (65523) at body offset 65502 + 1, inside a 3-byte char.
        let body = format!("a{}", "€".repeat(INLINE_MAX_BYTES));
        let t = ex(&format!("From: a@example.com\n\n{body}\n"));
        assert!(t.len() <= INLINE_MAX_BYTES);
        assert!(t.ends_with("\n[truncated]\n"));
        let kept = t.trim_end_matches("\n[truncated]\n");
        assert!(kept.ends_with('€'));
    }

    #[test]
    fn known_header_rule_and_header_newline_flattening() {
        assert!(extract(b"Note: shopping list\n\nmilk\n").is_none());
        let t = ex("From: a@example.com\nSubject: =?utf-8?Q?x=0AFrom:_evil?=\n\nbody\n");
        assert!(t.contains("Subject: x From: evil\n"), "{t}");
        assert_eq!(t.matches("\nFrom:").count(), 0, "{t}");
    }

    #[test]
    fn boundary_line_with_trailing_whitespace_splits() {
        let t = ex("From: a@example.com\nContent-Type: multipart/mixed; boundary=\"B\"\n\n--B  \nContent-Type: text/plain\n\nsplit ok\n--B--\n");
        assert!(t.contains("split ok"), "{t}");
    }
}

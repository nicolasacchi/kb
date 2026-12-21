//! The guest tier's pure pieces (GCORE): everything a `/g/v1` surface needs
//! that is not HTTP and not config.
//!
//! - [`text`]: sanitised reader HTML to plain text, windows and outlines.
//! - [`render`]: the `kb-guest/1` wire views, the refusal codes and the
//!   connector documentation text.
//! - [`acts`]: the append-only acts ledger (`kb-guest-acts/1`) and the drop /
//!   pause state derived from it.
//! - [`access`]: the access log (`kb-guest-access/1`) and the rolling
//!   aggregates the board and the budgets read.
//! - [`drops`]: submission validation, the drop store and promotion text.
//!
//! No axum, no tokio: callers in async code go through `spawn_blocking`.
//! Every directory these stores create is `0700` and every file `0600`, set
//! at create time (not left to the umask).

pub mod access;
pub mod acts;
pub mod drops;
pub mod render;
pub mod text;

use std::io::Write as _;
use std::net::IpAddr;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;

use crate::error::Result;

/// The wire schema of every `/g/v1` JSON body.
pub const SCHEMA: &str = "kb-guest/1";
/// One line of `<state>/guest/acts.jsonl`.
pub const ACTS_SCHEMA: &str = "kb-guest-acts/1";
/// One line of `<state>/guest/access/access.jsonl`.
pub const ACCESS_SCHEMA: &str = "kb-guest-access/1";
/// The meta file of one drop.
pub const DROP_SCHEMA: &str = "kb-guest-drop/1";

/// Unicode general category Cf (format characters), as inclusive
/// `(first, last)` code point ranges. The workspace has no Unicode category
/// table, so the set is written out; the unit test names every range.
pub const FORMAT_RANGES: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),   // soft hyphen
    (0x0600, 0x0605),   // Arabic number signs
    (0x061C, 0x061C),   // Arabic letter mark
    (0x06DD, 0x06DD),   // Arabic end of ayah
    (0x070F, 0x070F),   // Syriac abbreviation mark
    (0x08E2, 0x08E2),   // Arabic disputed end of ayah
    (0x180E, 0x180E),   // Mongolian vowel separator
    (0x200B, 0x200F),   // zero width space .. right-to-left mark
    (0x202A, 0x202E),   // bidi embeddings and overrides
    (0x2060, 0x2064),   // word joiner .. invisible plus
    (0x2066, 0x206F),   // bidi isolates, deprecated format controls
    (0xFEFF, 0xFEFF),   // byte order mark / zero width no-break space
    (0xFFF9, 0xFFFB),   // interlinear annotation
    (0x110BD, 0x110BD), // Kaithi number sign
    (0x110CD, 0x110CD), // Kaithi number sign above
    (0x1BCA0, 0x1BCA3), // shorthand format controls
    (0x1D173, 0x1D17A), // musical symbol format controls
    (0xE0001, 0xE0001), // language tag
    (0xE0020, 0xE007F), // tag characters
];

/// Is `c` a Unicode format character (category Cf)?
pub fn is_format_char(c: char) -> bool {
    let u = c as u32;
    FORMAT_RANGES.iter().any(|&(lo, hi)| u >= lo && u <= hi)
}

/// Make a guest-authored string safe to show as ONE line: tab, newline and
/// carriage return become a space, every other control character and every
/// format character (zero-width, bidi, tags, BOM, soft hyphen) is dropped,
/// whitespace runs collapse, the result is trimmed and cut at `max_chars`
/// characters (never inside a character).
pub fn clean_field(s: &str, max_chars: usize) -> String {
    let mapped: String = s
        .chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' => Some(' '),
            c if c.is_control() || is_format_char(c) => None,
            c => Some(c),
        })
        .collect();
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .chars()
        .take(max_chars)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// True when `body` carries a control character other than `\n`, `\t`, `\r`,
/// or any format character.
pub fn has_forbidden_chars(body: &str) -> bool {
    body.chars().any(|c| match c {
        '\n' | '\t' | '\r' => false,
        c => c.is_control() || is_format_char(c),
    })
}

/// The network a client came from, coarsened so the log never holds a full
/// address: the /24 of an IPv4 address or the /64 of an IPv6 one. An
/// IPv4-mapped IPv6 address counts as IPv4.
pub fn net_key(ip: IpAddr) -> String {
    let ip = match ip {
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            format!("{}.{}.{}.0/24", o[0], o[1], o[2])
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// Create `dir` (and parents) with mode 0700 on every directory this call
/// creates. An existing directory keeps its mode.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    Ok(())
}

/// Write `bytes` to `path` atomically: a dot-prefixed temp file created 0600,
/// fsynced, renamed over the target; the directory is fsynced after.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| {
        crate::error::Error::BadRequest(format!("no parent directory: {}", path.display()))
    })?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("x");
    let tmp = dir.join(format!(".{name}.tmp"));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// The whole file as text (invalid UTF-8 replaced); an absent file is empty.
/// Any other error (a directory, no permission) is an `Err`.
pub(crate) fn read_text(path: &Path) -> Result<String> {
    use std::io::Read as _;
    match std::fs::File::open(path) {
        Ok(mut f) => {
            let mut bytes = Vec::new();
            f.read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

/// The `<gen>` of `<stem>.<gen>.jsonl`, or `None` for any other name.
pub(crate) fn archive_generation(name: &str, stem: &str) -> Option<u32> {
    let mid = name
        .strip_prefix(stem)?
        .strip_prefix('.')?
        .strip_suffix(".jsonl")?;
    if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    mid.parse().ok()
}

/// Every `<stem>.<gen>.jsonl` generation in `dir`, ascending.
pub(crate) fn archive_generations(dir: &Path, stem: &str) -> Vec<u32> {
    let mut gens: Vec<u32> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| archive_generation(n, stem))
        })
        .collect();
    gens.sort_unstable();
    gens
}

/// The `"seq":N` a torn fragment starts with, or 0.
pub(crate) fn seq_hint(line: &str) -> u64 {
    let Some(rest) = line.trim_start().strip_prefix("{\"seq\":") else {
        return 0;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_format_range_is_stripped_at_both_ends() {
        let named: &[(u32, u32)] = &[
            (0x00AD, 0x00AD),
            (0x0600, 0x0605),
            (0x061C, 0x061C),
            (0x06DD, 0x06DD),
            (0x070F, 0x070F),
            (0x08E2, 0x08E2),
            (0x180E, 0x180E),
            (0x200B, 0x200F),
            (0x202A, 0x202E),
            (0x2060, 0x2064),
            (0x2066, 0x206F),
            (0xFEFF, 0xFEFF),
            (0xFFF9, 0xFFFB),
            (0x110BD, 0x110BD),
            (0x110CD, 0x110CD),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0001, 0xE0001),
            (0xE0020, 0xE007F),
        ];
        assert_eq!(FORMAT_RANGES, named, "the table and the test disagree");
        for &(lo, hi) in named {
            for u in [lo, hi] {
                let c = char::from_u32(u).unwrap();
                assert!(is_format_char(c), "U+{u:04X}");
                assert_eq!(clean_field(&format!("a{c}b"), 50), "ab", "U+{u:04X}");
                assert!(has_forbidden_chars(&format!("a{c}b")), "U+{u:04X}");
            }
        }
        for c in [
            'a',
            'é',
            ' ',
            '\u{200A}',
            '\u{2065}',
            '\u{E0000}',
            '\u{E0080}',
        ] {
            assert!(!is_format_char(c), "{c:?}");
        }
    }

    #[test]
    fn clean_field_flattens_whitespace_drops_controls_and_cuts_on_a_char_boundary() {
        assert_eq!(clean_field("  a\tb\n\nc\r\nd  ", 50), "a b c d");
        assert_eq!(clean_field("a\u{0}b\u{7f}c\u{85}d", 50), "abcd");
        assert_eq!(clean_field("ééééé", 3), "ééé");
        assert_eq!(clean_field("ab cd", 3), "ab");
        assert_eq!(clean_field("\u{202E}evil\u{200B}", 50), "evil");
        assert_eq!(clean_field("", 5), "");
    }

    #[test]
    fn has_forbidden_chars_allows_text_whitespace_only() {
        assert!(!has_forbidden_chars("line\r\n\tindented é 日本"));
        assert!(has_forbidden_chars("a\u{0}b"));
        assert!(has_forbidden_chars("a\u{1b}[31mb"));
        assert!(has_forbidden_chars("a\u{200B}b"));
        assert!(has_forbidden_chars("a\u{E0041}b"));
    }

    #[test]
    fn net_key_coarsens_v4_to_24_and_v6_to_64_and_unmaps_v4_in_v6() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(net_key(ip("203.0.113.77")), "203.0.113.0/24");
        assert_eq!(
            net_key(ip("2001:db8:1:2:aaaa:bbbb:cccc:dddd")),
            "2001:db8:1:2::/64"
        );
        assert_eq!(net_key(ip("::ffff:198.51.100.9")), "198.51.100.0/24");
        assert_eq!(net_key(ip("::1")), "0:0:0:0::/64");
    }

    #[test]
    fn private_dir_and_atomic_write_set_modes_at_create() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("a").join("b");
        private_dir(&d).unwrap();
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let f = d.join("x.json");
        write_private_atomic(&f, b"{}").unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!d.join(".x.json.tmp").exists());
    }
}

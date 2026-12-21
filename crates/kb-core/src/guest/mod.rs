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

/// Characters that render as nothing (or reorder text) and so can hide or
/// disguise content: Unicode general category Cf PLUS the
/// `Default_Ignorable_Code_Point` property (variation selectors, the tag
/// block, Hangul and Braille-style fillers), as inclusive `(first, last)`
/// code point ranges. The workspace has no Unicode table, so the set is
/// written out; the unit test names every range.
pub const FORMAT_RANGES: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),   // soft hyphen
    (0x034F, 0x034F),   // combining grapheme joiner
    (0x0600, 0x0605),   // Arabic number signs
    (0x061C, 0x061C),   // Arabic letter mark
    (0x06DD, 0x06DD),   // Arabic end of ayah
    (0x070F, 0x070F),   // Syriac abbreviation mark
    (0x0890, 0x0891),   // Arabic pound / piastre mark above
    (0x08E2, 0x08E2),   // Arabic disputed end of ayah
    (0x115F, 0x1160),   // Hangul choseong / jungseong fillers
    (0x17B4, 0x17B5),   // Khmer inherent vowels
    (0x180B, 0x180F),   // Mongolian free variation selectors, vowel separator
    (0x200B, 0x200F),   // zero width space .. right-to-left mark
    (0x2028, 0x2029),   // line and paragraph separators
    (0x202A, 0x202E),   // bidi embeddings and overrides
    (0x2060, 0x206F),   // word joiner .. deprecated format controls (U+2065 included)
    (0x2800, 0x2800),   // braille pattern blank
    (0x3164, 0x3164),   // Hangul filler
    (0xFE00, 0xFE0F),   // variation selectors 1-16
    (0xFEFF, 0xFEFF),   // byte order mark / zero width no-break space
    (0xFFA0, 0xFFA0),   // halfwidth Hangul filler
    (0xFFF0, 0xFFFB),   // reserved default-ignorables, interlinear annotation
    (0x110BD, 0x110BD), // Kaithi number sign
    (0x110CD, 0x110CD), // Kaithi number sign above
    (0x13430, 0x1343F), // Egyptian hieroglyph format controls
    (0x1BCA0, 0x1BCA3), // shorthand format controls
    (0x1D173, 0x1D17A), // musical symbol format controls
    (0xE0000, 0xE0FFF), // tag block and variation selectors supplement
];

/// Is `c` an invisible character of the table above?
pub fn is_format_char(c: char) -> bool {
    let u = c as u32;
    FORMAT_RANGES.iter().any(|&(lo, hi)| u >= lo && u <= hi)
}

/// Make a guest-authored string safe to show as ONE line: tab, newline,
/// carriage return and the line and paragraph separators (U+2028, U+2029)
/// become a space, every other control character and every
/// format character (zero-width, bidi, tags, BOM, soft hyphen) is dropped,
/// whitespace runs collapse, the result is trimmed and cut at `max_chars`
/// characters (never inside a character).
pub fn clean_field(s: &str, max_chars: usize) -> String {
    let mapped: String = s
        .chars()
        .filter_map(|c| match c {
            '\t' | '\n' | '\r' | '\u{2028}' | '\u{2029}' => Some(' '),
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
/// or any character of the invisible table. One exception: U+FE0F (emoji
/// presentation) directly after a character >= U+203C that is neither in the
/// table nor whitespace (an invisible base such as U+3000 or U+205F would
/// otherwise carry a payload), so `⚠️` passes while a run of selectors, or a selector after an
/// ASCII letter, does not.
pub fn has_forbidden_chars(body: &str) -> bool {
    let mut prev: Option<char> = None;
    for c in body.chars() {
        let bad = match c {
            '\n' | '\t' | '\r' => false,
            '\u{FE0F}' => !prev
                .is_some_and(|p| p as u32 >= 0x203C && !is_format_char(p) && !p.is_whitespace()),
            c => c.is_control() || is_format_char(c),
        };
        if bad {
            return true;
        }
        prev = Some(c);
    }
    false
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

/// The process-wide table behind `ActsLedger::open` and `AccessLog::open`:
/// canonical directory -> the live instance. Two live instances on one
/// directory would mint duplicate seqs (every read after that is an `Err`), so
/// a second open of a directory returns the first instance while any holder
/// keeps it alive; once every holder has dropped it, the next open loads the
/// directory afresh.
pub(crate) type Registry<T> = std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, std::sync::Weak<T>>>,
>;

/// The live instance for `dir`, or a new one from `make` (called with the
/// registry locked, so two racing opens cannot both build one).
pub(crate) fn shared_instance<T>(
    registry: &'static Registry<T>,
    dir: &Path,
    make: impl FnOnce() -> Result<T>,
) -> Result<std::sync::Arc<T>> {
    private_dir(dir)?;
    let key = std::fs::canonicalize(dir)?;
    let mut map = registry
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    map.retain(|_, w| w.strong_count() > 0);
    if let Some(live) = map.get(&key).and_then(std::sync::Weak::upgrade) {
        return Ok(live);
    }
    let made = std::sync::Arc::new(make()?);
    map.insert(key, std::sync::Arc::downgrade(&made));
    Ok(made)
}

/// Create `dir` (and parents) with mode 0700 on every directory this call
/// creates, and tighten `dir` itself to 0700 when it already existed with a
/// wider mode.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = std::fs::metadata(dir)?;
    if meta.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Open `path` for appending, creating it 0600 and tightening an existing
/// file with a wider mode to 0600.
pub(crate) fn open_append_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::PermissionsExt as _;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    if f.metadata()?.permissions().mode() & 0o077 != 0 {
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

/// fsync a directory so a create or rename in it is durable.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// Write `bytes` to `path` atomically: a uniquely named temp file created
/// 0600 with `create_new` (so a planted file or symlink at that name is
/// refused, never followed), fsynced, renamed over the target; the directory
/// is fsynced after.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| {
        crate::error::Error::BadRequest(format!("no parent directory: {}", path.display()))
    })?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("x");
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw)
        .map_err(|e| crate::error::Error::BadRequest(format!("entropy: {e}")))?;
    let tmp = dir.join(format!(".{name}.{}.tmp", hex::encode(raw)));
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    sync_dir(dir)?;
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
    // A canonical decimal >= 1: no sign, no leading zero (`acts.01.jsonl` is
    // not generation 1: the reader opens `acts.1.jsonl`).
    if mid.is_empty() || mid.starts_with('0') || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    mid.parse().ok()
}

/// Every `<stem>.<gen>.jsonl` generation in `dir`, ascending. A directory
/// that cannot be listed, or an entry that cannot be read, is an error (an
/// unlistable directory must not read as "no archives"). A directory that
/// does not exist is empty.
pub(crate) fn archive_generations(dir: &Path, stem: &str) -> std::io::Result<Vec<u32>> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut gens = Vec::new();
    for ent in rd {
        let ent = ent?;
        if let Some(g) = ent
            .file_name()
            .to_str()
            .and_then(|n| archive_generation(n, stem))
        {
            gens.push(g);
        }
    }
    gens.sort_unstable();
    Ok(gens)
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
            (0x034F, 0x034F),
            (0x0600, 0x0605),
            (0x061C, 0x061C),
            (0x06DD, 0x06DD),
            (0x070F, 0x070F),
            (0x0890, 0x0891),
            (0x08E2, 0x08E2),
            (0x115F, 0x1160),
            (0x17B4, 0x17B5),
            (0x180B, 0x180F),
            (0x200B, 0x200F),
            (0x2028, 0x2029),
            (0x202A, 0x202E),
            (0x2060, 0x206F),
            (0x2800, 0x2800),
            (0x3164, 0x3164),
            (0xFE00, 0xFE0F),
            (0xFEFF, 0xFEFF),
            (0xFFA0, 0xFFA0),
            (0xFFF0, 0xFFFB),
            (0x110BD, 0x110BD),
            (0x110CD, 0x110CD),
            (0x13430, 0x1343F),
            (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A),
            (0xE0000, 0xE0FFF),
        ];
        assert_eq!(FORMAT_RANGES, named, "the table and the test disagree");
        for &(lo, hi) in named {
            for u in [lo, hi] {
                let c = char::from_u32(u).unwrap();
                assert!(is_format_char(c), "U+{u:04X}");
                // the line and paragraph separators are a space in a field
                // (like a newline); every other member is deleted
                let want = if matches!(u, 0x2028 | 0x2029) {
                    "a b"
                } else {
                    "ab"
                };
                assert_eq!(clean_field(&format!("a{c}b"), 50), want, "U+{u:04X}");
                assert!(has_forbidden_chars(&format!("a{c}b")), "U+{u:04X}");
            }
        }
        for c in ['a', 'é', ' ', '\u{200A}', '\u{E1000}', '\u{FE10}'] {
            assert!(!is_format_char(c), "{c:?}");
        }
    }

    #[test]
    fn u2065_is_default_ignorable_and_cannot_carry_the_emoji_exception() {
        // U+2065 is unassigned but Default_Ignorable: it must be stripped, and
        // `U+2065 U+FE0F` must not pass the emoji exception (an invisible
        // two-symbol alphabet).
        assert!(is_format_char('\u{2065}'));
        assert!(has_forbidden_chars("a\u{2065}b"));
        assert!(has_forbidden_chars("a\u{2065}\u{FE0F}b"));
        assert_eq!(clean_field("a\u{2065}b", 10), "ab");
        // line and paragraph separators
        // line and paragraph separators stay forbidden in a body, but a
        // single-line field maps them to a space like a newline
        for c in ['\u{2028}', '\u{2029}'] {
            assert!(has_forbidden_chars(&format!("a{c}b")));
            assert_eq!(clean_field(&format!("a{c}b"), 10), "a b");
        }
    }

    #[test]
    fn an_invisible_base_cannot_carry_the_emoji_selector_and_braille_blank_is_invisible() {
        // whitespace bases that are >= U+203C and not in the table
        assert!(has_forbidden_chars("a\u{3000}\u{FE0F}b"));
        assert!(has_forbidden_chars("a\u{205F}\u{FE0F}b"));
        assert!(has_forbidden_chars("a\u{2800}b"));
        assert!(has_forbidden_chars("a\u{2800}\u{FE0F}b"));
        assert_eq!(clean_field("a\u{2800}b", 10), "ab");
        // a real symbol still carries it
        assert!(!has_forbidden_chars("\u{26A0}\u{FE0F}"));
    }

    #[test]
    fn a_variation_selector_is_allowed_only_after_a_symbol_in_a_body() {
        assert!(!has_forbidden_chars("warning \u{26A0}\u{FE0F} here"));
        assert!(!has_forbidden_chars("\u{203C}\u{FE0F}"));
        // after an ASCII letter, as a run, at the start, after a table member
        assert!(has_forbidden_chars("a\u{FE0F}"));
        assert!(has_forbidden_chars("\u{26A0}\u{FE0F}\u{FE0F}"));
        assert!(has_forbidden_chars("\u{FE0F}"));
        assert!(has_forbidden_chars("\u{200B}\u{FE0F}"));
        // every other selector stays forbidden after a symbol
        assert!(has_forbidden_chars("\u{26A0}\u{FE0E}"));
        assert!(has_forbidden_chars("\u{26A0}\u{E0100}"));
        // a field strips it unconditionally
        assert_eq!(clean_field("\u{26A0}\u{FE0F} x", 20), "\u{26A0} x");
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
    fn the_registry_returns_the_live_instance_and_forgets_a_dropped_one() {
        static REG: Registry<u32> = std::sync::OnceLock::new();
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("r");
        let a = shared_instance(&REG, &d, || Ok(1u32)).unwrap();
        let b = shared_instance(&REG, &d, || Ok(2u32)).unwrap();
        assert!(std::sync::Arc::ptr_eq(&a, &b) && *b == 1);
        // a different spelling of the same directory is the same key
        let c = shared_instance(&REG, &d.join("..").join("r"), || Ok(3u32)).unwrap();
        assert!(std::sync::Arc::ptr_eq(&a, &c));
        drop((a, b, c));
        let d2 = shared_instance(&REG, &d, || Ok(4u32)).unwrap();
        assert_eq!(*d2, 4);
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
        let leftovers: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn private_dir_and_append_open_tighten_a_wider_existing_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("wide");
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&d).unwrap();
        assert_eq!(
            std::fs::metadata(&d).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let f = d.join("a.jsonl");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        open_append_private(&f).unwrap();
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn atomic_write_refuses_to_follow_a_planted_symlink_at_a_temp_name() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("victim");
        std::fs::write(&target, "keep").unwrap();
        // the temp name is unique per call, so a symlink planted under the
        // old fixed name is simply never opened
        std::os::unix::fs::symlink(&target, t.path().join(".x.json.tmp")).unwrap();
        write_private_atomic(&t.path().join("x.json"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert_eq!(
            std::fs::read_to_string(t.path().join("x.json")).unwrap(),
            "new"
        );
    }

    #[test]
    fn archive_generations_propagates_a_listing_error_and_skips_foreign_names() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("not-a-dir");
        std::fs::write(&file, "x").unwrap();
        assert!(archive_generations(&file, "acts").is_err());
        assert_eq!(
            archive_generations(&t.path().join("missing"), "acts").unwrap(),
            Vec::<u32>::new()
        );
        std::fs::write(t.path().join("acts.2.jsonl"), "").unwrap();
        std::fs::write(t.path().join("acts.10.jsonl"), "").unwrap();
        std::fs::write(t.path().join("acts.x.jsonl"), "").unwrap();
        assert_eq!(archive_generations(t.path(), "acts").unwrap(), vec![2, 10]);
    }
}

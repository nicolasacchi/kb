//! Replaces values in what a program prints, also when one arrives in pieces.
//!
//! It compares character by character, and each character may stand there as it
//! is or in one of the ways programs write it ([`ways_of`]). So it does not
//! matter which characters an encoder leaves alone. It also knows the value in
//! base64, each line of a value that has several, and each text in a value that
//! is JSON. What was cut, hashed or encoded in another way is not recognised
//! (docs/secrets.md says so).

use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use base64::Engine as _;
use std::collections::{BTreeSet, HashMap};

pub const MARK: &str = "[hidden]";

/// A part of a value, or its base64, shorter than this is not looked for: it
/// would hide ordinary text. The value itself is looked for at any length.
const MIN_FORM: usize = 6;

/// After so many characters of base64 a line may end. Not before: every line
/// that ends like a key begins would have to wait for the next one.
const UNBROKEN: usize = 4;

/// Something to look for.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Form {
    chars: Vec<char>,
    /// Base64: line ends may stand in between.
    wraps: bool,
}

pub struct Filter {
    /// How each character of the forms may be written.
    ways: HashMap<char, Vec<Vec<u8>>>,
    forms: Vec<Form>,
    /// Which forms can begin with this byte.
    first: Vec<Vec<usize>>,
}

impl Filter {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let forms: BTreeSet<Form> = values.into_iter().flat_map(forms_of).collect();
        let mut filter = Self {
            ways: HashMap::from([('\n', ways_of('\n'))]),
            forms: forms.into_iter().collect(),
            first: vec![Vec::new(); 256],
        };
        for (n, form) in filter.forms.iter().enumerate() {
            for c in &form.chars {
                filter.ways.entry(*c).or_insert_with(|| ways_of(*c));
            }
            let first: BTreeSet<u8> = filter.ways[&form.chars[0]].iter().map(|w| w[0]).collect();
            for byte in first {
                filter.first[usize::from(byte)].push(n);
            }
        }
        filter
    }

    /// A whole text at once.
    pub fn text(&self, text: &str) -> String {
        let mut out = Vec::new();
        self.stream().feed(text.as_bytes(), true, &mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    pub fn stream(&self) -> Stream<'_> {
        Stream {
            filter: self,
            held: Vec::new(),
            hide: 0,
        }
    }

    /// How many bytes of `text` the form takes from its start (0: it is not
    /// there), and whether it could take more if more text came.
    fn take(&self, form: &Form, text: &[u8]) -> (usize, bool) {
        let mut open = false;
        // Where the characters so far may have ended; nearly always one place.
        let mut ends = vec![0];
        let step = |from: &[usize], c: char, open: &mut bool| {
            let mut to = Vec::new();
            for at in from {
                let rest = &text[*at..];
                for way in &self.ways[&c] {
                    if rest.starts_with(way) {
                        to.push(at + way.len());
                    } else if way.starts_with(rest) {
                        *open = true;
                    }
                }
            }
            to.sort_unstable();
            to.dedup();
            to
        };
        for (n, c) in form.chars.iter().enumerate() {
            if form.wraps && n >= UNBROKEN {
                for at in step(&ends, '\n', &mut open) {
                    let indent = text[at..].iter().take_while(|b| **b == b' ').count();
                    ends.push(at + indent);
                }
            }
            ends = step(&ends, *c, &mut open);
            if ends.is_empty() {
                return (0, open);
            }
        }
        (ends.pop().unwrap_or(0), open)
    }
}

/// One output on its way through.
pub struct Stream<'a> {
    filter: &'a Filter,
    /// The end of what came so far, while it may be the start of a value.
    held: Vec<u8>,
    /// How many of the next bytes belong to a value already found.
    hide: usize,
}

impl Stream<'_> {
    /// Takes `data` and adds to `out` what may be shown. What could be the start
    /// of a value waits for the next call, or for `last`.
    pub fn feed(&mut self, data: &[u8], last: bool, out: &mut Vec<u8>) {
        self.held.extend_from_slice(data);
        let mut at = 0;
        while let Some(rest) = self.held.get(at..).filter(|r| !r.is_empty()) {
            let (mut len, mut open) = (0, false);
            // Looked for inside a found value too: two of them may overlap.
            for form in &self.filter.first[usize::from(rest[0])] {
                let (taken, more) = self.filter.take(&self.filter.forms[*form], rest);
                len = len.max(taken);
                open |= more;
            }
            if open && !last {
                break;
            }
            if len > 0 && self.hide == 0 {
                out.extend_from_slice(MARK.as_bytes());
            }
            self.hide = self.hide.max(len);
            match self.hide {
                0 => out.push(rest[0]),
                _ => self.hide -= 1,
            }
            at += 1;
        }
        self.held.drain(..at);
    }
}

fn forms_of(value: &str) -> Vec<Form> {
    // A line end may be written in both ways, whichever the value has.
    let value = &value.replace("\r\n", "\n");
    let mut texts = vec![value.clone()];
    if let Ok(json @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
        serde_json::from_str(value)
    {
        texts_in(&json, &mut texts);
    }
    let mut forms = Vec::new();
    for text in &texts {
        for whole in [text.as_str(), text.trim()] {
            forms.push((whole.to_owned(), false));
            forms.extend(base64(whole.as_bytes()).into_iter().map(|b| (b, true)));
        }
        forms.extend(text.lines().map(|l| (l.trim().to_owned(), false)));
    }
    forms.retain(|(text, _)| text.len() >= MIN_FORM || text == value || text == value.trim());
    let forms = forms.into_iter().filter(|(text, _)| !text.is_empty());
    let form = |(text, wraps): (String, bool)| Form {
        chars: text.chars().collect(),
        wraps,
    };
    forms.map(form).collect()
}

/// Every text in a key that is JSON, such as the private key of a service
/// account: a program that reads the file prints one of them, not the file.
fn texts_in(json: &serde_json::Value, texts: &mut Vec<String>) {
    match json {
        serde_json::Value::String(text) => texts.push(text.replace("\r\n", "\n")),
        serde_json::Value::Array(list) => list.iter().for_each(|j| texts_in(j, texts)),
        serde_json::Value::Object(map) => map.values().for_each(|j| texts_in(j, texts)),
        _ => {}
    }
}

/// How programs write one character: as it is, with a backslash before it (a
/// shell, JSON, and JSON inside JSON), by its number, percent-encoded, or as
/// HTML.
fn ways_of(c: char) -> Vec<Vec<u8>> {
    let hex = |before: &str| {
        let bytes = c.to_string().into_bytes();
        let bytes = bytes.iter().map(|b| format!("{before}{b:02x}"));
        bytes.collect::<String>()
    };
    let units = c.encode_utf16(&mut [0; 2]).to_vec();
    let mut escaped: Vec<String> = vec![units.iter().map(|u| format!("\\u{u:04x}")).collect()];
    let upper = units.iter().map(|u| format!("\\u{u:04X}"));
    escaped.extend([upper.collect::<String>(), hex("\\x")]);
    let mut ways = vec![c.to_string(), hex("%"), hex("%").to_uppercase()];
    escaped.push(format!("\\{c}"));
    match c {
        '\n' => {
            escaped.extend(["\\n", "\\r\\n"].map(str::to_owned));
            ways.extend(["\r\n", "%0D%0A", "%0d%0a"].map(str::to_owned));
        }
        '\r' => escaped.push("\\r".into()),
        '\t' => escaped.push("\\t".into()),
        ' ' => ways.push("+".into()),
        '&' => ways.push("&amp;".into()),
        '<' => ways.push("&lt;".into()),
        '>' => ways.push("&gt;".into()),
        '"' => ways.extend(["&quot;", "&#34;", "&#x22;"].map(str::to_owned)),
        // The first two: a shell's single quotes around a single quote.
        '\'' => ways
            .extend(["'\\''", "'\"'\"'", "&#39;", "&#x27;", "&#039;", "&apos;"].map(str::to_owned)),
        _ => {}
    }
    for text in escaped {
        // The same inside one more JSON: its backslashes double, and a quote
        // gets one of its own.
        ways.push(text.replace('\\', "\\\\"));
        ways.push(format!("\\\\{text}"));
        ways.push(text);
    }
    ways.sort();
    ways.dedup();
    ways.into_iter().map(String::into_bytes).collect()
}

/// Base64 in both alphabets: alone, and inside a longer text (`user:value` of an
/// HTTP login), where it starts at any of three places.
fn base64(value: &[u8]) -> Vec<String> {
    let mut forms = Vec::new();
    if value.is_empty() {
        return forms;
    }
    for alphabet in [STANDARD, URL_SAFE] {
        let alone = alphabet.encode(value);
        forms.push(alone.trim_end_matches('=').to_owned());
        forms.push(alone);
        for before in 0..3usize {
            let mut shifted = vec![0; before];
            shifted.extend_from_slice(value);
            let text = alphabet.encode(&shifted);
            // Only the characters that hold nothing but bits of the value.
            let text = &text[(before * 8).div_ceil(6)..shifted.len() * 8 / 6];
            // A line may end within the first UNBROKEN ones: then from there on.
            forms.extend((0..UNBROKEN.min(text.len())).map(|cut| text[cut..].to_owned()));
        }
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake key with what the encodings treat in their own way.
    const KEY: &str = "fAke/k\"y+1 è'~x9";

    /// The text through the filter, in reads of `size` bytes.
    fn in_reads(filter: &Filter, text: &[u8], size: usize) -> String {
        let (mut stream, mut out) = (filter.stream(), Vec::new());
        for read in text.chunks(size) {
            stream.feed(read, false, &mut out);
        }
        stream.feed(b"", true, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_value_is_hidden_wherever_the_reads_cut_it() {
        let filter = Filter::new([KEY]);
        let text = format!("key={KEY};\nagain {KEY}{KEY} and fAke/ alone");
        for size in 1..=text.len() {
            assert_eq!(
                in_reads(&filter, text.as_bytes(), size),
                "key=[hidden];\nagain [hidden][hidden] and fAke/ alone",
                "reads of {size}"
            );
        }
    }

    #[test]
    fn the_usual_forms_are_hidden() {
        let filter = Filter::new([KEY]);
        let wrap = |s: String| format!("<{s}>");
        for form in [
            STANDARD.encode(KEY),
            URL_SAFE.encode(KEY),
            STANDARD.encode(KEY).trim_end_matches('=').to_owned(),
            "fAke%2Fk%22y%2B1%20%C3%A8%27~x9".to_owned(),
            "fAke%2fk%22y%2b1%20%c3%a8%27~x9".to_owned(),
            "fAke%2Fk%22y%2B1%20%C3%A8'~x9".to_owned(),
            "fAke/k%22y%2B1%20%C3%A8%27~x9".to_owned(),
            "fAke%2Fk%22y%2B1+%C3%A8%27%7Ex9".to_owned(),
            r#"fAke/k\"y+1 è'~x9"#.to_owned(),
            r#"fAke\/k\"y+1 è'~x9"#.to_owned(),
            r#"fAke/k\"y+1 \u00e8'~x9"#.to_owned(),
            r#"fAke/k"y+1 è'\''~x9"#.to_owned(),
            r#"fAke\/k\\\"y\u002B1 \u00E8\u0027~x9"#.to_owned(),
            r#"fAke/k"y+1 è'"'"'~x9"#.to_owned(),
            r#"fAke/k\"y+1\ è\'~x9"#.to_owned(),
            r#"fAke/k\"y+1 \xc3\xa8'~x9"#.to_owned(),
            "fAke/k&quot;y+1 è&#39;~x9".to_owned(),
            "fAke%2Fk%22y%2B1+%C3%A8%27~x9".to_owned(),
        ] {
            assert_eq!(filter.text(&wrap(form.clone())), "<[hidden]>", "{form}");
        }
    }

    #[test]
    fn base64_of_a_longer_text_leaves_nothing_to_decode() {
        let key = "fakeKEYfakeKEY12";
        let filter = Filter::new([key]);
        for user in ["a", "ab", "abc", "abcd"] {
            let shown = filter.text(&STANDARD.encode(format!("{user}:{key}!")));
            let (before, after) = shown.split_once(MARK).unwrap_or_else(|| panic!("{shown}"));
            // At most the edges, which are mixed with what is beside the key.
            assert!(before.len() <= 8 && after.len() <= 4, "{shown}");
        }
    }

    /// Go and others write these by their number in JSON, and HTML by a name.
    #[test]
    fn signs_of_html_are_hidden_however_they_are_written() {
        let filter = Filter::new(["fAke&pass<w0rd>9", "fake ~pass* word"]);
        for form in [
            r"fAke\u0026pass\u003cw0rd\u003e9",
            r"fAke\\u0026pass\\u003cw0rd\\u003e9",
            "fAke&amp;pass&lt;w0rd&gt;9",
            "fAke%26pass%3Cw0rd%3E9",
            "fake+~pass%2A+word",
            "fake%20~pass*%20word",
        ] {
            assert_eq!(filter.text(&format!("<{form}>")), "<[hidden]>", "{form}");
        }
    }

    #[test]
    fn base64_in_lines_is_hidden_behind_any_prefix() {
        let key = "fakeKEY7".repeat(12);
        let filter = Filter::new([key.as_str()]);
        for before in 1..80 {
            let coded = STANDARD.encode(format!("{}{key}", "#".repeat(before)));
            for (width, end) in [(64, "\n"), (76, "\r\n"), (76, "\n  "), (64, "\\n")] {
                let lines = coded.as_bytes().chunks(width);
                let lines: Vec<_> = lines.map(String::from_utf8_lossy).collect();
                let text = lines.join(end);
                let shown = in_reads(&filter, text.as_bytes(), 7);
                // What is before the key, and what is mixed with it or cut off.
                let known = STANDARD.encode("#".repeat(before));
                let shown = shown.replace(end, "");
                let same = known.bytes().zip(shown.bytes());
                let same = same.take_while(|(a, b)| a == b).count();
                let rest = shown.replace(MARK, "");
                assert!(rest.len() <= same + 8, "{before} {width}: {shown}");
            }
        }
    }

    /// A line that ends like a key begins is shown at once.
    #[test]
    fn a_line_does_not_wait_for_the_next_one() {
        let filter = Filter::new(["fakeKEY7"]);
        for c in 'A'..='z' {
            let (mut stream, mut out) = (filter.stream(), Vec::new());
            let line = format!("ready {c}\n");
            stream.feed(line.as_bytes(), false, &mut out);
            assert_eq!(String::from_utf8(out).unwrap(), line);
        }
    }

    #[test]
    fn each_text_of_a_key_that_is_json_is_hidden() {
        let pem = "-----BEGIN FAKE-----\nA1b2C3d4A1b2\n-----END FAKE-----\n";
        let json = serde_json::json!({"type": "fake_account", "n": 1, "in": [{"pem": pem}]});
        let key = serde_json::to_string_pretty(&json).unwrap();
        let filter = Filter::new([key.as_str()]);
        assert_eq!(filter.text(&key), MARK);
        assert_eq!(filter.text(pem), MARK);
        assert_eq!(filter.text("x A1b2C3d4A1b2"), "x [hidden]");
        let compact = filter.text(&json.to_string());
        assert!(compact.contains(r#"{"pem":"[hidden]"}"#), "{compact}");
    }

    #[test]
    fn each_line_of_a_key_is_hidden_also_in_base64_lines() {
        let body = ["A1b2C3d4".repeat(8), "E5f6G7h8".repeat(8)];
        let key = format!("-----BEGIN FAKE-----\n{}\n{}\nend\n", body[0], body[1]);
        let filter = Filter::new([key.as_str()]);
        assert_eq!(filter.text(&key), MARK);
        assert_eq!(
            filter
                .text(&key.replace('\n', "\r\n   "))
                .matches(MARK)
                .count(),
            3
        );
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(filter.text(&json), "\"[hidden]\"");
        let coded = STANDARD.encode(&key);
        for width in [64, 76] {
            let lines = coded.as_bytes().chunks(width);
            let text: String = lines
                .map(|l| format!("{}\n", String::from_utf8_lossy(l)))
                .collect();
            let shown = filter.text(&text).replace(MARK, "");
            assert!(shown.trim().len() < MIN_FORM, "{width}: {shown}");
        }
    }

    #[test]
    fn overlapping_and_nested_values_leave_no_rest() {
        let filter = Filter::new(["abcdef", "defghi", "abcdefghijk"]);
        assert_eq!(filter.text("_abcdefghi_"), "_[hidden]_");
        for size in 1..13 {
            assert_eq!(in_reads(&filter, b"_abcdefghijk_", size), "_[hidden]_");
            assert_eq!(in_reads(&filter, b"_abcdefghij_", size), "_[hidden]j_");
        }
    }

    #[test]
    fn a_long_run_is_not_kept_in_memory() {
        let filter = Filter::new(["aaaaaaaa"]);
        let (mut stream, mut out) = (filter.stream(), Vec::new());
        for _ in 0..1000 {
            stream.feed(&[b'a'; 100], false, &mut out);
            assert!(stream.held.len() < 16);
        }
        stream.feed(b"", true, &mut out);
        assert!(!out.contains(&b'a'));
    }

    #[test]
    fn other_bytes_pass_unchanged() {
        let filter = Filter::new([KEY, "x\ny"]);
        let bytes: Vec<u8> = (0..=255).collect();
        let mut out = Vec::new();
        filter.stream().feed(&bytes, true, &mut out);
        assert_eq!(out, bytes);
        assert_eq!(Filter::new([""]).text("as it is"), "as it is");
    }
}

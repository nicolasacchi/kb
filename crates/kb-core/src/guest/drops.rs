//! Guest drops: validation of a submitted Markdown body, the
//! store, and the text a promotion writes.
//!
//! A drop is INERT: it lives in its own directory, is never indexed and is
//! never read by any search, recall, context, slate or dispatch path. The
//! only way out is the operator's promotion, which writes
//! [`compose_promoted`]'s text (a front-matter block THE DAEMON writes,
//! carrying the title only, then the body verbatim).
//!
//! Layout: `<dir>/<id>.json` (immutable submission meta, `kb-guest-drop/1`)
//! and `<dir>/<id>.md` (the body). The body is written first, so a meta file
//! always has a body unless it was deliberately deleted.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{clean_field, has_forbidden_chars, private_dir, write_private_atomic, DROP_SCHEMA};
use crate::error::{Error, Result};
use crate::{markdown, parser};

/// Limits a submission is checked against.
#[derive(Debug, Clone, Copy)]
pub struct DropCaps {
    /// Largest accepted body, in bytes (checked on the raw bytes).
    pub max_bytes: usize,
}

/// Why a submission was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropRefusal {
    TooLarge,
    NotUtf8,
    /// A leading front-matter block: it would steer the indexer (`kb-session`,
    /// `kb-supersedes`, `kb-status`, ...).
    FrontMatter,
    /// Any raw HTML node in the Markdown AST.
    Html,
    /// A control character other than tab/newline/CR, or a format character
    /// (zero-width, bidi, tag), in the body, title, note or tags.
    BadChars,
    NoTitle,
}

impl DropRefusal {
    /// The stable wire code (`render::Code`'s `as_str`).
    pub fn code(self) -> &'static str {
        match self {
            DropRefusal::TooLarge => "drop-too-large",
            DropRefusal::NotUtf8 | DropRefusal::BadChars => "drop-bad-chars",
            DropRefusal::FrontMatter => "drop-front-matter",
            DropRefusal::Html => "drop-html",
            DropRefusal::NoTitle => "drop-no-title",
        }
    }
}

/// A validated submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub title: String,
    pub note: Option<String>,
    pub tags: Vec<String>,
    pub body: String,
    /// Lowercase hex sha256 of the body bytes exactly as received.
    pub sha256: String,
}

const TITLE_MAX: usize = 160;
const NOTE_MAX: usize = 280;
const TAGS_MAX: usize = 8;

/// True when [`markdown::parse_frontmatter`] would consume a leading block
/// of `body` (a BOM before the fence counts: the function strips it).
pub(crate) fn consumes_frontmatter(body: &str) -> bool {
    let bare = body.strip_prefix('\u{feff}').unwrap_or(body);
    let (_, rest) = markdown::parse_frontmatter(body);
    rest.len() != bare.len()
}

/// True when the Markdown AST holds any raw HTML node.
fn has_raw_html(body: &str) -> bool {
    use comrak::nodes::NodeValue;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, body, &markdown::kb_options());
    root.descendants().any(|n| {
        matches!(
            n.data().value,
            NodeValue::HtmlBlock(_) | NodeValue::HtmlInline(_)
        )
    })
}

/// Check a drop and normalise its metadata.
///
/// Order: size, UTF-8, forbidden characters, front matter, raw HTML, title.
pub fn validate_submission(
    title: Option<&str>,
    tags: Option<&str>,
    note: Option<&str>,
    body: &[u8],
    caps: &DropCaps,
) -> std::result::Result<Submission, DropRefusal> {
    if body.len() > caps.max_bytes {
        return Err(DropRefusal::TooLarge);
    }
    let text = std::str::from_utf8(body).map_err(|_| DropRefusal::NotUtf8)?;
    let meta_bad = [title, tags, note]
        .into_iter()
        .flatten()
        .any(has_forbidden_chars);
    if has_forbidden_chars(text) || meta_bad {
        return Err(DropRefusal::BadChars);
    }
    if consumes_frontmatter(text) {
        return Err(DropRefusal::FrontMatter);
    }
    if has_raw_html(text) {
        return Err(DropRefusal::Html);
    }
    let title = title
        .map(|t| clean_field(t, TITLE_MAX))
        .filter(|t| !t.is_empty())
        .or_else(|| {
            markdown::first_h1(text)
                .map(|h| clean_field(&h, TITLE_MAX))
                .filter(|t| !t.is_empty())
        })
        .ok_or(DropRefusal::NoTitle)?;
    let mut out_tags: Vec<String> = Vec::new();
    for t in tags.unwrap_or("").split(',') {
        let slug = parser::slugify_tag(t);
        if !slug.is_empty() && !out_tags.contains(&slug) {
            out_tags.push(slug);
        }
    }
    out_tags.truncate(TAGS_MAX);
    let note = note
        .map(|n| clean_field(n, NOTE_MAX))
        .filter(|n| !n.is_empty());
    Ok(Submission {
        title,
        note,
        tags: out_tags,
        body: text.to_string(),
        sha256: hex::encode(Sha256::digest(body)),
    })
}

/// The immutable record of one submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropMeta {
    pub schema: String,
    /// `d-` plus 8 lowercase hex characters.
    pub id: String,
    /// The token id of the grant that submitted it.
    pub grant: String,
    pub label: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub sha256: String,
    pub bytes: u64,
    pub created: i64,
    /// The submitting client's coarse network (`net_key`).
    pub net: String,
}

/// Exact shape of a drop id. Every path join goes through this.
pub fn id_ok(id: &str) -> bool {
    id.len() == 10
        && id.starts_with("d-")
        && id[2..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The drop directory.
#[derive(Debug, Clone)]
pub struct DropStore {
    dir: PathBuf,
}

impl DropStore {
    /// Open (creating it `0700`) the store at `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        private_dir(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    fn meta_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn body_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    /// Store a validated submission under a fresh id. The body lands first,
    /// then the meta, each as temp + fsync + rename with mode `0600`.
    pub fn create(
        &self,
        s: &Submission,
        grant: &str,
        label: &str,
        net: &str,
        now: i64,
    ) -> Result<DropMeta> {
        let mut id = new_id()?;
        for _ in 0..8 {
            if !self.meta_path(&id).exists() && !self.body_path(&id).exists() {
                break;
            }
            id = new_id()?;
        }
        let meta = DropMeta {
            schema: DROP_SCHEMA.to_string(),
            id: id.clone(),
            grant: grant.to_string(),
            label: label.to_string(),
            title: s.title.clone(),
            note: s.note.clone(),
            tags: s.tags.clone(),
            sha256: s.sha256.clone(),
            bytes: s.body.len() as u64,
            created: now,
            net: net.to_string(),
        };
        let json = serde_json::to_vec_pretty(&meta)
            .map_err(|e| Error::BadRequest(format!("drop-meta-encode: {e}")))?;
        write_private_atomic(&self.body_path(&id), s.body.as_bytes())?;
        write_private_atomic(&self.meta_path(&id), &json)?;
        Ok(meta)
    }

    /// The record of `id`; `None` when absent, unreadable, not a
    /// `kb-guest-drop/1` file, or when `id` is not a well-formed drop id.
    pub fn meta(&self, id: &str) -> Result<Option<DropMeta>> {
        if !id_ok(id) {
            return Ok(None);
        }
        let bytes = match std::fs::read(self.meta_path(id)) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        Ok(parse_meta(&bytes).filter(|m| m.id == id))
    }

    /// The body of `id`; `None` once deleted, or for a malformed id.
    pub fn body(&self, id: &str) -> Result<Option<String>> {
        if !id_ok(id) {
            return Ok(None);
        }
        match std::fs::read_to_string(self.body_path(id)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Every readable drop, oldest first (ties by id). A file that is not a
    /// `kb-guest-drop/1` record, or does not parse, is skipped.
    pub fn list(&self) -> Result<Vec<DropMeta>> {
        let mut out = Vec::new();
        for ent in std::fs::read_dir(&self.dir)? {
            let ent = ent?;
            let name = ent.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if !id_ok(id) {
                continue;
            }
            if let Ok(Some(m)) = self.meta(id) {
                out.push(m);
            }
        }
        out.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        Ok(out)
    }

    /// Delete the body of `id` (the record stays). Idempotent.
    pub fn delete_body(&self, id: &str) -> Result<()> {
        if !id_ok(id) {
            return Err(Error::BadRequest("drop-id-malformed".into()));
        }
        match std::fs::remove_file(self.body_path(id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn parse_meta(bytes: &[u8]) -> Option<DropMeta> {
    let m: DropMeta = serde_json::from_slice(bytes).ok()?;
    (m.schema == DROP_SCHEMA && id_ok(&m.id)).then_some(m)
}

fn new_id() -> Result<String> {
    let mut raw = [0u8; 4];
    getrandom::fill(&mut raw).map_err(|e| Error::BadRequest(format!("entropy: {e}")))?;
    Ok(format!("d-{}", hex::encode(raw)))
}

/// The file a promotion writes: a front-matter block the daemon composes,
/// holding ONLY `title:`, then the body verbatim.
///
/// The title is written as a plain scalar, not quoted: the shared flat
/// front-matter reader strips surrounding double quotes and does not
/// unescape, so an escaped quote would come back wrong. For the same reason
/// double quotes at either END of a title are dropped (the reader would eat
/// them); inside the title `"`, `\`, `:` and `#` are kept as written.
pub fn compose_promoted(meta: &DropMeta, body: &str) -> String {
    let one_line = clean_field(&meta.title, TITLE_MAX);
    let title = one_line.trim_matches('"').trim();
    let title = if title.is_empty() {
        "Untitled drop"
    } else {
        title
    };
    format!("---\ntitle: {title}\n---\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn caps() -> DropCaps {
        DropCaps { max_bytes: 4096 }
    }

    fn ok(title: Option<&str>, body: &str) -> Submission {
        validate_submission(title, None, None, body.as_bytes(), &caps()).expect("accepted")
    }

    fn refused(body: &str) -> DropRefusal {
        validate_submission(Some("t"), None, None, body.as_bytes(), &caps()).unwrap_err()
    }

    #[test]
    fn plain_markdown_is_accepted_with_title_tags_note_and_hash() {
        let s = validate_submission(
            Some("  My   notes "),
            Some("Rust, rust, Web Dev,, a-b ,x1,x2,x3,x4,x5,x6"),
            Some(" a\nnote "),
            b"# H\n\nbody **bold**\n",
            &caps(),
        )
        .unwrap();
        assert_eq!(s.title, "My notes");
        assert_eq!(
            s.tags,
            vec!["rust", "web-dev", "a-b", "x1", "x2", "x3", "x4", "x5"]
        );
        assert_eq!(s.note.as_deref(), Some("a note"));
        assert_eq!(
            s.sha256,
            hex::encode(Sha256::digest(b"# H\n\nbody **bold**\n"))
        );
    }

    #[test]
    fn too_large_is_checked_on_raw_bytes_first() {
        let big = vec![0xffu8; 5000];
        assert_eq!(
            validate_submission(Some("t"), None, None, &big, &caps()).unwrap_err(),
            DropRefusal::TooLarge
        );
        assert_eq!(DropRefusal::TooLarge.code(), "drop-too-large");
        let exact = vec![b'a'; 4096];
        assert!(validate_submission(Some("t"), None, None, &exact, &caps()).is_ok());
    }

    #[test]
    fn invalid_utf8_is_refused() {
        let e = validate_submission(Some("t"), None, None, b"ok \xff\xfe", &caps()).unwrap_err();
        assert_eq!(e, DropRefusal::NotUtf8);
        assert_eq!(e.code(), "drop-bad-chars");
    }

    #[test]
    fn control_and_format_characters_are_refused_in_body_title_note_and_tags() {
        for bad in [
            "a\u{0}b",
            "a\u{1b}[0mb",
            "a\u{200B}b",
            "a\u{202E}b",
            "a\u{E0041}b",
            "a\u{FEFF}b",
        ] {
            assert_eq!(refused(bad), DropRefusal::BadChars, "{bad:?}");
            for slot in 0..3 {
                let (t, g, n) = match slot {
                    0 => (Some(bad), None, None),
                    1 => (Some("t"), Some(bad), None),
                    _ => (Some("t"), None, Some(bad)),
                };
                let e = validate_submission(t, g, n, b"fine", &caps()).unwrap_err();
                assert_eq!(e, DropRefusal::BadChars, "slot {slot} {bad:?}");
            }
        }
        // tab, newline and CRLF are fine in a body
        assert!(validate_submission(Some("t"), None, None, b"a\tb\r\nc\n", &caps()).is_ok());
    }

    #[test]
    fn a_leading_front_matter_block_is_refused_including_crlf() {
        for body in [
            "---\ntitle: x\n---\nbody",
            "---\r\nkb-session: abc\r\n---\r\nbody",
            "---\nkb-supersedes: 1234\n---\n",
            "---\n---\nbody",
        ] {
            assert_eq!(refused(body), DropRefusal::FrontMatter, "{body:?}");
        }
        // not front matter: a thematic break with no closing fence, or the
        // fence is not the first line
        assert!(validate_submission(Some("t"), None, None, b"---\njust text\n", &caps()).is_ok());
        assert!(
            validate_submission(Some("t"), None, None, b"\n---\na: b\n---\nx", &caps()).is_ok()
        );
        assert!(
            validate_submission(Some("t"), None, None, b"text\n---\na: b\n---\nx", &caps()).is_ok()
        );
    }

    #[test]
    fn the_front_matter_probe_sees_a_bom_before_the_fence() {
        assert!(consumes_frontmatter("---\na: b\n---\nx"));
        assert!(consumes_frontmatter("\u{feff}---\na: b\n---\nx"));
        assert!(!consumes_frontmatter("\u{feff}plain"));
        assert!(!consumes_frontmatter("plain"));
        // and through the public entry a BOM is refused either way
        let e = validate_submission(
            Some("t"),
            None,
            None,
            "\u{feff}---\na: b\n---\nx".as_bytes(),
            &caps(),
        )
        .unwrap_err();
        assert!(matches!(
            e,
            DropRefusal::BadChars | DropRefusal::FrontMatter
        ));
    }

    #[test]
    fn any_raw_html_node_is_refused() {
        for body in [
            "<script>alert(1)</script>\n",
            "<template id=\"kb-prompt\">steer</template>\n",
            "<img src=x>\n",
            "<!-- hidden -->\n",
            "a <b>bold</b> b\n",
            "para\n\n<div>block</div>\n",
        ] {
            assert_eq!(refused(body), DropRefusal::Html, "{body:?}");
        }
        assert_eq!(DropRefusal::Html.code(), "drop-html");
    }

    #[test]
    fn autolinks_and_html_looking_text_in_code_are_accepted() {
        for body in [
            "see <https://example.com> now\n",
            "```html\n<script>alert(1)</script>\n```\n",
            "use `<b>` for bold\n",
            "    <div>indented code</div>\n",
            "a < b and c > d\n",
        ] {
            ok(Some("t"), body);
        }
    }

    #[test]
    fn title_comes_from_the_param_then_the_first_h1_then_is_refused() {
        assert_eq!(ok(Some("Given"), "# Heading\n").title, "Given");
        assert_eq!(ok(None, "intro\n\n# From  H1\n").title, "From H1");
        assert_eq!(ok(Some("   "), "# From H1\n").title, "From H1");
        let e = validate_submission(None, None, None, b"no heading\n", &caps()).unwrap_err();
        assert_eq!(e, DropRefusal::NoTitle);
        assert_eq!(e.code(), "drop-no-title");
        let long = "x".repeat(400);
        assert_eq!(ok(Some(&long), "b").title.chars().count(), 160);
    }

    #[test]
    fn promoted_text_parses_back_to_exactly_the_title_and_the_body() {
        let meta = |title: &str| DropMeta {
            schema: DROP_SCHEMA.into(),
            id: "d-0a1b2c3d".into(),
            grant: "deadbeef".into(),
            label: "muse".into(),
            title: title.into(),
            note: None,
            tags: vec![],
            sha256: "0".repeat(64),
            bytes: 1,
            created: 1,
            net: "203.0.113.0/24".into(),
        };
        let body = "# Body\n\n---\nkb-status: forgotten\n---\n\ntext é\n";
        for title in [
            "Plain title",
            "has: colon",
            "has \"inner\" quote",
            "hash # sign",
            "back\\slash",
            "-leading dash",
            "日本語 title ünïcode",
            "kb-status: forgotten",
        ] {
            let out = compose_promoted(&meta(title), body);
            let (fm, rest) = markdown::parse_frontmatter(&out);
            assert_eq!(fm.title.as_deref(), Some(title), "{title:?}");
            assert_eq!(rest, body, "{title:?}");
            // the daemon writes the title ONLY
            assert!(
                fm.kb_status.is_none() && fm.kb_session.is_none() && fm.kb_supersedes.is_none()
            );
        }
        // edge double quotes are dropped, the rest is kept
        let out = compose_promoted(&meta("\"quoted\""), "b");
        assert_eq!(
            markdown::parse_frontmatter(&out).0.title.as_deref(),
            Some("quoted")
        );
        let out = compose_promoted(&meta("\"\""), "b");
        assert_eq!(
            markdown::parse_frontmatter(&out).0.title.as_deref(),
            Some("Untitled drop")
        );
    }

    #[test]
    fn id_shape_is_exact_and_a_traversal_id_never_touches_the_filesystem() {
        assert!(id_ok("d-0a1b2c3d"));
        for bad in [
            "",
            "d-",
            "d-0A1B2C3D",
            "d-0a1b2c3",
            "d-0a1b2c3de",
            "x-0a1b2c3d",
            "../etc/passwd",
            "d-../../ab",
            "d-0a1b2c3g",
        ] {
            assert!(!id_ok(bad), "{bad:?}");
        }
        let t = tempfile::tempdir().unwrap();
        let store = DropStore::open(&t.path().join("drops")).unwrap();
        std::fs::write(t.path().join("secret.md"), "outside").unwrap();
        assert_eq!(store.body("../secret").unwrap(), None);
        assert_eq!(store.meta("../secret").unwrap(), None);
        assert!(store.delete_body("../secret").is_err());
        assert!(t.path().join("secret.md").exists());
    }

    #[test]
    fn create_list_body_and_delete_round_trip_with_private_modes() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("guest").join("drops");
        let store = DropStore::open(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let a = store
            .create(
                &ok(Some("A"), "# a\n"),
                "deadbeef",
                "muse",
                "203.0.113.0/24",
                200,
            )
            .unwrap();
        let b = store
            .create(
                &ok(Some("B"), "# b\n"),
                "deadbeef",
                "muse",
                "203.0.113.0/24",
                100,
            )
            .unwrap();
        assert!(id_ok(&a.id) && id_ok(&b.id) && a.id != b.id);
        for f in [format!("{}.json", a.id), format!("{}.md", a.id)] {
            let mode = std::fs::metadata(dir.join(f)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let listed: Vec<String> = store.list().unwrap().into_iter().map(|m| m.title).collect();
        assert_eq!(listed, vec!["B", "A"], "sorted by created");
        assert_eq!(store.meta(&a.id).unwrap().unwrap(), a);
        assert_eq!(store.body(&a.id).unwrap().as_deref(), Some("# a\n"));
        assert_eq!(a.bytes, 4);
        store.delete_body(&a.id).unwrap();
        store.delete_body(&a.id).unwrap();
        assert_eq!(store.body(&a.id).unwrap(), None);
        assert!(store.meta(&a.id).unwrap().is_some(), "the record stays");
    }

    #[test]
    fn list_skips_files_that_are_not_drop_records() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("drops");
        let store = DropStore::open(&dir).unwrap();
        let m = store.create(&ok(Some("A"), "x"), "g", "l", "n", 1).unwrap();
        std::fs::write(dir.join("d-00000000.json"), "{not json").unwrap();
        std::fs::write(
            dir.join("d-11111111.json"),
            r#"{"schema":"other/1","id":"d-11111111"}"#,
        )
        .unwrap();
        // a record filed under the wrong id is not served under it
        let wrong = std::fs::read_to_string(dir.join(format!("{}.json", m.id))).unwrap();
        std::fs::write(dir.join("d-22222222.json"), wrong).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, m.id);
    }
}

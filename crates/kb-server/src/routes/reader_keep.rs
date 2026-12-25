//! What a device needs to show the documents of a reader link without a
//! network, and to send later what was done with them meanwhile.
//!
//! This module holds the pure parts: the two JSON answers ([`KeepList`],
//! [`KeptDocument`]), the names of a document's content ([`names_of`]), the
//! two fields of a form that arrives late ([`Late`]) and the memory of forms
//! already answered ([`Answered`]). `routes::reader` keeps the gate, the
//! choice of the documents and the rendering.

use chrono::{DateTime, Utc};
use kb_core::reader_pages::Pages;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub const SCHEMA: &str = "kb-reader-keep/1";
/// Most documents of "Continue reading", or of "Recent", in the list.
pub const KEEP_READING: usize = 10;
/// Most documents of "New since your last visit" in the list.
pub const KEEP_NEW: usize = 5;
/// Documents of the list that are rendered at the same time.
pub const AT_ONCE: usize = 4;
/// Longest answer with one document, in bytes.
pub const MAX_KEPT_BYTES: usize = 8 * 1024 * 1024;

/// A form that says it was filled in longer ago than this is taken as if it
/// said nothing.
const MAX_LATE_SECS: i64 = 60 * 86_400;
/// Forms remembered per link, for at most [`MAX_LATE_SECS`].
const MAX_ANSWERED: usize = 500;
/// The memory's file in the daemon's state directory.
const ANSWERED_FILE: &str = "reader-answered.json";

/// `GET /keep`: the documents worth keeping, the most wanted first.
#[derive(Debug, Serialize)]
pub struct KeepList {
    pub schema: &'static str,
    pub docs: Vec<KeepEntry>,
}

#[derive(Debug, Serialize)]
pub struct KeepEntry {
    pub kb: String,
    pub id: String,
    pub title: String,
    /// Changes when a kept copy would look different.
    pub rev: String,
    pub pages: usize,
    /// The page the document opens at, from 1.
    pub page: usize,
    pub read: bool,
    /// About the size of all its pages.
    pub bytes: usize,
}

/// `GET /k/<kb>/d/<id>/keep`: one document with all its pages.
#[derive(Debug, Serialize)]
pub struct KeptDocument {
    pub schema: &'static str,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub rev: String,
    /// The version its forms carry.
    pub v: String,
    pub page: usize,
    pub contents: String,
    pub html: Vec<String>,
}

/// Short names for the content of a document, made from what is shown. They
/// are the same after a file was only touched and after a restart, and as
/// nothing withheld goes into them, they confirm no guess at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Names {
    /// Differs when the text, a heading or a cut between two pages does: the
    /// number of a page or section means nothing under another name.
    pub version: u32,
    /// Differs when anything in the HTML of the pages does.
    pub look: u64,
}

pub fn names_of(pages: &Pages) -> Names {
    let mut version = Sha256::new();
    let mut look = Sha256::new();
    for p in &pages.pages {
        // Without the tags, because a link leads to the token root by a way
        // that depends on the URL the page is shown at.
        for piece in p.html.split('<') {
            version.update(piece.split_once('>').map_or(piece, |(_, text)| text));
        }
        // Sanitised HTML has no NUL.
        version.update([0]);
        look.update(&p.html);
        look.update([0]);
    }
    for s in &pages.sections {
        version.update([s.level]);
        version.update((s.page as u64).to_be_bytes());
    }
    Names {
        version: (first_bytes(version) >> 32) as u32,
        look: first_bytes(look),
    }
}

/// The first eight bytes of a hash.
pub fn first_bytes(h: Sha256) -> u64 {
    let digest: [u8; 32] = h.finalize().into();
    digest[..8].iter().fold(0, |n, b| (n << 8) | u64::from(*b))
}

/// What a form says about itself when it arrives after it was filled in.
/// Fields of another shape are ignored like unknown ones.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Late {
    /// When it really happened (unix seconds), never after now.
    pub at: Option<i64>,
    /// The device's name for this one action (the field `ref`).
    pub name: Option<String>,
}

impl Late {
    pub fn of(body: &[u8], now: i64) -> Self {
        let value = |name| super::reader_comments::form_value(body, name);
        Self {
            at: value("at")
                .and_then(|v| v.parse::<i64>().ok())
                .map(|at| at.min(now))
                .filter(|at| *at >= now - MAX_LATE_SECS),
            name: value("ref").filter(|v| {
                (8..=40).contains(&v.len())
                    && v.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }),
        }
    }

    /// The date of a comment or reply that came with this form.
    pub fn written(&self) -> DateTime<Utc> {
        self.at
            .and_then(|at| DateTime::from_timestamp(at, 0))
            .unwrap_or_else(Utc::now)
    }
}

/// The forms with a `ref` that were answered, per token id: the same `ref`
/// again gets the same answer and changes nothing. A device sends a form again
/// when the answer was lost on the way.
///
/// Kept in one small file, so a restart of the daemon in between does not
/// store a comment twice. Every new row writes the file, so [`Self::add`]
/// belongs on a blocking thread; they are as rare as the actions of a person.
pub struct Answered {
    path: PathBuf,
    rows: Mutex<Rows>,
}

/// The oldest row of a link first.
type Rows = BTreeMap<String, VecDeque<Row>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    #[serde(rename = "ref")]
    name: String,
    /// The `Location` of the answer. It is relative and holds no token.
    location: String,
    /// When it was answered (unix seconds).
    at: i64,
}

impl Answered {
    /// A missing or unreadable file is an empty memory.
    pub fn open(state_dir: &Path) -> Self {
        let path = state_dir.join(ANSWERED_FILE);
        let rows = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            path,
            rows: Mutex::new(rows),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Rows> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where the form `name` of this link was sent to when it came first.
    pub fn find(&self, token_id: &str, name: &str) -> Option<String> {
        let rows = self.lock();
        let row = rows.get(token_id)?.iter().find(|r| r.name == name)?;
        Some(row.location.clone())
    }

    /// Remember an answer. When the file cannot be written, the memory lasts
    /// until the daemon stops.
    pub fn add(&self, token_id: &str, name: &str, location: &str, now: i64) {
        let mut rows = self.lock();
        rows.retain(|_, of_link| {
            of_link.retain(|r| r.at >= now - MAX_LATE_SECS);
            !of_link.is_empty()
        });
        let of_link = rows.entry(token_id.to_string()).or_default();
        if of_link.iter().any(|r| r.name == name) {
            return;
        }
        while of_link.len() >= MAX_ANSWERED {
            of_link.pop_front();
        }
        of_link.push_back(Row {
            name: name.to_string(),
            location: location.to_string(),
            at: now,
        });
        if let Err(e) = self.write(&rows) {
            tracing::warn!(target: "kb_server::reader", error = %e, "could not store which reader forms were answered");
        }
    }

    fn write(&self, rows: &Rows) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(rows)?)?;
        std::fs::rename(&tmp, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::reader_html::{render_document, RenderCtx};
    use std::collections::HashMap;

    #[test]
    fn a_time_in_the_future_is_now_and_one_too_long_ago_says_nothing() {
        let now = 1_800_000_000;
        let at = |v: &str| Late::of(format!("at={v}&ref=abcdef12").as_bytes(), now).at;
        assert_eq!(at("1799999000"), Some(1_799_999_000));
        assert_eq!(at("1800000500"), Some(now));
        assert_eq!(
            at(&(now - MAX_LATE_SECS).to_string()),
            Some(now - MAX_LATE_SECS)
        );
        for v in ["1", "-5", "", "yesterday", "99999999999999999999"] {
            assert_eq!(at(v), None, "{v}");
        }
        assert_eq!(Late::of(b"from=1&v=x", now), Late::default());
    }

    #[test]
    fn a_ref_of_another_shape_is_ignored() {
        let name = |v: &str| Late::of(format!("ref={v}").as_bytes(), 0).name;
        assert_eq!(name("abcdef12").as_deref(), Some("abcdef12"));
        assert_eq!(name(&"a".repeat(40)), Some("a".repeat(40)));
        for v in ["abcdef1", "ABCDEF12", "abcdef1-", "", &"a".repeat(41)] {
            assert_eq!(name(v), None, "{v}");
        }
    }

    #[test]
    fn the_memory_survives_a_restart_and_belongs_to_one_link() {
        let tmp = tempfile::tempdir().unwrap();
        let memory = Answered::open(tmp.path());
        memory.add("serena", "action001", "../d/x?p=2", 1_000);
        // The first answer stands.
        memory.add("serena", "action001", "../d/x?p=9", 1_001);
        let memory = Answered::open(tmp.path());
        assert_eq!(
            memory.find("serena", "action001").as_deref(),
            Some("../d/x?p=2")
        );
        assert_eq!(memory.find("elmer", "action001"), None);
        assert_eq!(memory.find("serena", "action002"), None);
    }

    #[test]
    fn the_memory_forgets_what_is_old_or_too_much() {
        let tmp = tempfile::tempdir().unwrap();
        let memory = Answered::open(tmp.path());
        memory.add("elmer", "action001", "x", 1_000);
        memory.add("serena", "action001", "x", 1_000);
        memory.add("serena", "action002", "x", 1_000 + MAX_LATE_SECS + 1);
        assert_eq!(memory.find("elmer", "action001"), None);
        assert_eq!(memory.find("serena", "action001"), None);
        assert!(memory.find("serena", "action002").is_some());

        let row = |n: usize| Row {
            name: format!("number{n:04}"),
            location: "x".into(),
            at: 5_000,
        };
        let full: VecDeque<Row> = (0..MAX_ANSWERED).map(row).collect();
        let memory = Answered {
            path: tmp.path().join("full.json"),
            rows: Mutex::new(BTreeMap::from([("egon".to_string(), full)])),
        };
        memory.add("egon", "onemore1", "x", 5_000);
        assert_eq!(memory.find("egon", "number0000"), None, "the oldest went");
        assert!(memory.find("egon", "number0001").is_some());
        assert!(memory.find("egon", "onemore1").is_some());
    }

    fn names(html: &str, root: &str) -> Names {
        let resolved = HashMap::from([("other.html".to_string(), "other".to_string())]);
        let doc_href = |id: &str| format!("{root}k/books/d/{id}");
        let ctx = RenderCtx {
            rules: None,
            resolved: &resolved,
            doc_href: &doc_href,
            max_data_image_bytes: 0,
            print_external_urls: true,
        };
        names_of(&kb_core::reader_pages::paginate(
            &render_document(html, &ctx).expect("renders"),
        ))
    }

    #[test]
    fn the_version_is_one_at_every_url_and_changes_with_the_text_and_the_headings() {
        let html = "<h2>Il faro</h2><p>See <a href=\"other.html\">there</a>.</p>";
        let here = names(html, "../../../");
        assert_eq!(names(html, "../../../"), here);
        // The page at its URL with a slash at the end.
        let slash = names(html, "../../../../");
        assert_eq!(slash.version, here.version);
        assert_ne!(slash.look, here.look);
        for other in [
            "<h2>Il faro</h2><p>See <a href=\"other.html\">here</a>.</p>",
            "<h4>Il faro</h4><p>See <a href=\"other.html\">there</a>.</p>",
        ] {
            assert_ne!(names(other, "../../../").version, here.version, "{other}");
        }
    }
}

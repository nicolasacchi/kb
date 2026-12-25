//! Pure HTML rendering for the reader surface (`routes::reader`).
//!
//! Hand-built strings in the style of `routes::daycard`: no template engine,
//! no `<script>`, no external asset, no positioning, pure black on white at a
//! reading size. Every function takes a plain view struct (and the device's
//! display preferences, [`Prefs`]) and returns the page; same input, same
//! bytes.
//!
//! DISPLAY PREFERENCES. Text size (five steps) and article view are two
//! digits in a `kbr_view` cookie, set by a GET with `?fs=`/`?am=` that the
//! caller answers with a redirect. They are only ever turned into CSS class
//! names on `<html>`; nothing about them is a credential.
//!
//! The view structs are built by the caller from an EXPLICIT field list
//! (title, id, date, summary): they have no `path`, no mount, no source
//! root, so nothing in a page can carry a filesystem location. That is the
//! structural half of "no `/srv/` string in any response"; the integration
//! tests pin the other half.
//!
//! Every link is relative and computed from `root`, the prefix that reaches
//! the token root from the URL being served ([`root_prefix`]), so a page
//! served at `/r/T`, `/r/T/` or any deeper path links correctly and the
//! token never has to be written into a page body (the one exception is the
//! slash-less home URL, whose root prefix is the token segment itself).

use kb_core::lists::ReadState;
use kb_core::reader_html::escape_text as escape;

/// Everything a page needs to build a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Links {
    root: String,
}

impl Links {
    pub fn new(root: String) -> Self {
        Self { root }
    }

    fn join(&self, tail: &str) -> String {
        let base = if self.root.is_empty() {
            "./"
        } else {
            &self.root
        };
        format!("{base}{tail}")
    }

    pub fn home(&self) -> String {
        self.join("")
    }
    pub fn kb(&self, kb: &str) -> String {
        self.join(&format!("k/{kb}/"))
    }
    pub fn search(&self, kb: &str) -> String {
        self.join(&format!("k/{kb}/search"))
    }
    pub fn doc(&self, kb: &str, id: &str) -> String {
        self.join(&format!("k/{kb}/d/{id}"))
    }
    /// One page of a document, counted from 1.
    pub fn doc_page(&self, kb: &str, id: &str, page: usize) -> String {
        format!("{}?p={page}", self.doc(kb, id))
    }
    pub fn contents(&self, kb: &str, id: &str) -> String {
        format!("{}/contents", self.doc(kb, id))
    }
    pub fn comments(&self, kb: &str, id: &str) -> String {
        format!("{}/comments", self.doc(kb, id))
    }
    /// The comments of one section, by its number in the document (from 1).
    pub fn section_comments(&self, kb: &str, id: &str, section: usize) -> String {
        format!("{}?s={section}", self.comments(kb, id))
    }
    /// Search in every collection of the link.
    pub fn search_all(&self) -> String {
        self.join("search")
    }
    pub fn my_comments(&self) -> String {
        self.join("comments")
    }
}

/// The relative prefix that leads from the URL at `path` (`/r/<token>...`)
/// back to `/r/<token>/`.
///
/// `/r/T/` and `/r/T/k/x/` are directories (`../` per level below the token
/// root); `/r/T` and `/r/T/k/x` are not, so their base directory is one level
/// up and the prefix differs. Only the bare `/r/T` has to name the token
/// itself, because its base directory is `/r/`.
pub fn root_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/r/")?;
    let trailing = rest.ends_with('/');
    let trimmed = rest.trim_end_matches('/');
    let token = trimmed.split('/').next().filter(|t| !t.is_empty())?;
    let segs = trimmed.split('/').count();
    let dir_segs = if trailing { segs } else { segs - 1 };
    Some(if dir_segs == 0 {
        format!("{token}/")
    } else {
        "../".repeat(dir_segs - 1)
    })
}

/// Display preferences of the device, from the `kbr_view` cookie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    /// 1..=5, default 3.
    pub size: u8,
    pub article: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            size: 3,
            article: false,
        }
    }
}

impl Prefs {
    pub const COOKIE: &'static str = "kbr_view";

    /// Strict grammar, exactly four bytes: `f<1-5>a<0|1>`.
    pub fn from_cookie_value(v: &str) -> Option<Prefs> {
        let b = v.as_bytes();
        if b.len() != 4 || b[0] != b'f' || b[2] != b'a' {
            return None;
        }
        let size = match b[1] {
            d @ b'1'..=b'5' => d - b'0',
            _ => return None,
        };
        let article = match b[3] {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        Some(Prefs { size, article })
    }

    /// The first `kbr_view=` pair of any `Cookie` header; anything that does
    /// not match the grammar is the default. Read for display only: the gate
    /// never looks at it.
    pub fn from_headers(h: &axum::http::HeaderMap) -> Prefs {
        for v in h.get_all(axum::http::header::COOKIE) {
            let Ok(v) = v.to_str() else { continue };
            for pair in v.split(';') {
                if let Some(val) = pair.trim().strip_prefix("kbr_view=") {
                    return Prefs::from_cookie_value(val).unwrap_or_default();
                }
            }
        }
        Prefs::default()
    }

    pub fn cookie_value(&self) -> String {
        format!("f{}a{}", self.size, u8::from(self.article))
    }

    /// The full `Set-Cookie` value. Host-only (no `Domain`) and scoped to
    /// `/r/` rather than to the token path, so the token never has to be
    /// written into a header and the preference survives a re-issued link.
    /// No `Secure`, on purpose: the value is a display preference with no
    /// authority and no secret, and `Secure` would make it vanish silently on
    /// any plain-http test rig.
    ///
    /// `framed` (`[reader] frame_ancestors` is set) is the exception: in a
    /// frame on another site a `Lax` cookie is neither kept nor sent, so the
    /// cookie is `SameSite=None`, which browsers accept only with `Secure`.
    pub fn set_cookie(&self, framed: bool) -> String {
        format!(
            "{}={}; Path=/r/; Max-Age=31536000; HttpOnly; {}",
            Self::COOKIE,
            self.cookie_value(),
            if framed {
                "Secure; SameSite=None"
            } else {
                "SameSite=Lax"
            }
        )
    }

    /// ` class="f3"` or ` class="f3 am"`; `am` only on the document page.
    pub fn html_class(&self, doc_page: bool) -> String {
        if doc_page && self.article {
            format!(" class=\"f{} am\"", self.size)
        } else {
            format!(" class=\"f{}\"", self.size)
        }
    }

    fn is_article(&self, doc_page: bool) -> bool {
        doc_page && self.article
    }
}

/// A requested change, parsed from the query string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PrefChange {
    pub size: Option<u8>,
    pub article: Option<bool>,
    pub at_end: bool,
}

impl PrefChange {
    /// `fs=1..5`, `am=0|1`, `at=end`. An out-of-range or malformed value is
    /// treated as absent. `None` when neither a valid `fs` nor a valid `am`
    /// is present.
    pub fn from_query(q: Option<&str>) -> Option<PrefChange> {
        let q = q?;
        let mut c = PrefChange::default();
        let (mut seen_fs, mut seen_am) = (false, false);
        for (k, v) in form_urlencoded::parse(q.as_bytes()) {
            match &*k {
                "fs" if !seen_fs => {
                    seen_fs = true;
                    if let [d @ b'1'..=b'5'] = v.as_bytes() {
                        c.size = Some(d - b'0');
                    }
                }
                "am" if !seen_am => {
                    seen_am = true;
                    c.article = match &*v {
                        "0" => Some(false),
                        "1" => Some(true),
                        _ => None,
                    };
                }
                "at" if &*v == "end" => c.at_end = true,
                _ => {}
            }
        }
        (c.size.is_some() || c.article.is_some()).then_some(c)
    }

    pub fn apply(&self, cur: Prefs) -> Prefs {
        Prefs {
            size: self.size.unwrap_or(cur.size),
            article: self.article.unwrap_or(cur.article),
        }
    }
}

/// How far one document has been read, for a link that may show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub state: ReadState,
    /// 0..=100, by words.
    pub pct: u8,
    /// The file is newer than the last time it was open.
    pub changed: bool,
    pub minutes_left: Option<u32>,
    /// `(page, pages)`, both from 1, when the page of the place is known.
    pub page: Option<(usize, usize)>,
}

impl Progress {
    /// "Unread", "40%", "Read", each with ", changed" when it applies.
    fn label(&self) -> String {
        let state = match self.state {
            ReadState::Unread => "Unread".to_string(),
            ReadState::InProgress => format!("{}%", self.pct),
            ReadState::Read => "Read".to_string(),
        };
        if self.changed {
            format!("{state}, changed")
        } else {
            state
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocEntry {
    pub kb: String,
    pub id: String,
    pub title: String,
    /// Unix seconds, shown as a date.
    pub mtime: Option<i64>,
    pub summary: Option<String>,
    /// Present only when the link may show what has been read here.
    pub progress: Option<Progress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KbEntry {
    pub name: String,
    pub count: usize,
    /// Documents not begun, when the link may show it.
    pub unread: Option<usize>,
}

/// An answer to one of my comments that I have not seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerEntry {
    pub kb: String,
    pub id: String,
    pub comment_id: String,
    /// The start of my own comment, which is what I recognise it by.
    pub about: String,
    pub who: String,
    pub date: String,
}

/// The part of Home that needs the reading grant.
#[derive(Debug, Clone, Default)]
pub struct HomeReading {
    pub going_on: Vec<DocEntry>,
    pub answers: Vec<AnswerEntry>,
    pub fresh: Vec<DocEntry>,
}

#[derive(Debug, Clone, Default)]
pub struct HomeView {
    pub kbs: Vec<KbEntry>,
    pub recent: Vec<DocEntry>,
    pub reading: Option<HomeReading>,
    /// The number of new answers, when the link may comment somewhere.
    pub my_comments: Option<usize>,
}

/// The filter of a collection's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    Unread,
    Started,
    Read,
    Changed,
}

impl Show {
    pub const EVERY: [Show; 5] = [
        Show::All,
        Show::Unread,
        Show::Started,
        Show::Read,
        Show::Changed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Show::All => "all",
            Show::Unread => "unread",
            Show::Started => "started",
            Show::Read => "read",
            Show::Changed => "changed",
        }
    }

    pub fn parse(s: &str) -> Option<Show> {
        Show::EVERY.into_iter().find(|f| f.as_str() == s)
    }

    fn label(self) -> &'static str {
        match self {
            Show::All => "All",
            Show::Unread => "Unread",
            Show::Started => "Started",
            Show::Read => "Read",
            Show::Changed => "Changed",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ListView {
    pub kb: String,
    pub entries: Vec<DocEntry>,
    /// 1-based.
    pub page: usize,
    pub pages: usize,
    pub total: usize,
    /// The filter in use; `None` when the link may not show what is read.
    pub show: Option<Show>,
    /// The tag the list is cut to.
    pub tag: Option<String>,
    /// The tags offered, most used first, with their number of documents.
    pub tags: Vec<(String, usize)>,
}

/// The hits in one collection.
#[derive(Debug, Clone)]
pub struct SearchGroup {
    pub kb: String,
    pub hits: Vec<DocEntry>,
}

#[derive(Debug, Clone)]
pub struct SearchView {
    /// The one collection searched, or `None` for all of the link's.
    pub kb: Option<String>,
    pub q: String,
    pub groups: Vec<SearchGroup>,
    /// See [`HomeView::my_comments`]; used only when `kb` is `None`.
    pub my_comments: Option<usize>,
}

/// What the document page shows and offers when the link may keep the place.
#[derive(Debug, Clone)]
pub struct DocReading {
    pub state: ReadState,
    /// The file is newer than the last time the document was opened, as in
    /// [`Progress::changed`].
    pub changed: bool,
    /// The furthest page, when it is after this one.
    pub furthest: Option<usize>,
    /// Short name of the file version the page was cut from.
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct DocView {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub mtime: Option<i64>,
    /// Already-sanitised page fragment (from `kb_core::reader_pages`).
    pub body_html: String,
    /// 1-based.
    pub page: usize,
    pub pages: usize,
    /// The share of the document before this page, 0..=100, by words.
    pub pct: u8,
    pub contents: bool,
    pub reading: Option<DocReading>,
    /// Open comments; present only for a token that holds the comments grant.
    pub comments: Option<usize>,
    pub notice: Option<String>,
}

/// One heading of a document, for the contents page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentsRow {
    pub text: String,
    /// 1..=3.
    pub level: u8,
    /// 1-based.
    pub page: usize,
    /// The id of the heading on its page.
    pub anchor: String,
    /// The place is in this section.
    pub here: bool,
}

#[derive(Debug, Clone)]
pub struct ContentsView {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub pages: usize,
    pub rows: Vec<ContentsRow>,
}

/// One comment, as shown. Plain strings, already redacted; escaped at render.
#[derive(Debug, Clone, Default)]
pub struct CommentView {
    pub id: String,
    pub who: String,
    pub date: String,
    pub on: Option<String>,
    pub quote: Option<String>,
    pub body: String,
    pub replies: Vec<ReplyView>,
    pub attachments: usize,
    pub resolved: bool,
    /// Written by the person who holds the link: may be resolved and reopened.
    pub own: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ReplyView {
    pub who: String,
    pub date: String,
    pub quote: Option<String>,
    pub body: String,
    /// An answer by somebody else that has not been seen yet.
    pub new: bool,
}

/// The values of the comment form, kept when a submit is refused.
#[derive(Debug, Clone, Default)]
pub struct FormView {
    pub text: String,
    pub quote: String,
    /// The section the comment is about; `None` = the whole document.
    pub section: Option<FormSection>,
}

/// A section as the comment form carries it: by number, never by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormSection {
    /// From 1.
    pub number: usize,
    pub text: String,
    /// The file version the number belongs to.
    pub version: String,
}

/// The notice after a write, with the comment it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub comment_id: String,
    pub reply: bool,
}

impl Saved {
    fn notice(&self) -> &'static str {
        if self.reply {
            "<p class=\"note\">Your reply was saved.</p>\n"
        } else {
            "<p class=\"note\">Your comment was saved.</p>\n"
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CommentsView {
    pub open: Vec<CommentView>,
    pub resolved: Vec<CommentView>,
    /// The true number of open PUBLIC comments, before the display cap cut
    /// `open`; 0 means "not counted" and [`CommentsView::open_total`] falls
    /// back to the list length.
    pub open_count: usize,
    /// Comments left out of the two lists by the display cap.
    pub more: usize,
    /// What was saved just now (verified by the caller); the notice is drawn
    /// inside that card.
    pub sent: Option<Saved>,
    /// The attribution shown under the form.
    pub as_user: String,
    /// The document's own relative URL, which every form action starts with.
    pub doc: String,
    pub form: FormView,
    /// The store could not be read: no list, no claim about its content.
    pub unavailable: bool,
}

impl CommentsView {
    /// `(shown, total)` open comments: the list may be capped, the total is
    /// the real count (never smaller than the list).
    pub fn open_total(&self) -> (usize, usize) {
        let shown = self.open.len();
        (shown, self.open_count.max(shown))
    }
}

/// The comments page of one document, whole or cut to one section.
#[derive(Debug, Clone, Default)]
pub struct DocCommentsView {
    pub kb: String,
    pub id: String,
    pub title: String,
    /// The page of the document to go back to, from 1.
    pub back: usize,
    /// The list is cut to the section of the form.
    pub section_only: bool,
    pub comments: CommentsView,
}

/// One of my threads, with the document it is about.
#[derive(Debug, Clone, Default)]
pub struct MineEntry {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub card: CommentView,
}

#[derive(Debug, Clone, Default)]
pub struct MineView {
    pub entries: Vec<MineEntry>,
    /// New answers; `None` when the link may not keep what was seen.
    pub new: Option<usize>,
    /// Threads left out by the display cap.
    pub more: usize,
}

/// "5", or "100 of 137" when the display cap cut the list.
fn count_label(shown: usize, total: usize) -> String {
    if total > shown {
        format!("{shown} of {total}")
    } else {
        shown.to_string()
    }
}

/// The form a refused submit came from.
#[derive(Debug, Clone)]
pub enum RefusedForm {
    Comment(FormView),
    Reply { comment_id: String, text: String },
}

/// A refused comment or reply, shown to a token that holds the grant.
#[derive(Debug, Clone)]
pub struct CommentErrorView {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub message: String,
    pub as_user: String,
    /// `None` when re-showing the form makes no sense (413).
    pub form: Option<RefusedForm>,
}

const STYLE: &str = concat!(
    "<style>",
    "html{font-size:20px;background:#fff;-webkit-text-size-adjust:100%;text-size-adjust:100%}\n",
    "html.f1{font-size:16px}\n",
    "html.f2{font-size:18px}\n",
    "html.f3{font-size:20px}\n",
    "html.f4{font-size:23px}\n",
    "html.f5{font-size:27px}\n",
    "body{font-family:Georgia,'Times New Roman',serif;font-size:1rem;line-height:1.5;color:#000;background:#fff;margin:0;padding:14px 18px;overflow-wrap:break-word;word-wrap:break-word}\n",
    "a{color:#000;text-decoration:underline}\n",
    "h1{font-size:1.4rem;line-height:1.2;margin:0 0 8px}\n",
    "h2{font-size:1.15rem;margin:22px 0 8px}\n",
    "h3,h4,h5,h6{font-size:1rem;margin:18px 0 6px}\n",
    "nav{border-bottom:2px solid #000;padding-bottom:8px;margin-bottom:16px;font-size:.9rem}\n",
    "nav a{display:inline-block;min-height:44px;line-height:44px;margin-right:16px}\n",
    "ul.l{list-style:none;margin:0;padding:0}\n",
    "ul.l li{padding:10px 0;border-bottom:1px solid #000}\n",
    ".sub{display:block;font-size:.8rem;overflow-wrap:break-word;word-wrap:break-word}\n",
    "table{border-collapse:collapse;margin:10px 0}\n",
    ".doc table{display:block;max-width:100%;overflow-x:auto}\n",
    "pre code{font-size:inherit}\n",
    "th,td{border:1px solid #000;padding:4px 8px;text-align:left;vertical-align:top}\n",
    "pre{white-space:pre-wrap;word-wrap:break-word;border:1px solid #000;padding:8px;font-size:.8rem}\n",
    "code{font-family:Courier,monospace;font-size:.85rem}\n",
    "blockquote{border-left:4px solid #000;margin:10px 0;padding-left:14px}\n",
    "img{max-width:100%;height:auto}\n",
    ".pager{margin:18px 0}\n",
    ".pager a{display:inline-block;border:2px solid #000;padding:8px 16px;margin-right:12px;text-decoration:none}\n",
    "input[type=text]{box-sizing:border-box;min-height:44px;font-size:1rem;width:62%;border:2px solid #000;padding:6px;background:#fff;color:#000}\n",
    "button{min-height:44px;font-size:1rem;border:2px solid #000;background:#fff;color:#000;padding:6px 14px}\n",
    ".empty{font-style:italic}\n",
    "/* view controls: fixed px on purpose, so the strip never grows with the text size */\n",
    ".vw{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:16px;line-height:1;margin:0 0 12px}\n",
    ".vw a,.vw .cur{display:inline-block;box-sizing:border-box;min-width:44px;height:44px;line-height:40px;padding:0 4px;margin:0 6px 6px 0;border:2px solid #000;background:#fff;color:#000;text-align:center;text-decoration:none;vertical-align:middle}\n",
    ".vw .cur{background:#000;color:#fff}\n",
    ".vw .t{padding:0 12px}\n",
    ".vw .lab{display:inline-block;height:44px;line-height:44px;margin:0 10px 6px 0;vertical-align:middle}\n",
    ".vw .s1{font-size:13px}\n",
    ".vw .s2{font-size:15px}\n",
    ".vw .s3{font-size:18px}\n",
    ".vw .s4{font-size:21px}\n",
    ".vw .s5{font-size:25px}\n",
    ".vw.end{border-top:2px solid #000;margin:28px 0 0;padding-top:12px}\n",
    ".vw.min{text-align:right;margin:0 0 4px}\n",
    ".vw.min a{min-width:0;border:0;padding:0 0 0 18px;margin:0;line-height:44px;font-size:15px;text-decoration:underline}\n",
    "/* article view (document page only) */\n",
    "html.am body{font-family:Bookerly,Georgia,'Iowan Old Style','Palatino Linotype','Times New Roman',serif;line-height:1.62;max-width:33em;margin:0 auto;padding:6px 26px 40px;text-rendering:optimizeLegibility;-webkit-hyphens:auto;hyphens:auto;overflow-wrap:break-word;word-wrap:break-word}\n",
    "html.am h1{font-size:1.6rem;line-height:1.2;margin:14px 0 20px}\n",
    "html.am .doc p{margin:0 0 .85em}\n",
    "html.am .doc h2{font-size:1.25rem;line-height:1.25;margin:1.7em 0 .5em}\n",
    "html.am .doc h3,html.am .doc h4,html.am .doc h5,html.am .doc h6{font-size:1.05rem;line-height:1.3;margin:1.4em 0 .4em}\n",
    "html.am .doc li{margin:0 0 .3em}\n",
    "html.am .doc blockquote{margin:1em 0;padding-left:16px}\n",
    "html.am .doc pre{font-size:.75rem;line-height:1.4;-webkit-hyphens:none;hyphens:none}\n",
    "html.am .doc table{font-size:.85rem}\n",
    "html.am .doc img{display:block;margin:1em auto}\n",
    "/* comments */\n",
    ".cm{border-top:2px solid #000;margin:28px 0 0;padding-top:4px}\n",
    ".cm h2{margin:14px 0 10px}\n",
    ".cm h3{margin:22px 0 4px}\n",
    ".c{border:2px solid #000;padding:10px 12px;margin:0 0 14px;overflow-wrap:break-word;word-wrap:break-word}\n",
    ".c-m{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.8rem;line-height:1.3;margin:0 0 6px}\n",
    ".c-q{font-style:italic;margin:0 0 8px}\n",
    ".c-b{white-space:pre-wrap;overflow-wrap:break-word;word-wrap:break-word;margin:0}\n",
    ".c-r{border-top:2px solid #000;margin:10px 0 0 18px;padding-top:8px}\n",
    ".cm details{margin:0 0 14px}\n",
    ".cm summary{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.9rem;line-height:44px;min-height:44px}\n",
    ".note{border:2px solid #000;padding:10px 12px;margin:0 0 14px;font-weight:bold;overflow-wrap:break-word;word-wrap:break-word}\n",
    ".jump{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.9rem;margin:0 0 12px}\n",
    ".jump a{display:inline-block;min-height:44px;line-height:44px;margin-right:18px}\n",
    ".cf label{display:block;font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.8rem;margin:12px 0 4px}\n",
    ".cf textarea{display:block;box-sizing:border-box;width:100%;font-family:inherit;font-size:1rem;line-height:1.4;border:2px solid #000;border-radius:0;padding:8px;background:#fff;color:#000;-webkit-appearance:none;appearance:none;resize:vertical}\n",
    ".cf button{min-height:48px;padding:8px 20px;margin:12px 0 6px}\n",
    ".act form{display:inline-block;margin:10px 12px 0 0}\n",
    ".new{border:2px solid #000;padding:0 6px;margin-left:8px}\n",
    "/* reading: state in lists, filters, the page line and the page buttons */\n",
    ".st{float:right;margin:0 0 4px 14px;font-size:.8rem}\n",
    ".fl{font-size:.9rem;margin:0 0 8px;overflow-wrap:break-word;word-wrap:break-word}\n",
    ".fl a,.fl b{display:inline-block;min-height:44px;line-height:44px;min-width:44px;margin-right:12px}\n",
    ".fl b{border-bottom:4px solid #000;line-height:40px}\n",
    ".pl{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.8rem;line-height:44px;margin:0 0 10px}\n",
    ".pl a{display:inline-block;min-height:44px;margin-left:18px}\n",
    ".hc{font-family:'Amazon Ember',Helvetica,Arial,sans-serif;font-size:.8rem;text-align:right;margin:0 0 10px}\n",
    ".hc a{display:inline-block;min-height:44px;line-height:44px;margin-left:14px}\n",
    ".turn{border-top:2px solid #000;margin:28px 0 0;padding-top:14px;overflow:hidden}\n",
    ".turn form,.mark form{display:inline;margin:0}\n",
    ".turn .nx{float:right}\n",
    ".turn a,.turn button{display:inline-block;box-sizing:border-box;min-height:56px;min-width:132px;font-family:inherit;font-size:1rem;line-height:1.2;border:2px solid #000;background:#fff;color:#000;padding:15px 18px;text-align:center;text-decoration:none}\n",
    ".mark{margin:12px 0 0}\n",
    ".mark button{font-family:inherit;font-size:.9rem}\n",
    ".toc li{padding:0}\n",
    ".toc a{display:block;min-height:44px;line-height:1.3;padding:11px 0;box-sizing:border-box}\n",
    ".toc .l2 a{padding-left:22px}\n",
    ".toc .l3 a{padding-left:44px}\n",
    "</style>"
);

fn head(title: &str, p: Prefs, doc_page: bool) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"{}>\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta name=\"robots\" content=\"noindex, nofollow\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<title>{}</title>\n{STYLE}\n</head>\n<body>\n",
        p.html_class(doc_page),
        escape(title)
    )
}

const FOOT: &str = "</body>\n</html>\n";

/// Part of the revision of a kept copy. Raise it with every change to the
/// shell, the styles, the links or the forms of a document page: devices then
/// fetch their copies again.
pub const DOC_PAGE_REVISION: u32 = 1;

/// About the size of a page whose document part has `body` bytes. The styles
/// are most of the rest.
pub fn page_bytes(body: usize) -> usize {
    STYLE.len() + body
}

/// Which of the view-control strips to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strip {
    /// Home, list, search, stub, error pages: sizes only, after the content.
    Plain,
    /// Document page, normal view, after the text: sizes + "Article view".
    DocEnd,
    /// Document page, article view, after the text: sizes + "Exit article view".
    ArticleEnd,
}

fn query_href(here: &str, pairs: &[(&str, String)]) -> String {
    if pairs.is_empty() {
        return here.to_string();
    }
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    format!("{here}?{}", ser.finish())
}

fn href_with(here: &str, keep: &[(&str, String)], extra: &[(&str, String)]) -> String {
    let mut v: Vec<(&str, String)> = Vec::new();
    v.extend(keep.iter().cloned());
    v.extend(extra.iter().cloned());
    escape(&query_href(here, &v))
}

/// The one borderless link row at the top of a document page: "Contents"
/// (when the document has headings), "Text size" (jumps to the boxed strip
/// after the text), the view toggle, and "Comments (N)" when the token may see
/// them. Article view keeps only the size and the way out. Each link is at
/// least 44px tall.
fn doc_top_row(l: &Links, v: &DocView, keep: &[(&str, String)], article: bool) -> String {
    let here = l.doc(&v.kb, &v.id);
    let mut s = String::from("<div class=\"vw min\" id=\"kbr-view-top\">");
    if v.contents && !article {
        s.push_str(&format!(
            "<a href=\"{}\">Contents</a>",
            escape(&l.contents(&v.kb, &v.id))
        ));
    }
    s.push_str("<a href=\"#kbr-view\">Text size</a>");
    let (value, label) = if article {
        ("0", "Exit article view")
    } else {
        ("1", "Article view")
    };
    s.push_str(&format!(
        "<a href=\"{}\">{label}</a>",
        href_with(&here, keep, &[("am", value.to_string())])
    ));
    if let Some(n) = v.comments.filter(|_| !article) {
        s.push_str(&format!(
            "<a href=\"{}\">Comments ({n})</a>",
            escape(&l.comments(&v.kb, &v.id))
        ));
    }
    s.push_str("</div>\n");
    s
}

/// The size boxes and (per `kind`) the article toggle. `here` is the
/// canonical relative URL of the current page, `keep` the query pairs to
/// preserve (`page`, `q`). Absolute sizes, never +1/-1: one tap reaches any
/// size and a reload is idempotent.
pub fn view_strip(here: &str, keep: &[(&str, String)], p: Prefs, kind: Strip) -> String {
    let with = |extra: &[(&str, String)]| href_with(here, keep, extra);
    let mut s =
        String::from("<div class=\"vw end\" id=\"kbr-view\"><span class=\"lab\">Text size</span>");
    for n in 1..=5u8 {
        if n == p.size {
            s.push_str(&format!(
                "<span class=\"cur s{n}\" aria-current=\"true\" aria-label=\"Text size {n} of 5 (current)\">A</span>"
            ));
        } else {
            let extra = vec![("fs", n.to_string()), ("at", "end".to_string())];
            s.push_str(&format!(
                "<a class=\"s{n}\" href=\"{}\" aria-label=\"Text size {n} of 5\">A</a>",
                with(&extra)
            ));
        }
    }
    match kind {
        Strip::DocEnd => s.push_str(&format!(
            "<a class=\"t\" href=\"{}\">Article view</a>",
            with(&[("am", "1".to_string())])
        )),
        Strip::ArticleEnd => s.push_str(&format!(
            "<a class=\"t\" href=\"{}\">Exit article view</a>",
            with(&[("am", "0".to_string()), ("at", "end".to_string())])
        )),
        _ => {}
    }
    s.push_str("</div>\n");
    s
}

/// The links at the top of every page inside one collection.
fn nav(l: &Links, kb: &str) -> String {
    format!(
        "<nav><a href=\"{}\">Home</a><a href=\"{}\">{}</a><a href=\"{}\">Search</a></nav>\n",
        escape(&l.home()),
        escape(&l.kb(kb)),
        escape(kb),
        escape(&l.search(kb))
    )
}

/// The links at the top of every page that is not inside one collection.
/// `my_comments` is the number of new answers, or `None` for a link that may
/// not comment anywhere.
fn nav_all(l: &Links, my_comments: Option<usize>) -> String {
    let mut s = format!(
        "<nav><a href=\"{}\">Home</a><a href=\"{}\">Search</a>",
        escape(&l.home()),
        escape(&l.search_all())
    );
    if let Some(new) = my_comments {
        let count = if new > 0 {
            format!(" ({new} new)")
        } else {
            String::new()
        };
        s.push_str(&format!(
            "<a href=\"{}\">My comments{count}</a>",
            escape(&l.my_comments())
        ));
    }
    s.push_str("</nav>\n");
    s
}

fn date(ts: Option<i64>) -> String {
    ts.and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn title_or_untitled(title: &str) -> &str {
    if title.trim().is_empty() {
        "Untitled"
    } else {
        title
    }
}

/// How an entry is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    /// In a collection: date, summary.
    InCollection,
    /// Anywhere else: the collection, date, summary.
    Anywhere,
    /// Continue reading: the collection, the page and the time left.
    GoingOn,
}

fn entry_li(l: &Links, e: &DocEntry, row: Row) -> String {
    let mut s = String::from("<li>");
    if let Some(p) = &e.progress {
        s.push_str(&format!("<span class=\"st\">{}</span>", p.label()));
    }
    s.push_str(&format!(
        "<a href=\"{}\">{}</a>",
        escape(&l.doc(&e.kb, &e.id)),
        escape(title_or_untitled(&e.title))
    ));
    let mut sub: Vec<String> = Vec::new();
    if row != Row::InCollection {
        sub.push(escape(&e.kb));
    }
    if row == Row::GoingOn {
        if let Some((page, pages)) = e.progress.and_then(|p| p.page) {
            sub.push(format!("page {page} of {pages}"));
        }
    } else {
        let d = date(e.mtime);
        if !d.is_empty() {
            sub.push(d);
        }
    }
    if let Some(min) = e.progress.and_then(|p| p.minutes_left) {
        sub.push(format!("about {min} min left"));
    }
    if !sub.is_empty() {
        s.push_str(&format!("<span class=\"sub\">{}</span>", sub.join(" - ")));
    }
    if row == Row::GoingOn {
        s.push_str("</li>\n");
        return s;
    }
    if let Some(sum) = e
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|x| !x.is_empty())
    {
        let short: String = sum.chars().take(200).collect();
        s.push_str(&format!("<span class=\"sub\">{}</span>", escape(&short)));
    }
    s.push_str("</li>\n");
    s
}

fn entries(l: &Links, list: &[DocEntry], row: Row) -> String {
    let mut s = String::from("<ul class=\"l\">\n");
    for e in list {
        s.push_str(&entry_li(l, e, row));
    }
    s.push_str("</ul>\n");
    s
}

fn answer_li(l: &Links, a: &AnswerEntry) -> String {
    let anchor = if card_id_ok(&a.comment_id) {
        format!("#kbr-c-{}", a.comment_id)
    } else {
        String::new()
    };
    let sub = if a.date.is_empty() {
        escape(&a.who)
    } else {
        format!("{} - {}", escape(&a.who), escape(&a.date))
    };
    format!(
        "<li><a href=\"{}{anchor}\">\"{}\"</a><span class=\"sub\">{sub}</span></li>\n",
        escape(&l.comments(&a.kb, &a.id)),
        escape(&a.about)
    )
}

fn collections(l: &Links, kbs: &[KbEntry]) -> String {
    let mut s = String::from("<h2>Collections</h2>\n");
    if kbs.is_empty() {
        s.push_str("<p class=\"empty\">Nothing is shared on this link.</p>\n");
        return s;
    }
    s.push_str("<ul class=\"l\">\n");
    for k in kbs {
        let unread = k
            .unread
            .map(|n| format!(", {n} unread"))
            .unwrap_or_default();
        s.push_str(&format!(
            "<li><a href=\"{}\">{}</a><span class=\"sub\">{} documents{unread}</span></li>\n",
            escape(&l.kb(&k.name)),
            escape(&k.name),
            k.count
        ));
    }
    s.push_str("</ul>\n");
    s
}

/// Home. With the reading grant it opens with what to go on with; without it
/// the newest documents follow the collections. A part with nothing in it is
/// left out.
pub fn render_home(l: &Links, p: Prefs, v: &HomeView) -> String {
    let mut out = head("Library", p, false);
    out.push_str(&nav_all(l, v.my_comments));
    out.push_str("<h1>Library</h1>\n");
    if let Some(r) = &v.reading {
        if !r.going_on.is_empty() {
            out.push_str("<h2>Continue reading</h2>\n");
            out.push_str(&entries(l, &r.going_on, Row::GoingOn));
        }
        if !r.answers.is_empty() {
            out.push_str("<h2>New answers</h2>\n<ul class=\"l\">\n");
            for a in &r.answers {
                out.push_str(&answer_li(l, a));
            }
            out.push_str("</ul>\n");
        }
        if !r.fresh.is_empty() {
            out.push_str("<h2>New since your last visit</h2>\n");
            out.push_str(&entries(l, &r.fresh, Row::Anywhere));
        }
    }
    out.push_str(&collections(l, &v.kbs));
    if v.reading.is_none() {
        out.push_str("<h2>Recent</h2>\n");
        if v.recent.is_empty() {
            out.push_str("<p class=\"empty\">Nothing yet.</p>\n");
        } else {
            out.push_str(&entries(l, &v.recent, Row::Anywhere));
        }
    }
    out.push_str(&view_strip(&l.home(), &[], p, Strip::Plain));
    out.push_str(FOOT);
    out
}

fn search_form(action: &str, q: &str) -> String {
    format!(
        "<form method=\"get\" action=\"{}\"><input type=\"text\" name=\"q\" value=\"{}\" maxlength=\"200\"> <button type=\"submit\">Search</button></form>\n",
        escape(action),
        escape(q)
    )
}

/// The query pairs that name this list, without its page number.
fn list_query(show: Show, tag: Option<&str>) -> Vec<(&'static str, String)> {
    let mut q = Vec::new();
    if show != Show::All {
        q.push(("show", show.as_str().to_string()));
    }
    if let Some(t) = tag {
        q.push(("tag", t.to_string()));
    }
    q
}

/// The filter row and the tag row above a collection's list.
fn list_filters(l: &Links, v: &ListView) -> String {
    let here = l.kb(&v.kb);
    let tag = v.tag.as_deref();
    let mut s = String::new();
    if let Some(current) = v.show {
        s.push_str("<p class=\"fl\">");
        for f in Show::EVERY {
            if f == current {
                s.push_str(&format!("<b>{}</b>", f.label()));
            } else {
                s.push_str(&format!(
                    "<a href=\"{}\">{}</a>",
                    escape(&query_href(&here, &list_query(f, tag))),
                    f.label()
                ));
            }
        }
        s.push_str("</p>\n");
    }
    let show = v.show.unwrap_or_default();
    if let Some(t) = tag {
        s.push_str(&format!(
            "<p class=\"fl\">Tag: <b>{}</b><a href=\"{}\">All tags</a></p>\n",
            escape(t),
            escape(&query_href(&here, &list_query(show, None)))
        ));
    } else if !v.tags.is_empty() {
        s.push_str("<p class=\"fl\">Tags: ");
        for (t, n) in &v.tags {
            s.push_str(&format!(
                "<a href=\"{}\">{} ({n})</a>",
                escape(&query_href(&here, &list_query(show, Some(t)))),
                escape(t)
            ));
        }
        s.push_str("</p>\n");
    }
    s
}

pub fn render_list(l: &Links, p: Prefs, v: &ListView) -> String {
    let mut out = head(&v.kb, p, false);
    out.push_str(&nav(l, &v.kb));
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.kb)));
    out.push_str(&search_form(&l.search(&v.kb), ""));
    out.push_str(&list_filters(l, v));
    out.push_str(&format!(
        "<p>{} documents, page {} of {}</p>\n",
        v.total,
        v.page,
        v.pages.max(1)
    ));
    if v.entries.is_empty() {
        out.push_str("<p class=\"empty\">No documents on this page.</p>\n");
    } else {
        out.push_str(&entries(l, &v.entries, Row::InCollection));
    }
    let here = l.kb(&v.kb);
    let name = list_query(v.show.unwrap_or_default(), v.tag.as_deref());
    let page_href = |n: usize| href_with(&here, &name, &[("page", n.to_string())]);
    out.push_str("<div class=\"pager\">");
    if v.page > 1 {
        out.push_str(&format!(
            "<a href=\"{}\">Previous</a>",
            page_href(v.page - 1)
        ));
    }
    if v.page < v.pages {
        out.push_str(&format!("<a href=\"{}\">Next</a>", page_href(v.page + 1)));
    }
    out.push_str("</div>\n");
    let mut keep: Vec<(&str, String)> = name.clone();
    if v.page > 1 {
        keep.push(("page", v.page.to_string()));
    }
    out.push_str(&view_strip(&here, &keep, p, Strip::Plain));
    out.push_str(FOOT);
    out
}

/// Search in one collection, or in all of the link's with the hits of each
/// under its own heading: the indexes score separately, so the hits of two
/// collections have no common order.
pub fn render_search(l: &Links, p: Prefs, v: &SearchView) -> String {
    let (heading, here, place) = match &v.kb {
        Some(kb) => (format!("Search {kb}"), l.search(kb), "this collection"),
        None => ("Search".to_string(), l.search_all(), "all collections"),
    };
    let mut out = head(&heading, p, false);
    match &v.kb {
        Some(kb) => out.push_str(&nav(l, kb)),
        None => out.push_str(&nav_all(l, v.my_comments)),
    }
    out.push_str(&format!("<h1>{}</h1>\n", escape(&heading)));
    out.push_str(&search_form(&here, &v.q));
    if v.q.trim().is_empty() {
        out.push_str(&format!(
            "<p class=\"empty\">Type a word to search {place}.</p>\n"
        ));
    } else if v.groups.iter().all(|g| g.hits.is_empty()) {
        out.push_str(
            "<p class=\"empty\">No matches. Every word must appear on the page: use exact words, two to four specific ones.</p>\n",
        );
    } else {
        for g in v.groups.iter().filter(|g| !g.hits.is_empty()) {
            if v.kb.is_none() {
                out.push_str(&format!("<h2>{}</h2>\n", escape(&g.kb)));
            }
            out.push_str(&entries(l, &g.hits, Row::InCollection));
        }
    }
    let keep: Vec<(&str, String)> = if v.q.trim().is_empty() {
        vec![]
    } else {
        vec![("q", v.q.clone())]
    };
    out.push_str(&view_strip(&here, &keep, p, Strip::Plain));
    out.push_str(FOOT);
    out
}

/// Whether the sanitised body already carries its own `<h1`. Escaped text
/// (`&lt;h1`) and code samples never match: only a real start tag does.
fn body_has_h1(body: &str) -> bool {
    let b = body.as_bytes();
    let mut i = 0;
    while i + 3 < b.len() {
        if b[i] == b'<'
            && (b[i + 1] | 0x20) == b'h'
            && b[i + 2] == b'1'
            && matches!(b[i + 3], b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')
        {
            return true;
        }
        i += 1;
    }
    false
}

/// A page with the way to comment on a section after that section's text.
///
/// `marks` are `(byte offset in html, section index from 0)`, ascending;
/// `open` is the number of open comments per section index.
pub fn with_comment_lines(
    l: &Links,
    kb: &str,
    id: &str,
    html: &str,
    marks: &[(usize, usize)],
    open: &std::collections::HashMap<usize, usize>,
) -> String {
    let mut out = String::with_capacity(html.len() + marks.len() * 160);
    let mut at = 0;
    for &(offset, section) in marks {
        let Some(part) = html.get(at..offset) else {
            continue;
        };
        out.push_str(part);
        at = offset;
        let n = open.get(&section).copied().unwrap_or(0);
        out.push_str(&comment_here(l, kb, id, section + 1, n));
    }
    out.push_str(html.get(at..).unwrap_or_default());
    out
}

/// "2 comments", then "Comment here", for the section with this number (from 1).
fn comment_here(l: &Links, kb: &str, id: &str, section: usize, open: usize) -> String {
    let href = escape(&l.section_comments(kb, id, section));
    let count = match open {
        0 => String::new(),
        1 => format!("<a href=\"{href}\">1 comment</a> "),
        n => format!("<a href=\"{href}\">{n} comments</a> "),
    };
    format!("\n<p class=\"hc\">{count}<a href=\"{href}#kbr-comment-form\">Comment here</a></p>\n")
}

/// "Page 4 of 9 - 40%", or "- Read" once the document is, with the ways back
/// to the start and to the furthest page. Nothing for a document of one page
/// that keeps no place.
fn page_line(l: &Links, v: &DocView, article: bool) -> String {
    if v.pages <= 1 && v.reading.is_none() {
        return String::new();
    }
    let mut s = format!("<p class=\"pl\">Page {} of {}", v.page, v.pages);
    if is_done(v) {
        s.push_str(" - Read");
    } else if v.reading.is_some() {
        s.push_str(&format!(" - {}%", v.pct));
    }
    if !article {
        if v.page > 1 {
            s.push_str(&format!(
                "<a href=\"{}\">From the start</a>",
                escape(&l.doc_page(&v.kb, &v.id, 1))
            ));
        }
        if let Some(n) = v.reading.as_ref().and_then(|r| r.furthest) {
            s.push_str(&format!(
                "<a href=\"{}\">Furthest: page {n}</a>",
                escape(&l.doc_page(&v.kb, &v.id, n))
            ));
        }
    }
    s.push_str("</p>\n");
    s
}

fn hidden(name: &str, value: &str) -> String {
    format!(
        "<input type=\"hidden\" name=\"{name}\" value=\"{}\">",
        escape(value)
    )
}

/// The document has been read, in the version shown.
fn is_done(v: &DocView) -> bool {
    v.reading
        .as_ref()
        .is_some_and(|r| r.state == ReadState::Read && !r.changed)
}

/// The buttons after the text. With the reading grant Next and Finished are
/// forms that mark the page as read; without it Next is a plain link and
/// there is nothing to finish.
fn page_buttons(l: &Links, v: &DocView, article: bool) -> String {
    let done = is_done(v);
    let last = v.page >= v.pages;
    let mut s = String::new();
    if last && done {
        s.push_str("<p class=\"note\" id=\"kbr-end\">You have read this document.</p>\n");
    }
    let previous = if v.page > 1 {
        format!(
            "<a href=\"{}\">Previous</a>",
            escape(&l.doc_page(&v.kb, &v.id, v.page - 1))
        )
    } else {
        String::new()
    };
    let next = match &v.reading {
        Some(_) if last && done => format!(
            "<a class=\"nx\" href=\"{}\">Back to {}</a>",
            escape(&l.kb(&v.kb)),
            escape(&v.kb)
        ),
        Some(r) => format!(
            "<form class=\"nx\" method=\"post\" action=\"{}/turn\">{}{}<button type=\"submit\">{}</button></form>",
            escape(&l.doc(&v.kb, &v.id)),
            hidden("from", &v.page.to_string()),
            hidden("v", &r.version),
            if last { "Finished" } else { "Next" }
        ),
        None if !last => format!(
            "<a class=\"nx\" href=\"{}\">Next</a>",
            escape(&l.doc_page(&v.kb, &v.id, v.page + 1))
        ),
        None => String::new(),
    };
    if !previous.is_empty() || !next.is_empty() {
        s.push_str(&format!("<div class=\"turn\">{previous}{next}</div>\n"));
    }
    if let Some(r) = v.reading.as_ref().filter(|_| !article) {
        let (to, label) = if r.state == ReadState::Read {
            ("unread", "Mark as unread")
        } else {
            ("read", "Mark as read")
        };
        s.push_str(&format!(
            "<div class=\"mark\"><form method=\"post\" action=\"{}/mark\">{}{}<button type=\"submit\">{label}</button></form></div>\n",
            escape(&l.doc(&v.kb, &v.id)),
            hidden("to", to),
            hidden("from", &v.page.to_string())
        ));
    }
    s
}

pub fn render_doc(l: &Links, p: Prefs, v: &DocView) -> String {
    let article = p.is_article(true);
    let here = l.doc(&v.kb, &v.id);
    let keep: Vec<(&str, String)> = if v.pages > 1 {
        vec![("p", v.page.to_string())]
    } else {
        vec![]
    };
    let mut out = head(&v.title, p, true);
    if !article {
        out.push_str(&nav(l, &v.kb));
    }
    out.push_str(&doc_top_row(l, v, &keep, article));
    if let Some(n) = &v.notice {
        out.push_str(&format!("<p class=\"note\">{}</p>\n", escape(n)));
    }
    if v.page > 1 {
        if !article {
            out.push_str(&format!("<p class=\"sub\">{}</p>\n", escape(&v.title)));
        }
    } else {
        // The page title is drawn only when the body does not bring its own
        // `<h1` (a canonical artifact opens with a skip link and a header, so
        // "first node" is the wrong test).
        if !body_has_h1(&v.body_html) {
            out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
        }
        let d = date(v.mtime);
        if !article && !d.is_empty() {
            out.push_str(&format!("<p class=\"sub\">{d}</p>\n"));
        }
    }
    out.push_str(&page_line(l, v, article));
    if !article && v.reading.as_ref().is_some_and(|r| r.changed) {
        out.push_str("<p class=\"note\">Changed since you read it.</p>\n");
    }
    // A finished document opens here; its last page says the same at the end.
    if !article && v.page == 1 && v.pages > 1 && is_done(v) {
        out.push_str(&format!(
            "<p class=\"note\">You have read this document. <a href=\"{}#kbr-end\">Go to the end</a></p>\n",
            escape(&l.doc_page(&v.kb, &v.id, v.pages))
        ));
    }
    out.push_str("<div class=\"doc\">\n");
    out.push_str(&v.body_html);
    out.push_str("\n</div>\n");
    out.push_str(&page_buttons(l, v, article));
    out.push_str(&view_strip(
        &here,
        &keep,
        p,
        if article {
            Strip::ArticleEnd
        } else {
            Strip::DocEnd
        },
    ));
    out.push_str(FOOT);
    out
}

/// The headings of a document, each with the page it is on.
pub fn render_contents(l: &Links, p: Prefs, v: &ContentsView) -> String {
    let mut out = head(&format!("Contents - {}", v.title), p, false);
    out.push_str(&nav(l, &v.kb));
    out.push_str(&format!(
        "<h1>{}</h1>\n<h2>Contents</h2>\n",
        escape(&v.title)
    ));
    if v.rows.is_empty() {
        out.push_str("<p class=\"empty\">This document has no headings.</p>\n");
    } else {
        out.push_str("<ul class=\"l toc\">\n");
        for r in &v.rows {
            let page = if v.pages > 1 {
                format!("<span class=\"st\">page {}</span>", r.page)
            } else {
                String::new()
            };
            let here = if r.here { " <b>(you are here)</b>" } else { "" };
            out.push_str(&format!(
                "<li class=\"l{}\"><a href=\"{}#{}\">{page}{}{here}</a></li>\n",
                r.level.clamp(1, 3),
                escape(&l.doc_page(&v.kb, &v.id, r.page)),
                escape(&r.anchor),
                escape(title_or_untitled(&r.text))
            ));
        }
        out.push_str("</ul>\n");
    }
    out.push_str(&format!(
        "<p class=\"jump\"><a href=\"{}\">Back to the document</a></p>\n",
        escape(&l.doc(&v.kb, &v.id))
    ));
    out.push_str(&view_strip(&l.contents(&v.kb, &v.id), &[], p, Strip::Plain));
    out.push_str(FOOT);
    out
}

/// A document the reader will not show, with the reason in plain words.
pub fn render_doc_stub(
    l: &Links,
    p: Prefs,
    kb: &str,
    id: &str,
    title: &str,
    reason: &str,
) -> String {
    let mut out = head(title, p, false);
    out.push_str(&nav(l, kb));
    out.push_str(&format!("<h1>{}</h1>\n", escape(title)));
    out.push_str(&format!("<p class=\"empty\">{}</p>\n", escape(reason)));
    out.push_str(&view_strip(&l.doc(kb, id), &[], p, Strip::Plain));
    out.push_str(FOOT);
    out
}

fn card_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn meta_line(who: &str, date: &str, new: bool) -> String {
    let new = if new { " <b class=\"new\">NEW</b>" } else { "" };
    if date.is_empty() {
        format!("<p class=\"c-m\"><b>{}</b>{new}</p>", escape(who))
    } else {
        format!(
            "<p class=\"c-m\"><b>{}</b> - {}{new}</p>",
            escape(who),
            escape(date)
        )
    }
}

/// One thread. `doc` is the document's relative URL when the card may be
/// answered on this page.
fn comment_card(c: &CommentView, saved: Option<&Saved>, doc: Option<&str>) -> String {
    let mut s = String::from("<div class=\"c\"");
    if card_id_ok(&c.id) {
        s.push_str(&format!(" id=\"kbr-c-{}\"", escape(&c.id)));
    }
    s.push_str(">\n");
    if let Some(n) = saved {
        s.push_str(n.notice());
    }
    s.push_str(&meta_line(&c.who, &c.date, false));
    s.push('\n');
    if let Some(on) = c.on.as_deref().filter(|x| !x.is_empty()) {
        s.push_str(&format!("<p class=\"c-m\">On: {}</p>\n", escape(on)));
    }
    if let Some(q) = c.quote.as_deref().filter(|x| !x.is_empty()) {
        s.push_str(&format!(
            "<blockquote class=\"c-q\">{}</blockquote>\n",
            escape(q)
        ));
    }
    s.push_str(&format!("<p class=\"c-b\">{}</p>\n", escape(&c.body)));
    if c.attachments > 0 {
        s.push_str(&format!(
            "<p class=\"c-m\">({} attachment(s) not shown on this reader)</p>\n",
            c.attachments
        ));
    }
    for r in &c.replies {
        s.push_str("<div class=\"c-r\">");
        s.push_str(&meta_line(&r.who, &r.date, r.new));
        if let Some(q) = r.quote.as_deref().filter(|x| !x.is_empty()) {
            s.push_str(&format!(
                "<blockquote class=\"c-q\">{}</blockquote>",
                escape(q)
            ));
        }
        s.push_str(&format!("<p class=\"c-b\">{}</p></div>\n", escape(&r.body)));
    }
    if let Some(doc) = doc.filter(|_| card_id_ok(&c.id)) {
        s.push_str(&format!(
            "<details><summary>Reply</summary>\n{}</details>\n",
            reply_form(doc, &c.id, "")
        ));
        if c.own {
            let (to, label) = if c.resolved {
                ("open", "Reopen")
            } else {
                ("resolved", "Resolve")
            };
            s.push_str(&format!(
                "<div class=\"act\"><form method=\"post\" action=\"{}/comment/{}/status\">{}<button type=\"submit\">{label}</button></form></div>\n",
                escape(doc),
                escape(&c.id),
                hidden("to", to)
            ));
        }
    }
    s.push_str("</div>\n");
    s
}

fn reply_form(doc: &str, comment_id: &str, text: &str) -> String {
    format!(
        "<form class=\"cf\" method=\"post\" action=\"{}/comment/{}/reply\" accept-charset=\"utf-8\">\n\
<label>Your reply<textarea name=\"text\" rows=\"4\" maxlength=\"4000\" required>{}</textarea></label>\n\
<button type=\"submit\">Send reply</button>\n\
</form>\n",
        escape(doc),
        escape(comment_id),
        escape(text)
    )
}

fn comment_form(doc: &str, as_user: &str, f: &FormView) -> String {
    let (heading, section) = match &f.section {
        Some(s) => (
            format!("Add a comment on: {}", title_or_untitled(&s.text)),
            format!(
                "{}{}\n",
                hidden("s", &s.number.to_string()),
                hidden("v", &s.version)
            ),
        ),
        None => ("Add a comment".to_string(), String::new()),
    };
    format!(
        "<form class=\"cf\" id=\"kbr-comment-form\" method=\"post\" action=\"{}/comment\" accept-charset=\"utf-8\">\n\
<h3>{}</h3>\n{section}\
<label for=\"kbr-quote\">Passage you are commenting on (optional)</label>\n\
<textarea id=\"kbr-quote\" name=\"quote\" rows=\"2\" maxlength=\"500\">{}</textarea>\n\
<label for=\"kbr-text\">Your comment</label>\n\
<textarea id=\"kbr-text\" name=\"text\" rows=\"6\" maxlength=\"4000\" required>{}</textarea>\n\
<button type=\"submit\">Send comment</button>\n\
<p class=\"sub\">Sent as {}. Plain text, up to 4000 characters.</p>\n\
</form>\n",
        escape(doc),
        escape(&heading),
        escape(&f.quote),
        escape(&f.text),
        escape(as_user)
    )
}

fn render_comments(c: &CommentsView) -> String {
    let mut s = String::from("<section class=\"cm\" id=\"kbr-comments\">\n");
    let none = c.open.is_empty() && c.resolved.is_empty();
    if none {
        s.push_str("<h2>Comments</h2>\n");
    } else {
        let (shown, total) = c.open_total();
        s.push_str(&format!(
            "<h2>Comments ({} open)</h2>\n",
            count_label(shown, total)
        ));
    }
    // The notice lives inside the card the redirect lands on; when that card
    // is not drawn (display cap) it falls back to the top of the section.
    let saved_on = |x: &CommentView| c.sent.as_ref().filter(|n| n.comment_id == x.id);
    let drawn = c
        .open
        .iter()
        .chain(c.resolved.iter())
        .any(|x| saved_on(x).is_some());
    if let Some(n) = c.sent.as_ref().filter(|_| !drawn) {
        s.push_str(n.notice());
    }
    s.push_str("<p class=\"jump\"><a href=\"#kbr-comment-form\">Add a comment</a></p>\n");
    if c.unavailable {
        s.push_str("<p class=\"empty\">Comments cannot be shown right now.</p>\n");
    } else {
        for x in &c.open {
            s.push_str(&comment_card(x, saved_on(x), Some(&c.doc)));
        }
        if none {
            s.push_str("<p class=\"empty\">No comments yet.</p>\n");
        }
        if !c.resolved.is_empty() {
            s.push_str(&format!(
                "<details><summary>Resolved ({})</summary>\n",
                c.resolved.len()
            ));
            for x in &c.resolved {
                s.push_str(&comment_card(x, saved_on(x), Some(&c.doc)));
            }
            s.push_str("</details>\n");
        }
        if c.more > 0 {
            s.push_str(&format!(
                "<p class=\"sub\">{} more comments are not shown here.</p>\n",
                c.more
            ));
        }
    }
    s.push_str(&comment_form(&c.doc, &c.as_user, &c.form));
    s.push_str("</section>\n");
    s
}

/// The comments page of a document. Never in article view.
pub fn render_doc_comments(l: &Links, p: Prefs, v: &DocCommentsView) -> String {
    let mut out = head(&format!("Comments - {}", v.title), p, false);
    out.push_str(&nav(l, &v.kb));
    out.push_str(&format!(
        "<p class=\"jump\"><a href=\"{}\">Back to page {}</a>",
        escape(&l.doc_page(&v.kb, &v.id, v.back)),
        v.back
    ));
    if v.section_only {
        out.push_str(&format!(
            "<a href=\"{}\">All comments on this document</a>",
            escape(&l.comments(&v.kb, &v.id))
        ));
    }
    out.push_str("</p>\n");
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
    out.push_str(&render_comments(&v.comments));
    let keep: Vec<(&str, String)> = match &v.comments.form.section {
        Some(s) => vec![("s", s.number.to_string())],
        None => vec![],
    };
    out.push_str(&view_strip(
        &l.comments(&v.kb, &v.id),
        &keep,
        p,
        Strip::Plain,
    ));
    out.push_str(FOOT);
    out
}

/// My threads in every document of the link, with the answers I have not seen.
pub fn render_my_comments(l: &Links, p: Prefs, v: &MineView) -> String {
    let mut out = head("My comments", p, false);
    out.push_str(&nav_all(l, Some(v.new.unwrap_or(0))));
    out.push_str("<h1>My comments</h1>\n");
    if let Some(n) = v.new.filter(|n| *n > 0) {
        let answers = if n == 1 {
            "1 new answer".to_string()
        } else {
            format!("{n} new answers")
        };
        out.push_str(&format!(
            "<p>{answers}</p>\n<div class=\"mark\"><form method=\"post\" action=\"{}/seen\"><button type=\"submit\">Mark all as seen</button></form></div>\n",
            escape(&l.my_comments())
        ));
    }
    if v.entries.is_empty() {
        out.push_str("<p class=\"empty\">You have not written a comment yet.</p>\n");
    }
    for e in &v.entries {
        let anchor = if card_id_ok(&e.card.id) {
            format!("#kbr-c-{}", e.card.id)
        } else {
            String::new()
        };
        let resolved = if e.card.resolved { " - resolved" } else { "" };
        out.push_str(&format!(
            "<h2><a href=\"{}{anchor}\">{}</a></h2>\n<p class=\"sub\">{}{resolved}</p>\n",
            escape(&l.comments(&e.kb, &e.id)),
            escape(title_or_untitled(&e.title)),
            escape(&e.kb)
        ));
        out.push_str(&comment_card(&e.card, None, None));
    }
    if v.more > 0 {
        out.push_str(&format!(
            "<p class=\"sub\">{} older threads are not shown here.</p>\n",
            v.more
        ));
    }
    out.push_str(&view_strip(&l.my_comments(), &[], p, Strip::Plain));
    out.push_str(FOOT);
    out
}

/// The page for a refused comment submit. Never in article view.
pub fn render_comment_error(l: &Links, p: Prefs, v: &CommentErrorView) -> String {
    let mut p = p;
    p.article = false;
    let mut out = head(&v.title, p, false);
    out.push_str(&nav(l, &v.kb));
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
    out.push_str(&format!("<p class=\"note\">{}</p>\n", escape(&v.message)));
    let doc = l.doc(&v.kb, &v.id);
    if let Some(f) = &v.form {
        out.push_str("<section class=\"cm\" id=\"kbr-comments\">\n");
        out.push_str(&match f {
            RefusedForm::Comment(f) => comment_form(&doc, &v.as_user, f),
            RefusedForm::Reply { comment_id, text } => reply_form(&doc, comment_id, text),
        });
        out.push_str("</section>\n");
    }
    out.push_str(&format!(
        "<p class=\"jump\"><a href=\"{}\">Back to the comments</a></p>\n",
        escape(&l.comments(&v.kb, &v.id))
    ));
    out.push_str(FOOT);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kb: &str, id: &str, title: &str) -> DocEntry {
        DocEntry {
            kb: kb.into(),
            id: id.into(),
            title: title.into(),
            mtime: Some(1_700_000_000),
            summary: Some("a <b>summary</b>".into()),
            progress: None,
        }
    }

    fn progress(state: ReadState, pct: u8) -> Progress {
        Progress {
            state,
            pct,
            changed: false,
            minutes_left: None,
            page: None,
        }
    }

    #[test]
    fn root_prefix_covers_every_route_depth_with_and_without_slash() {
        // Home.
        assert_eq!(root_prefix("/r/TOK/").as_deref(), Some(""));
        assert_eq!(root_prefix("/r/TOK").as_deref(), Some("TOK/"));
        // Collection.
        assert_eq!(root_prefix("/r/TOK/k/a/").as_deref(), Some("../../"));
        assert_eq!(root_prefix("/r/TOK/k/a").as_deref(), Some("../"));
        // Search.
        assert_eq!(root_prefix("/r/TOK/k/a/search").as_deref(), Some("../../"));
        assert_eq!(
            root_prefix("/r/TOK/k/a/search/").as_deref(),
            Some("../../../")
        );
        // Document.
        assert_eq!(root_prefix("/r/TOK/k/a/d/ID").as_deref(), Some("../../../"));
        assert_eq!(
            root_prefix("/r/TOK/k/a/d/ID/").as_deref(),
            Some("../../../../")
        );
        assert_eq!(root_prefix("/other"), None);
        assert_eq!(root_prefix("/r/"), None);
    }

    #[test]
    fn links_are_relative_and_never_absolute() {
        let l = Links::new(String::new());
        assert_eq!(l.home(), "./");
        assert_eq!(l.kb("a"), "./k/a/");
        assert_eq!(l.doc("a", "ID"), "./k/a/d/ID");
        let l = Links::new("../../".into());
        assert_eq!(l.doc_page("a", "ID", 3), "../../k/a/d/ID?p=3");
        assert_eq!(l.search("a"), "../../k/a/search");
        assert_eq!(
            l.section_comments("a", "ID", 2),
            "../../k/a/d/ID/comments?s=2"
        );
    }

    #[test]
    fn pages_escape_every_dynamic_value_and_carry_no_script_or_base() {
        let l = Links::new(String::new());
        let hostile = "\"><script>alert(1)</script>";
        let home = render_home(
            &l,
            Prefs::default(),
            &HomeView {
                kbs: vec![KbEntry {
                    name: hostile.into(),
                    count: 3,
                    unread: Some(1),
                }],
                recent: vec![],
                reading: Some(HomeReading {
                    going_on: vec![entry(hostile, "ID", hostile)],
                    answers: vec![AnswerEntry {
                        kb: "k".into(),
                        id: "ID".into(),
                        comment_id: hostile.into(),
                        about: hostile.into(),
                        who: hostile.into(),
                        date: hostile.into(),
                    }],
                    fresh: vec![entry("k", "ID", hostile)],
                }),
                my_comments: Some(1),
            },
        );
        let recent = render_home(
            &l,
            Prefs::default(),
            &HomeView {
                recent: vec![entry("k", "ID", hostile)],
                ..Default::default()
            },
        );
        let list = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: hostile.into(),
                entries: vec![entry("k", "ID", hostile)],
                page: 2,
                pages: 3,
                total: 70,
                show: Some(Show::Unread),
                tag: None,
                tags: vec![(hostile.into(), 2)],
            },
        );
        let search = render_search(
            &l,
            Prefs::default(),
            &SearchView {
                kb: None,
                q: hostile.into(),
                groups: vec![SearchGroup {
                    kb: hostile.into(),
                    hits: vec![entry("k", "ID", hostile)],
                }],
                my_comments: None,
            },
        );
        let doc = render_doc(
            &l,
            Prefs::default(),
            &DocView {
                title: hostile.into(),
                notice: Some(hostile.into()),
                ..reading_view(2, 3, ReadState::InProgress)
            },
        );
        let contents = render_contents(
            &l,
            Prefs::default(),
            &ContentsView {
                kb: "k".into(),
                id: "ID".into(),
                title: hostile.into(),
                pages: 2,
                rows: vec![ContentsRow {
                    text: hostile.into(),
                    level: 1,
                    page: 2,
                    anchor: hostile.into(),
                    here: true,
                }],
            },
        );
        let mine = render_my_comments(
            &l,
            Prefs::default(),
            &MineView {
                entries: vec![MineEntry {
                    kb: hostile.into(),
                    id: "ID".into(),
                    title: hostile.into(),
                    card: hostile_comments().open.remove(0),
                }],
                new: Some(1),
                more: 3,
            },
        );
        let stub = render_doc_stub(&l, Prefs::default(), "k", "d", hostile, hostile);
        for (name, page) in [
            ("contents", contents),
            ("my comments", mine),
            ("recent", recent),
            ("home", home),
            ("list", list),
            ("search", search),
            ("doc", doc),
            ("stub", stub),
        ] {
            assert!(!page.contains("<script"), "{name}: {page}");
            assert!(!page.contains("<base"), "{name}");
            assert!(page.contains("name=\"robots\""), "{name}");
            assert!(page.contains("no-referrer"), "{name}");
            assert!(
                !page.contains("/srv/") && !page.contains("source_path"),
                "{name}"
            );
        }
    }

    #[test]
    fn list_pager_links_previous_and_next_only_where_they_exist() {
        let l = Links::new("../../".into());
        let mid = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: "a".into(),
                page: 2,
                pages: 3,
                total: 70,
                ..Default::default()
            },
        );
        assert!(mid.contains("../../k/a/?page=1"), "{mid}");
        assert!(mid.contains("../../k/a/?page=3"), "{mid}");
        let first = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: "a".into(),
                page: 1,
                pages: 3,
                total: 70,
                ..Default::default()
            },
        );
        assert!(!first.contains("Previous"));
        let last = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: "a".into(),
                page: 3,
                pages: 3,
                total: 70,
                ..Default::default()
            },
        );
        assert!(!last.contains("Next"));
    }

    #[test]
    fn a_filter_and_a_tag_stay_on_every_link_of_the_list() {
        let l = Links::new(String::new());
        let v = ListView {
            kb: "a".into(),
            page: 2,
            pages: 3,
            total: 70,
            show: Some(Show::Unread),
            tag: Some("ink".into()),
            ..Default::default()
        };
        let page = render_list(&l, Prefs::default(), &v);
        assert!(page.contains("<b>Unread</b>"), "{page}");
        for link in [
            "./k/a/?tag=ink\">All<",
            "./k/a/?show=read&amp;tag=ink\">Read<",
            "./k/a/?show=unread\">All tags<",
            "./k/a/?show=unread&amp;tag=ink&amp;page=3\">Next<",
            "./k/a/?show=unread&amp;tag=ink&amp;page=2&amp;fs=1&amp;at=end\"",
        ] {
            assert!(page.contains(link), "{link}: {page}");
        }
        // Without the reading grant there is no filter row at all.
        let plain = ListView {
            show: None,
            tag: None,
            ..v
        };
        let page = render_list(&l, Prefs::default(), &plain);
        assert!(
            !page.contains("Unread") && !page.contains("show="),
            "{page}"
        );
    }

    #[test]
    fn a_list_says_unread_the_percentage_or_read_and_what_changed() {
        let l = Links::new(String::new());
        let with = |p: Progress| DocEntry {
            progress: Some(p),
            ..entry("a", "ID", "T")
        };
        let v = ListView {
            kb: "a".into(),
            entries: vec![
                with(progress(ReadState::Unread, 0)),
                with(Progress {
                    minutes_left: Some(12),
                    ..progress(ReadState::InProgress, 40)
                }),
                with(Progress {
                    changed: true,
                    ..progress(ReadState::Read, 100)
                }),
            ],
            page: 1,
            pages: 1,
            total: 3,
            show: Some(Show::All),
            ..Default::default()
        };
        let page = render_list(&l, Prefs::default(), &v);
        for text in [
            "<span class=\"st\">Unread</span>",
            "<span class=\"st\">40%</span>",
            "2023-11-14 - about 12 min left",
            "<span class=\"st\">Read, changed</span>",
        ] {
            assert!(page.contains(text), "{text}: {page}");
        }
        // Without the grant nothing is said about reading.
        let bare = ListView {
            entries: vec![entry("a", "ID", "T")],
            show: None,
            ..v
        };
        let page = render_list(&l, Prefs::default(), &bare);
        assert!(!page.contains("class=\"st\""), "{page}");
    }

    #[test]
    fn home_opens_with_what_to_go_on_with_in_the_agreed_order() {
        let l = Links::new(String::new());
        let going = DocEntry {
            progress: Some(Progress {
                minutes_left: Some(12),
                page: Some((4, 9)),
                ..progress(ReadState::InProgress, 40)
            }),
            ..entry("a", "ID", "Half read")
        };
        let v = HomeView {
            kbs: vec![KbEntry {
                name: "a".into(),
                count: 214,
                unread: Some(37),
            }],
            recent: vec![],
            reading: Some(HomeReading {
                going_on: vec![going],
                answers: vec![AnswerEntry {
                    kb: "a".into(),
                    id: "ID".into(),
                    comment_id: "c_0123456789ab".into(),
                    about: "Is this right?".into(),
                    who: "Claude".into(),
                    date: "2026-12-22".into(),
                }],
                fresh: vec![entry("a", "N", "Brand new")],
            }),
            my_comments: Some(2),
        };
        let page = render_home(&l, Prefs::default(), &v);
        let mut at = 0;
        for text in [
            ">Search</a>",
            ">My comments (2 new)</a>",
            "<h2>Continue reading</h2>",
            "Half read",
            "a - page 4 of 9 - about 12 min left",
            "<h2>New answers</h2>",
            "./k/a/d/ID/comments#kbr-c-c_0123456789ab",
            "Claude - 2026-12-22",
            "<h2>New since your last visit</h2>",
            "Brand new",
            "<h2>Collections</h2>",
            "214 documents, 37 unread",
        ] {
            let found = page[at..].find(text);
            assert!(found.is_some(), "{text} missing or out of order: {page}");
            at += found.unwrap();
        }
        // Parts with nothing in them are left out, and so is the old list.
        let empty = HomeView {
            reading: Some(HomeReading::default()),
            my_comments: Some(0),
            ..v
        };
        let page = render_home(&l, Prefs::default(), &empty);
        for gone in ["Continue", "New answers", "New since", "Recent", "new)"] {
            assert!(!page.contains(gone), "{gone}: {page}");
        }
    }

    #[test]
    fn rendering_is_deterministic() {
        let l = Links::new(String::new());
        let v = HomeView {
            kbs: vec![KbEntry {
                name: "a".into(),
                count: 1,
                unread: None,
            }],
            recent: vec![entry("a", "ID", "T")],
            ..Default::default()
        };
        for size in 1..=5u8 {
            for article in [false, true] {
                let p = Prefs { size, article };
                assert_eq!(render_home(&l, p, &v), render_home(&l, p, &v));
            }
        }
    }

    fn all_prefs() -> Vec<Prefs> {
        let mut v = Vec::new();
        for size in 1..=5u8 {
            for article in [false, true] {
                v.push(Prefs { size, article });
            }
        }
        v
    }

    fn doc_view(body: &str) -> DocView {
        DocView {
            kb: "k".into(),
            id: "ID".into(),
            title: "Title".into(),
            mtime: Some(1_700_000_000),
            body_html: body.into(),
            page: 1,
            pages: 1,
            pct: 0,
            contents: false,
            reading: None,
            comments: None,
            notice: None,
        }
    }

    fn reading_view(page: usize, pages: usize, state: ReadState) -> DocView {
        DocView {
            page,
            pages,
            pct: 40,
            contents: true,
            reading: Some(DocReading {
                state,
                changed: false,
                furthest: None,
                version: "abcd1234".into(),
            }),
            ..doc_view("<p>text</p>")
        }
    }

    #[test]
    fn next_is_a_form_with_the_grant_and_a_plain_link_without_it() {
        let l = Links::new(String::new());
        let p = Prefs::default();
        let mid = render_doc(&l, p, &reading_view(4, 9, ReadState::InProgress));
        for text in [
            "Page 4 of 9 - 40%",
            "href=\"./k/k/d/ID?p=1\">From the start</a>",
            "href=\"./k/k/d/ID?p=3\">Previous</a>",
            "action=\"./k/k/d/ID/turn\"",
            "name=\"from\" value=\"4\"",
            "name=\"v\" value=\"abcd1234\"",
            "<button type=\"submit\">Next</button>",
            "<button type=\"submit\">Mark as read</button>",
        ] {
            assert!(mid.contains(text), "{text}: {mid}");
        }
        let plain = DocView {
            reading: None,
            ..reading_view(4, 9, ReadState::InProgress)
        };
        let page = render_doc(&l, p, &plain);
        assert!(page.contains("href=\"./k/k/d/ID?p=5\">Next</a>"), "{page}");
        assert!(page.contains("Page 4 of 9<"), "{page}");
        for gone in ["<form", "40%", "Mark as", "Finished"] {
            assert!(!page.contains(gone), "{gone}: {page}");
        }
    }

    #[test]
    fn the_last_page_finishes_and_a_finished_document_says_so() {
        let l = Links::new(String::new());
        let p = Prefs::default();
        let last = render_doc(&l, p, &reading_view(9, 9, ReadState::InProgress));
        assert!(last.contains(">Finished</button>"), "{last}");
        assert!(!last.contains(">Next<"), "{last}");
        // A document of one page has only Finished.
        let one = render_doc(&l, p, &reading_view(1, 1, ReadState::Unread));
        assert!(one.contains(">Finished</button>"), "{one}");
        assert!(!one.contains("Previous") && !one.contains("From the start"));
        let mut read = reading_view(9, 9, ReadState::Read);
        let page = render_doc(&l, p, &read);
        assert!(page.contains("You have read this document."), "{page}");
        assert!(page.contains(">Mark as unread</button>"), "{page}");
        assert!(!page.contains("Finished"), "{page}");
        // Marked by hand on an earlier page, the top of the page says it.
        let early = render_doc(&l, p, &reading_view(4, 9, ReadState::Read));
        assert!(early.contains("Page 4 of 9 - Read<"), "{early}");
        // A new version of it can be finished again.
        read.reading.as_mut().unwrap().changed = true;
        let page = render_doc(&l, p, &read);
        assert!(page.contains("Page 9 of 9 - 40%"), "{page}");
        assert!(page.contains("Changed since you read it."), "{page}");
        assert!(page.contains(">Finished</button>"), "{page}");
    }

    #[test]
    fn article_view_keeps_the_text_the_page_line_and_the_page_buttons() {
        let l = Links::new(String::new());
        let p = Prefs {
            size: 3,
            article: true,
        };
        let mut v = reading_view(4, 9, ReadState::InProgress);
        v.comments = Some(2);
        v.reading.as_mut().unwrap().furthest = Some(7);
        let page = render_doc(&l, p, &v);
        for text in ["Page 4 of 9 - 40%", ">Previous</a>", ">Next</button>"] {
            assert!(page.contains(text), "{text}: {page}");
        }
        for gone in [
            "<nav",
            ">Contents<",
            "Comments",
            "From the start",
            "Furthest",
            "Mark as",
        ] {
            assert!(!page.contains(gone), "{gone}: {page}");
        }
        let normal = render_doc(&l, Prefs::default(), &v);
        assert!(normal.contains("?p=7\">Furthest: page 7</a>"), "{normal}");
        // A view change comes back to the same page.
        assert!(normal.contains("ID?p=4&amp;am=1\""), "{normal}");
        assert!(normal.contains("ID?p=4&amp;fs=1&amp;at=end\""), "{normal}");
    }

    #[test]
    fn a_comment_line_stands_where_each_section_ends() {
        let l = Links::new(String::new());
        let html = "<h2>A</h2><p>a</p><h2>B</h2><p>b</p>";
        let end_of_a = html.find("<h2>B").unwrap();
        let open = std::collections::HashMap::from([(3, 2), (4, 1)]);
        let out = with_comment_lines(
            &l,
            "k",
            "ID",
            html,
            &[(end_of_a, 3), (html.len(), 4)],
            &open,
        );
        let a = out.find("comments?s=4\">2 comments</a>").unwrap();
        let b = out.find("comments?s=5\">1 comment</a>").unwrap();
        assert!(out.find("<p>a</p>").unwrap() < a, "{out}");
        assert!(a < out.find("<h2>B</h2>").unwrap(), "{out}");
        assert!(out.find("<p>b</p>").unwrap() < b, "{out}");
        assert_eq!(out.matches("Comment here").count(), 2);
        assert!(!out.contains("</a> - "), "{out}");
        // No text is lost or repeated.
        for part in ["<h2>A</h2>", "<p>a</p>", "<h2>B</h2>", "<p>b</p>"] {
            assert_eq!(out.matches(part).count(), 1, "{part}: {out}");
        }
    }

    #[test]
    fn default_page_is_f3_and_never_article() {
        let l = Links::new(String::new());
        let p = Prefs::default();
        assert_eq!(p.cookie_value(), "f3a0");
        let page = render_doc(&l, p, &doc_view("<p>x</p>"));
        assert!(page.contains("<html lang=\"en\" class=\"f3\">"), "{page}");
        assert!(!page.contains(" am\""));
    }

    #[test]
    fn html_class_carries_size_and_article_only_on_documents() {
        let p = Prefs {
            size: 5,
            article: true,
        };
        assert_eq!(p.html_class(true), " class=\"f5 am\"");
        assert_eq!(p.html_class(false), " class=\"f5\"");
        let l = Links::new(String::new());
        let home = render_home(&l, p, &HomeView::default());
        assert!(home.contains("class=\"f5\""), "{home}");
        assert!(!home.contains(" am\""));
        assert!(!home.contains("Article view"));
    }

    #[test]
    fn prefs_cookie_grammar_is_strict() {
        for size in 1..=5 {
            for a in 0..=1 {
                let v = format!("f{size}a{a}");
                let p = Prefs::from_cookie_value(&v).expect(&v);
                assert_eq!(p.cookie_value(), v);
            }
        }
        let junk = "x".repeat(10_000);
        for bad in [
            "f0a0",
            "f6a0",
            "f3a2",
            "f3",
            "F3A0",
            "f3a0x",
            "",
            junk.as_str(),
        ] {
            assert_eq!(Prefs::from_cookie_value(bad), None, "{bad:?}");
        }
        let mut h = axum::http::HeaderMap::new();
        h.append(
            "cookie",
            "a=b; kbr_view=f5a1; kbr_view=f1a0".parse().unwrap(),
        );
        assert_eq!(
            Prefs::from_headers(&h),
            Prefs {
                size: 5,
                article: true
            }
        );
        let mut h = axum::http::HeaderMap::new();
        h.append("cookie", "kbr_view=garbage".parse().unwrap());
        assert_eq!(Prefs::from_headers(&h), Prefs::default());
        assert_eq!(
            Prefs {
                size: 4,
                article: false
            }
            .set_cookie(false),
            "kbr_view=f4a0; Path=/r/; Max-Age=31536000; HttpOnly; SameSite=Lax"
        );
    }

    #[test]
    fn pref_change_ignores_out_of_range_values() {
        assert_eq!(PrefChange::from_query(None), None);
        assert_eq!(PrefChange::from_query(Some("fs=9")), None);
        assert_eq!(PrefChange::from_query(Some("fs=0&am=yes")), None);
        assert_eq!(PrefChange::from_query(Some("fs=12")), None);
        let c = PrefChange::from_query(Some("fs=4&am=bad&at=end")).unwrap();
        assert_eq!(
            c,
            PrefChange {
                size: Some(4),
                article: None,
                at_end: true
            }
        );
        let c = PrefChange::from_query(Some("am=1")).unwrap();
        assert_eq!(
            c.apply(Prefs {
                size: 2,
                article: false
            }),
            Prefs {
                size: 2,
                article: true
            }
        );
    }

    #[test]
    fn view_strip_marks_the_current_size_and_links_the_other_four() {
        let p = Prefs {
            size: 2,
            article: false,
        };
        let s = view_strip(
            "../k/a/",
            &[("page", "3".into()), ("q", "a&b".into())],
            p,
            Strip::Plain,
        );
        assert_eq!(s.matches("aria-current=\"true\"").count(), 1);
        assert!(s.contains("<span class=\"cur s2\""), "{s}");
        assert_eq!(s.matches("<a class=\"s").count(), 4);
        assert!(
            s.contains("href=\"../k/a/?page=3&amp;q=a%26b&amp;fs=4&amp;at=end\""),
            "{s}"
        );
        assert!(!s.contains("Article view"));
        let end = view_strip("D", &[], p, Strip::DocEnd);
        assert!(end.contains("href=\"D?fs=1&amp;at=end\""), "{end}");
        assert!(end.contains("href=\"D?am=1\">Article view"), "{end}");
    }

    #[test]
    fn article_view_has_no_nav_no_date_and_one_way_out() {
        let l = Links::new("../../../".into());
        let p = Prefs {
            size: 3,
            article: true,
        };
        let page = render_doc(&l, p, &doc_view("<p>body</p>"));
        assert!(page.contains("<html lang=\"en\" class=\"f3 am\">"));
        assert!(!page.contains("<nav"), "{page}");
        assert!(!page.contains("2023-"), "{page}");
        assert!(page.contains("Exit article view"));
        assert!(page.contains("<h1>Title</h1>"));
        assert!(page.contains("id=\"kbr-view\""));
        assert_eq!(page.matches("Exit article view").count(), 2);
        let normal = render_doc(&l, Prefs::default(), &doc_view("<p>body</p>"));
        assert!(normal.contains("<nav"));
        assert!(normal.contains("2023-"));
        assert!(!normal.contains("Exit article view"));
    }

    #[test]
    fn article_view_does_not_repeat_a_title_the_body_already_has() {
        let l = Links::new(String::new());
        let p = Prefs {
            size: 3,
            article: true,
        };
        let page = render_doc(&l, p, &doc_view("<h1 id=\"r-t\">Title</h1><p>x</p>"));
        assert_eq!(page.matches("<h1").count(), 1, "{page}");
    }

    #[test]
    fn the_title_is_drawn_once_whatever_the_body_opens_with() {
        let l = Links::new(String::new());
        let canonical = "<a class=\"skip-link\" href=\"#main\">Skip</a><header><h1>Title</h1></header><main><p>x</p></main>";
        let cases = [
            "<h1 id=\"r-t\">Title</h1><p>x</p>",
            "\n <h1>Early</h1><p>x</p>",
            "<p>intro</p><h1>Late</h1>",
            "<header><h1>Title</h1><p class=\"lede\">l</p></header><p>x</p>",
            canonical,
            "<a class=\"skip-link\" href=\"#m\">Skip</a><main><H1 class=\"t\">Title</H1></main>",
            "<main><h1\n>Title</h1></main>",
        ];
        for article in [true, false] {
            let p = Prefs { size: 3, article };
            for body in cases {
                let page = render_doc(&l, p, &doc_view(body));
                assert_eq!(
                    page.to_ascii_lowercase().matches("<h1").count(),
                    1,
                    "article={article} {body}\n{page}"
                );
            }
            // No heading of its own, or only an escaped one: the title is drawn.
            for body in [
                "<p>x</p>",
                "<pre>&lt;h1&gt;Title&lt;/h1&gt;</pre>",
                "<h10>x</h10>",
            ] {
                let page = render_doc(&l, p, &doc_view(body));
                assert!(page.contains("<h1>Title</h1>"), "{body}\n{page}");
            }
        }
    }

    #[test]
    fn the_top_of_a_document_is_one_borderless_link_row() {
        let l = Links::new(String::new());
        let mut v = doc_view("<p>x</p>");
        for article in [false, true] {
            let p = Prefs { size: 3, article };
            let page = render_doc(&l, p, &v);
            let row = &page[page.find("id=\"kbr-view-top\"").unwrap()..];
            let row = &row[..row.find("</div>").unwrap()];
            assert!(row.contains("href=\"#kbr-view\">Text size"), "{row}");
            assert!(!row.contains("Comments"), "{row}");
            assert!(!row.contains("class=\"cur"), "no boxed strip: {row}");
            assert_eq!(page.matches("id=\"kbr-view-top\"").count(), 1);
        }
        v.comments = Some(1);
        v.contents = true;
        let page = render_doc(&l, Prefs::default(), &v);
        let row = &page[page.find("id=\"kbr-view-top\"").unwrap()..];
        let row = &row[..row.find("</div>").unwrap()];
        assert!(row.contains("Article view"), "{row}");
        assert!(row.contains("k/k/d/ID/contents\">Contents<"), "{row}");
        assert!(row.contains("k/k/d/ID/comments\">Comments (1)<"), "{row}");
        // The boxed five-step strip is only after the text.
        assert!(page.find("class=\"vw end\"").unwrap() > page.find("class=\"doc\"").unwrap());
        assert_eq!(page.matches("aria-current=\"true\"").count(), 1);
        // Every link in the row is at least 44px tall.
        assert!(STYLE.contains(
            ".vw.min a{min-width:0;border:0;padding:0 0 0 18px;margin:0;line-height:44px"
        ));
    }

    #[test]
    fn long_unbroken_strings_cannot_widen_a_page() {
        // body, the list summary line, the cards, the notices, and a table
        // that scrolls inside itself.
        for sel in ["body{", ".sub{", ".c{", ".note{"] {
            let i = STYLE.find(sel).unwrap_or_else(|| panic!("{sel}"));
            let rule = &STYLE[i..i + STYLE[i..].find('}').unwrap()];
            assert!(rule.contains("overflow-wrap:break-word"), "{sel}: {rule}");
        }
        assert!(STYLE.contains(".doc table{display:block;max-width:100%;overflow-x:auto}"));
        assert!(STYLE.contains("pre code{font-size:inherit}"));
        assert!(STYLE.contains("nav a{display:inline-block;min-height:44px"));
        assert!(STYLE.contains("input[type=text]{box-sizing:border-box;min-height:44px"));
        assert!(STYLE.contains("button{min-height:44px"));
        assert!(STYLE.contains(
            ".turn a,.turn button{display:inline-block;box-sizing:border-box;min-height:56px"
        ));
        for sel in [".fl a,.fl b{", ".pl a{", ".hc a{", ".toc a{"] {
            let i = STYLE.find(sel).unwrap_or_else(|| panic!("{sel}"));
            let rule = &STYLE[i..i + STYLE[i..].find('}').unwrap()];
            assert!(rule.contains("min-height:44px"), "{sel}: {rule}");
        }
    }

    fn comments_page(l: &Links, p: Prefs, c: CommentsView) -> String {
        let v = DocCommentsView {
            kb: "k".into(),
            id: "ID".into(),
            title: "Title".into(),
            back: 4,
            section_only: false,
            comments: c,
        };
        render_doc_comments(l, p, &v)
    }

    #[test]
    fn the_comments_page_leads_to_the_form_and_back_to_the_text() {
        let l = Links::new(String::new());
        for p in all_prefs() {
            let page = comments_page(&l, p, hostile_comments());
            assert!(
                page.contains("href=\"#kbr-comment-form\">Add a comment"),
                "{page}"
            );
            assert!(page.contains("id=\"kbr-comment-form\""), "{page}");
            assert!(page.contains("ID?p=4\">Back to page 4</a>"), "{page}");
            assert!(!page.contains(" am\""), "never article view");
        }
    }

    #[test]
    fn a_comment_can_be_answered_and_only_my_own_resolved() {
        let l = Links::new(String::new());
        let card = |id: &str, own: bool, resolved: bool| CommentView {
            id: id.into(),
            body: "b".into(),
            who: "w".into(),
            own,
            resolved,
            ..Default::default()
        };
        let page = comments_page(
            &l,
            Prefs::default(),
            CommentsView {
                open: vec![
                    card("c_aaaaaaaaaaaa", true, false),
                    card("c_bbbbbbbbbbbb", false, false),
                ],
                resolved: vec![card("c_cccccccccccc", true, true)],
                doc: "D".into(),
                ..Default::default()
            },
        );
        for id in ["c_aaaaaaaaaaaa", "c_bbbbbbbbbbbb", "c_cccccccccccc"] {
            let action = format!("action=\"D/comment/{id}/reply\"");
            assert!(page.contains(&action), "{action}: {page}");
        }
        assert!(page.contains("D/comment/c_aaaaaaaaaaaa/status"), "{page}");
        assert!(!page.contains("D/comment/c_bbbbbbbbbbbb/status"), "{page}");
        assert!(page.contains("value=\"open\"><button type=\"submit\">Reopen"));
        assert!(page.contains("value=\"resolved\"><button type=\"submit\">Resolve"));
    }

    #[test]
    fn a_section_form_names_the_heading_and_carries_its_number_and_version() {
        let l = Links::new(String::new());
        let page = comments_page(
            &l,
            Prefs::default(),
            CommentsView {
                form: FormView {
                    section: Some(FormSection {
                        number: 7,
                        text: "Costs & risks".into(),
                        version: "abcd1234".into(),
                    }),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        for text in [
            "Add a comment on: Costs &amp; risks",
            "name=\"s\" value=\"7\"",
            "name=\"v\" value=\"abcd1234\"",
            "comments?s=7&amp;fs=1",
        ] {
            assert!(page.contains(text), "{text}: {page}");
        }
    }

    #[test]
    fn a_new_answer_is_marked_and_a_seen_one_is_not() {
        assert!(meta_line("Claude", "2026-12-22", true).contains("NEW"));
        assert!(!meta_line("Claude", "2026-12-22", false).contains("NEW"));
        let l = Links::new(String::new());
        let v = MineView {
            new: Some(1),
            ..Default::default()
        };
        let page = render_my_comments(&l, Prefs::default(), &v);
        assert!(page.contains("1 new answer<"), "{page}");
        assert!(page.contains("action=\"./comments/seen\""), "{page}");
        // Nothing new, or no way to keep what was seen: no button.
        for new in [Some(0), None] {
            let v = MineView {
                new,
                ..Default::default()
            };
            let page = render_my_comments(&l, Prefs::default(), &v);
            assert!(!page.contains("<form"), "{page}");
        }
    }

    #[test]
    fn the_saved_notice_sits_inside_the_card_it_lands_on() {
        let l = Links::new(String::new());
        let mut c = hostile_comments();
        c.open.push(CommentView {
            id: "c_new".into(),
            who: "You".into(),
            body: "mine".into(),
            ..Default::default()
        });
        let saved = |id: &str| {
            Some(Saved {
                comment_id: id.into(),
                reply: false,
            })
        };
        c.sent = saved("c_new");
        let page = comments_page(&l, Prefs::default(), c.clone());
        assert_eq!(page.matches("Your comment was saved.").count(), 1, "{page}");
        let card = page.find("id=\"kbr-c-c_new\"").unwrap();
        let note = page.find("Your comment was saved.").unwrap();
        assert!(note > card && note < card + 120, "{page}");
        // A card that is not drawn: the notice falls back to the section top.
        c.sent = saved("c_gone");
        let page = comments_page(&l, Prefs::default(), c);
        let h2 = page.find("<h2>Comments").unwrap();
        let note = page.find("Your comment was saved.").unwrap();
        assert!(
            note > h2 && note < page.find("kbr-c-c_abc").unwrap(),
            "{page}"
        );
    }

    #[test]
    fn a_capped_comment_list_prints_the_true_open_count() {
        let l = Links::new(String::new());
        let cv = |n: usize| CommentView {
            id: format!("c_{n:010x}"),
            body: "b".into(),
            who: "w".into(),
            ..Default::default()
        };
        let capped = CommentsView {
            open: (0..100).map(cv).collect(),
            open_count: 137,
            ..Default::default()
        };
        let page = comments_page(&l, Prefs::default(), capped);
        assert!(
            page.contains("<h2>Comments (100 of 137 open)</h2>"),
            "{page}"
        );
        // an uncapped list prints its own length
        let whole = CommentsView {
            open: (0..3).map(cv).collect(),
            open_count: 3,
            ..Default::default()
        };
        let page = comments_page(&l, Prefs::default(), whole);
        assert!(page.contains("<h2>Comments (3 open)</h2>"), "{page}");
    }

    #[test]
    fn a_stub_keeps_its_size_strip_on_its_own_url() {
        let l = Links::new(String::new());
        let page = render_doc_stub(&l, Prefs::default(), "k", "ID", "T", "r");
        assert!(page.contains("k/d/ID?fs=1&amp;at=end"), "{page}");
        assert!(!page.contains("k/?fs="), "{page}");
    }

    #[test]
    fn a_refused_comment_page_has_no_size_strip_that_would_drop_the_text() {
        let l = Links::new(String::new());
        let page = render_comment_error(
            &l,
            Prefs::default(),
            &CommentErrorView {
                kb: "k".into(),
                id: "ID".into(),
                title: "T".into(),
                message: "m".into(),
                as_user: "u".into(),
                form: Some(RefusedForm::Comment(FormView {
                    text: "kept".into(),
                    ..Default::default()
                })),
            },
        );
        assert!(page.contains(">kept</textarea>"), "{page}");
        assert!(!page.contains("fs="), "{page}");
        assert!(!page.contains("class=\"vw"), "{page}");
        // A refused reply comes back as a reply to the same comment.
        let page = render_comment_error(
            &l,
            Prefs::default(),
            &CommentErrorView {
                kb: "k".into(),
                id: "ID".into(),
                title: "T".into(),
                message: "m".into(),
                as_user: "u".into(),
                form: Some(RefusedForm::Reply {
                    comment_id: "c_aaaaaaaaaaaa".into(),
                    text: "kept too".into(),
                }),
            },
        );
        assert!(page.contains(">kept too</textarea>"), "{page}");
        assert!(page.contains("comment/c_aaaaaaaaaaaa/reply"), "{page}");
    }

    fn hostile_comments() -> CommentsView {
        let h = "\"><script>alert(1)</script>";
        CommentsView {
            open: vec![CommentView {
                id: "c_abc".into(),
                who: h.into(),
                date: h.into(),
                on: Some(h.into()),
                quote: Some(h.into()),
                body: h.into(),
                replies: vec![ReplyView {
                    who: h.into(),
                    date: h.into(),
                    quote: Some(h.into()),
                    body: h.into(),
                    new: true,
                }],
                attachments: 1,
                resolved: false,
                own: true,
            }],
            resolved: vec![CommentView {
                id: h.into(),
                body: h.into(),
                who: h.into(),
                ..Default::default()
            }],
            open_count: 0,
            more: 2,
            sent: Some(Saved {
                comment_id: "c_abc".into(),
                reply: false,
            }),
            as_user: h.into(),
            doc: h.into(),
            form: FormView {
                text: h.into(),
                quote: h.into(),
                section: Some(FormSection {
                    number: 1,
                    text: h.into(),
                    version: h.into(),
                }),
            },
            unavailable: false,
        }
    }

    #[test]
    fn comment_views_escape_every_dynamic_value() {
        let l = Links::new(String::new());
        for p in all_prefs() {
            let page = comments_page(&l, p, hostile_comments());
            assert!(!page.contains("<script"), "{page}");
            assert!(page.contains("&lt;script&gt;"));
            assert!(page.contains("id=\"kbr-c-c_abc\""));
            assert!(
                !page.contains("kbr-c-&quot;"),
                "a hostile id gets no anchor"
            );
            assert!(page.contains("Resolved (1)"));
            assert!(page.contains("method=\"post\""));
            assert!(!page.contains("style=\""));
        }
        let err = render_comment_error(
            &l,
            Prefs {
                size: 3,
                article: true,
            },
            &CommentErrorView {
                kb: "k".into(),
                id: "ID".into(),
                title: "T".into(),
                message: "<script>".into(),
                as_user: "u".into(),
                form: Some(RefusedForm::Comment(FormView {
                    text: "</textarea><script>".into(),
                    ..Default::default()
                })),
            },
        );
        assert!(!err.contains("<script"), "{err}");
        assert!(!err.contains(" am\""), "never article view");
    }

    #[test]
    fn comments_section_states() {
        let l = Links::new(String::new());
        let mut c = CommentsView {
            doc: "a".into(),
            as_user: "u@reader".into(),
            ..Default::default()
        };
        let page = comments_page(&l, Prefs::default(), c.clone());
        assert!(page.contains("<h2>Comments</h2>"));
        assert!(page.contains("No comments yet."));
        assert!(!page.contains("Your comment was saved."));
        assert!(page.contains("Sent as u@reader."));
        c.unavailable = true;
        let page = comments_page(&l, Prefs::default(), c);
        assert!(page.contains("Comments cannot be shown right now."));
        assert!(!page.contains("No comments yet."));
    }

    #[test]
    fn stylesheet_obeys_the_e_ink_rules() {
        for bad in [
            "transition",
            "animation",
            "@keyframes",
            "position:fixed",
            "position:sticky",
        ] {
            assert!(!STYLE.contains(bad), "{bad}");
        }
        let b = STYLE.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'#' {
                let tok: String = STYLE[i..]
                    .chars()
                    .take_while(|c| *c == '#' || c.is_ascii_hexdigit())
                    .collect();
                assert!(tok == "#000" || tok == "#fff", "colour {tok}");
            }
            i += 1;
        }
        for (n, px) in [(1, 16), (2, 18), (3, 20), (4, 23), (5, 27)] {
            assert!(
                STYLE.contains(&format!("html.f{n}{{font-size:{px}px}}")),
                "f{n}"
            );
        }
    }

    #[test]
    fn every_page_in_every_view_state_is_script_free() {
        let l = Links::new(String::new());
        for p in all_prefs() {
            for page in [
                render_doc(&l, p, &doc_view("<p>ok</p>")),
                render_doc(&l, p, &reading_view(2, 3, ReadState::Read)),
                comments_page(&l, p, hostile_comments()),
                render_my_comments(&l, p, &MineView::default()),
                render_home(&l, p, &HomeView::default()),
                render_doc_stub(&l, p, "k", "d", "t", "r"),
            ] {
                assert!(!page.contains("<script"));
                assert!(!page.contains("<base"));
                assert!(!page.contains("style=\""));
                assert!(!page.contains(" onclick"));
            }
        }
    }
}

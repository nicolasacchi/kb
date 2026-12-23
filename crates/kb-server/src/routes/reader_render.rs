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
    pub fn kb_page(&self, kb: &str, page: usize) -> String {
        self.join(&format!("k/{kb}/?page={page}"))
    }
    pub fn search(&self, kb: &str) -> String {
        self.join(&format!("k/{kb}/search"))
    }
    pub fn doc(&self, kb: &str, id: &str) -> String {
        self.join(&format!("k/{kb}/d/{id}"))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocEntry {
    pub kb: String,
    pub id: String,
    pub title: String,
    /// Unix seconds, shown as a date.
    pub mtime: Option<i64>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KbEntry {
    pub name: String,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct HomeView {
    pub kbs: Vec<KbEntry>,
    pub recent: Vec<DocEntry>,
}

#[derive(Debug, Clone)]
pub struct ListView {
    pub kb: String,
    pub entries: Vec<DocEntry>,
    /// 1-based.
    pub page: usize,
    pub pages: usize,
    pub total: usize,
}

#[derive(Debug, Clone)]
pub struct SearchView {
    pub kb: String,
    pub q: String,
    pub hits: Vec<DocEntry>,
}

#[derive(Debug, Clone)]
pub struct DocView {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub mtime: Option<i64>,
    /// Already-sanitised body fragment (from `kb_core::reader_html`).
    pub body_html: String,
    /// Present only for a token that holds the comments grant.
    pub comments: Option<CommentsView>,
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
}

#[derive(Debug, Clone, Default)]
pub struct ReplyView {
    pub who: String,
    pub date: String,
    pub quote: Option<String>,
    pub body: String,
}

/// The values of the comment form, kept when a submit is refused.
#[derive(Debug, Clone, Default)]
pub struct FormView {
    pub text: String,
    pub quote: String,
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
    /// The id of the comment saved just now (verified by the caller); the
    /// "saved" notice is drawn inside that card.
    pub sent: Option<String>,
    /// The attribution shown under the form.
    pub as_user: String,
    /// Form action, relative.
    pub action: String,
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

/// "5", or "100 of 137" when the display cap cut the list.
fn count_label(shown: usize, total: usize) -> String {
    if total > shown {
        format!("{shown} of {total}")
    } else {
        shown.to_string()
    }
}

/// A refused comment submit, shown to a token that holds the grant.
#[derive(Debug, Clone)]
pub struct CommentErrorView {
    pub kb: String,
    pub id: String,
    pub title: String,
    pub message: String,
    pub as_user: String,
    pub action: String,
    /// `None` when re-showing the form makes no sense (413).
    pub form: Option<FormView>,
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

/// The one borderless link row at the top of a document page: "Text size"
/// (jumps to the boxed strip after the text), the view toggle, and
/// "Comments (N)" when the token may see them. Each link is >= 44px tall.
fn doc_top_row(here: &str, article: bool, open_comments: Option<(usize, usize)>) -> String {
    let toggle = if article {
        format!(
            "<a href=\"{}\">Exit article view</a>",
            escape(&query_href(here, &[("am", "0".to_string())]))
        )
    } else {
        format!(
            "<a href=\"{}\">Article view</a>",
            escape(&query_href(here, &[("am", "1".to_string())]))
        )
    };
    let comments = open_comments
        .map(|(shown, total)| {
            let n = count_label(shown, total);
            let open = if total > shown { " open" } else { "" };
            format!("<a href=\"#kbr-comments\">Comments ({n}{open})</a>")
        })
        .unwrap_or_default();
    format!(
        "<div class=\"vw min\" id=\"kbr-view-top\"><a href=\"#kbr-view\">Text size</a>{toggle}{comments}</div>\n"
    )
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

fn nav(l: &Links, kb: Option<&str>) -> String {
    let mut s = format!("<nav><a href=\"{}\">Home</a>", escape(&l.home()));
    if let Some(kb) = kb {
        s.push_str(&format!(
            "<a href=\"{}\">{}</a><a href=\"{}\">Search</a>",
            escape(&l.kb(kb)),
            escape(kb),
            escape(&l.search(kb))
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

fn entry_li(l: &Links, e: &DocEntry, show_kb: bool) -> String {
    let mut s = format!(
        "<li><a href=\"{}\">{}</a>",
        escape(&l.doc(&e.kb, &e.id)),
        escape(if e.title.trim().is_empty() {
            "Untitled"
        } else {
            &e.title
        })
    );
    let mut sub = String::new();
    if show_kb {
        sub.push_str(&escape(&e.kb));
    }
    let d = date(e.mtime);
    if !d.is_empty() {
        if !sub.is_empty() {
            sub.push_str(" - ");
        }
        sub.push_str(&d);
    }
    if !sub.is_empty() {
        s.push_str(&format!("<span class=\"sub\">{sub}</span>"));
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

pub fn render_home(l: &Links, p: Prefs, v: &HomeView) -> String {
    let mut out = head("Library", p, false);
    out.push_str(&nav(l, None));
    out.push_str("<h1>Library</h1>\n<h2>Collections</h2>\n");
    if v.kbs.is_empty() {
        out.push_str("<p class=\"empty\">Nothing is shared on this link.</p>\n");
    } else {
        out.push_str("<ul class=\"l\">\n");
        for k in &v.kbs {
            out.push_str(&format!(
                "<li><a href=\"{}\">{}</a><span class=\"sub\">{} documents</span></li>\n",
                escape(&l.kb(&k.name)),
                escape(&k.name),
                k.count
            ));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("<h2>Recent</h2>\n");
    if v.recent.is_empty() {
        out.push_str("<p class=\"empty\">Nothing yet.</p>\n");
    } else {
        out.push_str("<ul class=\"l\">\n");
        for e in &v.recent {
            out.push_str(&entry_li(l, e, true));
        }
        out.push_str("</ul>\n");
    }
    out.push_str(&view_strip(&l.home(), &[], p, Strip::Plain));
    out.push_str(FOOT);
    out
}

fn search_form(l: &Links, kb: &str, q: &str) -> String {
    format!(
        "<form method=\"get\" action=\"{}\"><input type=\"text\" name=\"q\" value=\"{}\" maxlength=\"200\"> <button type=\"submit\">Search</button></form>\n",
        escape(&l.search(kb)),
        escape(q)
    )
}

pub fn render_list(l: &Links, p: Prefs, v: &ListView) -> String {
    let mut out = head(&v.kb, p, false);
    out.push_str(&nav(l, Some(&v.kb)));
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.kb)));
    out.push_str(&search_form(l, &v.kb, ""));
    out.push_str(&format!(
        "<p>{} documents, page {} of {}</p>\n",
        v.total,
        v.page,
        v.pages.max(1)
    ));
    if v.entries.is_empty() {
        out.push_str("<p class=\"empty\">No documents on this page.</p>\n");
    } else {
        out.push_str("<ul class=\"l\">\n");
        for e in &v.entries {
            out.push_str(&entry_li(l, e, false));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("<div class=\"pager\">");
    if v.page > 1 {
        out.push_str(&format!(
            "<a href=\"{}\">Previous</a>",
            escape(&l.kb_page(&v.kb, v.page - 1))
        ));
    }
    if v.page < v.pages {
        out.push_str(&format!(
            "<a href=\"{}\">Next</a>",
            escape(&l.kb_page(&v.kb, v.page + 1))
        ));
    }
    out.push_str("</div>\n");
    let keep: Vec<(&str, String)> = if v.page > 1 {
        vec![("page", v.page.to_string())]
    } else {
        vec![]
    };
    out.push_str(&view_strip(&l.kb(&v.kb), &keep, p, Strip::Plain));
    out.push_str(FOOT);
    out
}

pub fn render_search(l: &Links, p: Prefs, v: &SearchView) -> String {
    let mut out = head(&format!("Search {}", v.kb), p, false);
    out.push_str(&nav(l, Some(&v.kb)));
    out.push_str(&format!("<h1>Search {}</h1>\n", escape(&v.kb)));
    out.push_str(&search_form(l, &v.kb, &v.q));
    if v.q.trim().is_empty() {
        out.push_str("<p class=\"empty\">Type a word to search this collection.</p>\n");
    } else if v.hits.is_empty() {
        out.push_str(
            "<p class=\"empty\">No matches. Every word must appear on the page: use exact words, two to four specific ones.</p>\n",
        );
    } else {
        out.push_str("<ul class=\"l\">\n");
        for e in &v.hits {
            out.push_str(&entry_li(l, e, false));
        }
        out.push_str("</ul>\n");
    }
    let keep: Vec<(&str, String)> = if v.q.trim().is_empty() {
        vec![]
    } else {
        vec![("q", v.q.clone())]
    };
    out.push_str(&view_strip(&l.search(&v.kb), &keep, p, Strip::Plain));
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

pub fn render_doc(l: &Links, p: Prefs, v: &DocView) -> String {
    let article = p.is_article(true);
    let here = l.doc(&v.kb, &v.id);
    let mut out = head(&v.title, p, true);
    let open = v.comments.as_ref().map(|c| c.open_total());
    if !article {
        out.push_str(&nav(l, Some(&v.kb)));
    }
    out.push_str(&doc_top_row(&here, article, open));
    // The page title is drawn only when the body does not bring its own
    // `<h1` (a canonical artifact opens with a skip link and a header, so
    // "first node" is the wrong test).
    if !body_has_h1(&v.body_html) {
        out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
    }
    if !article {
        let d = date(v.mtime);
        if !d.is_empty() {
            out.push_str(&format!("<p class=\"sub\">{d}</p>\n"));
        }
    }
    out.push_str("<div class=\"doc\">\n");
    out.push_str(&v.body_html);
    out.push_str("\n</div>\n");
    out.push_str(&view_strip(
        &here,
        &[],
        p,
        if article {
            Strip::ArticleEnd
        } else {
            Strip::DocEnd
        },
    ));
    if let Some(c) = &v.comments {
        out.push_str(&render_comments(c));
    }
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
    out.push_str(&nav(l, Some(kb)));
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

fn meta_line(who: &str, date: &str) -> String {
    if date.is_empty() {
        format!("<p class=\"c-m\"><b>{}</b></p>", escape(who))
    } else {
        format!(
            "<p class=\"c-m\"><b>{}</b> - {}</p>",
            escape(who),
            escape(date)
        )
    }
}

fn comment_card(c: &CommentView, sent: bool) -> String {
    let mut s = String::from("<div class=\"c\"");
    if card_id_ok(&c.id) {
        s.push_str(&format!(" id=\"kbr-c-{}\"", escape(&c.id)));
    }
    s.push_str(">\n");
    if sent {
        s.push_str("<p class=\"note\">Your comment was saved.</p>\n");
    }
    s.push_str(&meta_line(&c.who, &c.date));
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
        s.push_str(&meta_line(&r.who, &r.date));
        if let Some(q) = r.quote.as_deref().filter(|x| !x.is_empty()) {
            s.push_str(&format!(
                "<blockquote class=\"c-q\">{}</blockquote>",
                escape(q)
            ));
        }
        s.push_str(&format!("<p class=\"c-b\">{}</p></div>\n", escape(&r.body)));
    }
    s.push_str("</div>\n");
    s
}

fn comment_form(action: &str, as_user: &str, f: &FormView) -> String {
    format!(
        "<form class=\"cf\" id=\"kbr-comment-form\" method=\"post\" action=\"{}\" accept-charset=\"utf-8\">\n\
<h3>Add a comment</h3>\n\
<label for=\"kbr-quote\">Passage you are commenting on (optional)</label>\n\
<textarea id=\"kbr-quote\" name=\"quote\" rows=\"2\" maxlength=\"500\">{}</textarea>\n\
<label for=\"kbr-text\">Your comment</label>\n\
<textarea id=\"kbr-text\" name=\"text\" rows=\"6\" maxlength=\"4000\" required>{}</textarea>\n\
<button type=\"submit\">Send comment</button>\n\
<p class=\"sub\">Sent as {}. Plain text, up to 4000 characters.</p>\n\
</form>\n",
        escape(action),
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
    let sent_id = c.sent.as_deref().unwrap_or("");
    let drawn = !sent_id.is_empty()
        && c.open
            .iter()
            .chain(c.resolved.iter())
            .any(|x| x.id == sent_id);
    if c.sent.is_some() && !drawn {
        s.push_str("<p class=\"note\">Your comment was saved.</p>\n");
    }
    s.push_str(
        "<p class=\"jump\"><a href=\"#kbr-comment-form\">Add a comment</a><a href=\"#kbr-view-top\">Top</a></p>\n",
    );
    if c.unavailable {
        s.push_str("<p class=\"empty\">Comments cannot be shown right now.</p>\n");
    } else {
        for x in &c.open {
            s.push_str(&comment_card(x, drawn && x.id == sent_id));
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
                s.push_str(&comment_card(x, drawn && x.id == sent_id));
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
    s.push_str(&comment_form(&c.action, &c.as_user, &c.form));
    s.push_str("</section>\n");
    s
}

/// The page for a refused comment submit. Never in article view.
pub fn render_comment_error(l: &Links, p: Prefs, v: &CommentErrorView) -> String {
    let mut p = p;
    p.article = false;
    let mut out = head(&v.title, p, false);
    out.push_str(&nav(l, Some(&v.kb)));
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
    out.push_str(&format!("<p class=\"note\">{}</p>\n", escape(&v.message)));
    if let Some(f) = &v.form {
        out.push_str("<section class=\"cm\" id=\"kbr-comments\">\n");
        out.push_str(&comment_form(&v.action, &v.as_user, f));
        out.push_str("</section>\n");
    }
    let here = l.doc(&v.kb, &v.id);
    out.push_str(&format!(
        "<p class=\"jump\"><a href=\"{}#kbr-comments\">Back to the document</a></p>\n",
        escape(&here)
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
        assert_eq!(l.kb_page("a", 3), "../../k/a/?page=3");
        assert_eq!(l.search("a"), "../../k/a/search");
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
                }],
                recent: vec![entry("k", "ID", hostile)],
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
            },
        );
        let search = render_search(
            &l,
            Prefs::default(),
            &SearchView {
                kb: "k".into(),
                q: hostile.into(),
                hits: vec![entry("k", "ID", hostile)],
            },
        );
        let doc = render_doc(
            &l,
            Prefs::default(),
            &DocView {
                kb: "k".into(),
                id: "ID".into(),
                title: hostile.into(),
                mtime: None,
                body_html: "<p>ok</p>".into(),
                comments: None,
            },
        );
        let stub = render_doc_stub(&l, Prefs::default(), "k", "d", hostile, hostile);
        for (name, page) in [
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
                entries: vec![],
                page: 2,
                pages: 3,
                total: 70,
            },
        );
        assert!(mid.contains("../../k/a/?page=1"), "{mid}");
        assert!(mid.contains("../../k/a/?page=3"), "{mid}");
        let first = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: "a".into(),
                entries: vec![],
                page: 1,
                pages: 3,
                total: 70,
            },
        );
        assert!(!first.contains("Previous"));
        let last = render_list(
            &l,
            Prefs::default(),
            &ListView {
                kb: "a".into(),
                entries: vec![],
                page: 3,
                pages: 3,
                total: 70,
            },
        );
        assert!(!last.contains("Next"));
    }

    #[test]
    fn rendering_is_deterministic() {
        let l = Links::new(String::new());
        let v = HomeView {
            kbs: vec![KbEntry {
                name: "a".into(),
                count: 1,
            }],
            recent: vec![entry("a", "ID", "T")],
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
            comments: None,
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
        let home = render_home(
            &l,
            p,
            &HomeView {
                kbs: vec![],
                recent: vec![],
            },
        );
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
        v.comments = Some(hostile_comments());
        let page = render_doc(&l, Prefs::default(), &v);
        let row = &page[page.find("id=\"kbr-view-top\"").unwrap()..];
        let row = &row[..row.find("</div>").unwrap()];
        assert!(row.contains("Article view"), "{row}");
        assert!(row.contains("href=\"#kbr-comments\">Comments (1)"), "{row}");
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
    }

    #[test]
    fn a_granted_document_links_to_its_comments_and_the_form() {
        let l = Links::new(String::new());
        for p in all_prefs() {
            let mut v = doc_view("<p>x</p>");
            assert!(!render_doc(&l, p, &v).contains("#kbr-comments"));
            v.comments = Some(hostile_comments());
            let page = render_doc(&l, p, &v);
            assert!(page.contains("href=\"#kbr-comments\">Comments ("), "{page}");
            assert!(
                page.contains("href=\"#kbr-comment-form\">Add a comment"),
                "{page}"
            );
            assert!(page.contains("href=\"#kbr-view-top\">Top"), "{page}");
            assert!(page.contains("id=\"kbr-view-top\""), "{page}");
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
        c.sent = Some("c_new".into());
        let mut v = doc_view("<p>x</p>");
        v.comments = Some(c.clone());
        let page = render_doc(&l, Prefs::default(), &v);
        assert_eq!(page.matches("Your comment was saved.").count(), 1, "{page}");
        let card = page.find("id=\"kbr-c-c_new\"").unwrap();
        let note = page.find("Your comment was saved.").unwrap();
        assert!(note > card && note < card + 120, "{page}");
        // A card that is not drawn: the notice falls back to the section top.
        c.sent = Some("c_gone".into());
        v.comments = Some(c);
        let page = render_doc(&l, Prefs::default(), &v);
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
        let mut v = doc_view("<p>x</p>");
        let cv = |n: usize| CommentView {
            id: format!("c_{n:010x}"),
            body: "b".into(),
            who: "w".into(),
            ..Default::default()
        };
        v.comments = Some(CommentsView {
            open: (0..100).map(cv).collect(),
            open_count: 137,
            ..Default::default()
        });
        let page = render_doc(&l, Prefs::default(), &v);
        assert!(page.contains("Comments (100 of 137 open)"), "{page}");
        assert!(
            page.contains("<h2>Comments (100 of 137 open)</h2>"),
            "{page}"
        );
        // an uncapped list prints its own length, as before
        v.comments = Some(CommentsView {
            open: (0..3).map(cv).collect(),
            open_count: 3,
            ..Default::default()
        });
        let page = render_doc(&l, Prefs::default(), &v);
        assert!(page.contains("Comments (3)"), "{page}");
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
                action: "a".into(),
                form: Some(FormView {
                    text: "kept".into(),
                    quote: String::new(),
                }),
            },
        );
        assert!(page.contains(">kept</textarea>"), "{page}");
        assert!(!page.contains("fs="), "{page}");
        assert!(!page.contains("class=\"vw"), "{page}");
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
                }],
                attachments: 1,
            }],
            resolved: vec![CommentView {
                id: h.into(),
                body: h.into(),
                who: h.into(),
                ..Default::default()
            }],
            open_count: 0,
            more: 2,
            sent: Some("c_abc".into()),
            as_user: h.into(),
            action: h.into(),
            form: FormView {
                text: h.into(),
                quote: h.into(),
            },
            unavailable: false,
        }
    }

    #[test]
    fn comment_views_escape_every_dynamic_value() {
        let l = Links::new(String::new());
        let mut v = doc_view("<p>x</p>");
        v.comments = Some(hostile_comments());
        for p in all_prefs() {
            let page = render_doc(&l, p, &v);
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
                action: "a".into(),
                form: Some(FormView {
                    text: "</textarea><script>".into(),
                    quote: String::new(),
                }),
            },
        );
        assert!(!err.contains("<script"), "{err}");
        assert!(!err.contains(" am\""), "never article view");
    }

    #[test]
    fn comments_section_states() {
        let l = Links::new(String::new());
        let mut v = doc_view("<p>x</p>");
        v.comments = Some(CommentsView {
            action: "a".into(),
            as_user: "u@reader".into(),
            ..Default::default()
        });
        let page = render_doc(&l, Prefs::default(), &v);
        assert!(page.contains("<h2>Comments</h2>"));
        assert!(page.contains("No comments yet."));
        assert!(!page.contains("Your comment was saved."));
        assert!(page.contains("Sent as u@reader."));
        v.comments.as_mut().unwrap().unavailable = true;
        let page = render_doc(&l, Prefs::default(), &v);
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
            let mut v = doc_view("<p>ok</p>");
            v.comments = Some(hostile_comments());
            for page in [
                render_doc(&l, p, &v),
                render_home(
                    &l,
                    p,
                    &HomeView {
                        kbs: vec![],
                        recent: vec![],
                    },
                ),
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

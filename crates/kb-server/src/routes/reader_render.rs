//! Pure HTML rendering for the reader surface (`routes::reader`).
//!
//! Hand-built strings in the style of `routes::daycard`: no template engine,
//! no `<script>`, no external asset, no positioning, pure black on white at a
//! reading size. Every function takes a plain view struct and returns the
//! page; same input, same bytes.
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
    pub title: String,
    pub mtime: Option<i64>,
    /// Already-sanitised body fragment (from `kb_core::reader_html`).
    pub body_html: String,
}

const STYLE: &str = "<style>\
body{font-family:Georgia,'Times New Roman',serif;font-size:20px;line-height:1.5;color:#000;background:#fff;margin:0;padding:14px 18px}\
a{color:#000;text-decoration:underline}\
h1{font-size:28px;line-height:1.2;margin:0 0 8px}\
h2{font-size:23px;margin:22px 0 8px}\
h3,h4,h5,h6{font-size:20px;margin:18px 0 6px}\
nav{border-bottom:2px solid #000;padding-bottom:8px;margin-bottom:16px;font-size:18px}\
nav a{margin-right:16px}\
ul.l{list-style:none;margin:0;padding:0}\
ul.l li{padding:10px 0;border-bottom:1px solid #000}\
.sub{display:block;font-size:16px}\
table{border-collapse:collapse;margin:10px 0}\
th,td{border:1px solid #000;padding:4px 8px;text-align:left;vertical-align:top}\
pre{white-space:pre-wrap;word-wrap:break-word;border:1px solid #000;padding:8px;font-size:16px}\
code{font-family:Courier,monospace;font-size:17px}\
blockquote{border-left:4px solid #000;margin:10px 0;padding-left:14px}\
img{max-width:100%;height:auto}\
.pager{margin:18px 0}\
.pager a{display:inline-block;border:2px solid #000;padding:8px 16px;margin-right:12px;text-decoration:none}\
input[type=text]{font-size:20px;width:62%;border:2px solid #000;padding:6px;background:#fff;color:#000}\
button{font-size:20px;border:2px solid #000;background:#fff;color:#000;padding:6px 14px}\
.empty{font-style:italic}\
</style>";

fn head(title: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta name=\"robots\" content=\"noindex, nofollow\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<title>{}</title>\n{STYLE}\n</head>\n<body>\n",
        escape(title)
    )
}

const FOOT: &str = "</body>\n</html>\n";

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

pub fn render_home(l: &Links, v: &HomeView) -> String {
    let mut out = head("Library");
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

pub fn render_list(l: &Links, v: &ListView) -> String {
    let mut out = head(&v.kb);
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
    out.push_str(FOOT);
    out
}

pub fn render_search(l: &Links, v: &SearchView) -> String {
    let mut out = head(&format!("Search {}", v.kb));
    out.push_str(&nav(l, Some(&v.kb)));
    out.push_str(&format!("<h1>Search {}</h1>\n", escape(&v.kb)));
    out.push_str(&search_form(l, &v.kb, &v.q));
    if v.q.trim().is_empty() {
        out.push_str("<p class=\"empty\">Type a word to search this collection.</p>\n");
    } else if v.hits.is_empty() {
        out.push_str("<p class=\"empty\">No matches.</p>\n");
    } else {
        out.push_str("<ul class=\"l\">\n");
        for e in &v.hits {
            out.push_str(&entry_li(l, e, false));
        }
        out.push_str("</ul>\n");
    }
    out.push_str(FOOT);
    out
}

pub fn render_doc(l: &Links, v: &DocView) -> String {
    let mut out = head(&v.title);
    out.push_str(&nav(l, Some(&v.kb)));
    out.push_str(&format!("<h1>{}</h1>\n", escape(&v.title)));
    let d = date(v.mtime);
    if !d.is_empty() {
        out.push_str(&format!("<p class=\"sub\">{d}</p>\n"));
    }
    out.push_str("<div>\n");
    out.push_str(&v.body_html);
    out.push_str("\n</div>\n");
    out.push_str(FOOT);
    out
}

/// A document the reader will not show, with the reason in plain words.
pub fn render_doc_stub(l: &Links, kb: &str, title: &str, reason: &str) -> String {
    let mut out = head(title);
    out.push_str(&nav(l, Some(kb)));
    out.push_str(&format!("<h1>{}</h1>\n", escape(title)));
    out.push_str(&format!("<p class=\"empty\">{}</p>\n", escape(reason)));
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
            &SearchView {
                kb: "k".into(),
                q: hostile.into(),
                hits: vec![entry("k", "ID", hostile)],
            },
        );
        let doc = render_doc(
            &l,
            &DocView {
                kb: "k".into(),
                title: hostile.into(),
                mtime: None,
                body_html: "<p>ok</p>".into(),
            },
        );
        let stub = render_doc_stub(&l, "k", hostile, hostile);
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
        assert_eq!(render_home(&l, &v), render_home(&l, &v));
    }
}

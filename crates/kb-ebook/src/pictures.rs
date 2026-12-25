//! The pictures of a book, each once.

use crate::{draw, public_name, tidy, Error, Source};
use base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT;
use base64::Engine as _;
use kb_core::capture::capture_slug_checked;
use kb_core::paths::{canonical_abs, canonical_in_root};
use kb_core::reader_html::percent_decode;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use uuid::Uuid;

/// Why a picture is not in the book, as the end of a sentence about it.
const MISSING: &str = "was not found";
const OUTSIDE: &str = "lies outside the kb";
const HIDDEN: &str = "is a hidden file";
const ON_THE_WEB: &str = "is on the web and is not fetched";
const WRONG_KIND: &str = "is not a PNG, JPEG, GIF or SVG";
const NOT_DRAWN: &str = "could not be drawn";
const NEEDS_ITS_PAGE: &str = "takes its look from the page around it and was left out";
const TOO_MUCH: &str = "was left out: the pictures of this book are too large together";

/// Collects what the documents show. Everything ends as PNG, JPEG or GIF.
pub(crate) struct Pictures<'a> {
    /// The kb of the document that is being read. Its rules hold for the words
    /// of a drawing and for the names of the files.
    source: Source<'a>,
    /// Its position among the kbs of the book.
    at: usize,
    /// What tells its documents from those of another kb in a note.
    of: &'a str,
    /// `false` only checks that a picture is there and can be shown (for a
    /// plan).
    draw: bool,
    items: Vec<Picture>,
    /// Each once, with its place in the order they came.
    notes: HashMap<String, usize>,
    /// What became of each picture, by the hash of its bytes: its `href`, or
    /// `None` for an SVG that could not be drawn.
    seen: HashMap<Uuid, Option<String>>,
    /// Every file that was found, also one that could not be shown: mended, it
    /// would be in the book.
    files: BTreeSet<PathBuf>,
    /// Where a picture that was not found would stand beside its document.
    missing: BTreeSet<PathBuf>,
    /// Bytes of all pictures so far, a drawing as it was written: a plan has
    /// to come to the same end.
    total: usize,
    /// Bytes of the drawings as pictures.
    drawn: usize,
    /// The most that each of the two may be.
    limit: usize,
}

#[derive(Debug)]
pub(crate) struct Picture {
    /// `images/<name>.<ext>`, relative to the folder of the pages.
    pub href: String,
    pub media_type: &'static str,
    pub bytes: Vec<u8>,
}

/// What a file is, by its first bytes: a name can say anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Png,
    Jpeg,
    Gif,
    /// Known to be UTF-8.
    Svg,
}

impl Kind {
    pub(crate) fn of(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if std::str::from_utf8(bytes).is_ok_and(is_svg) {
            Some(Self::Svg)
        } else {
            None
        }
    }
}

/// Does the text open with `<svg`, or with a doctype that says so, after the
/// XML declaration and comments?
fn is_svg(text: &str) -> bool {
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        let end = if rest.starts_with("<?") {
            "?>"
        } else if rest.starts_with("<!--") {
            "-->"
        } else {
            return rest.starts_with("<svg") || rest.starts_with("<!DOCTYPE svg");
        };
        match rest.split_once(end) {
            Some((_, after)) => rest = after.trim_start(),
            None => return false,
        }
    }
}

impl<'a> Pictures<'a> {
    pub(crate) fn new(source: Source<'a>, draw: bool) -> Self {
        Self {
            source,
            at: 0,
            of: "",
            draw,
            items: Vec::new(),
            notes: HashMap::new(),
            seen: HashMap::new(),
            files: BTreeSet::new(),
            missing: BTreeSet::new(),
            total: 0,
            drawn: 0,
            limit: crate::MAX_PICTURE_BYTES,
        }
    }

    /// The documents that follow are of this kb. What was counted so far
    /// stays: the limit is one for the whole book.
    pub(crate) fn enter(&mut self, source: Source<'a>, at: usize, of: &'a str) {
        self.source = source;
        self.at = at;
        self.of = of;
    }

    /// The picture an `<img src>` of the document `doc_rel` names. `None`
    /// when it cannot be shown; the reason is then in the notes.
    pub(crate) fn of_src(&mut self, doc_rel: &str, src: &str) -> Option<String> {
        let src = src.trim();
        let inline = src
            .get(..5)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"));
        let found = if inline {
            data_uri(src).map(|bytes| ("figure".to_owned(), bytes))
        } else {
            self.find(doc_rel, src)
        };
        match found.and_then(|(name, bytes)| self.add(&name, bytes)) {
            Ok(href) => Some(href),
            Err(reason) => {
                let of = self.of;
                self.note(if inline {
                    format!("A picture written into {doc_rel}{of} {reason}.")
                } else {
                    let src = shorten(src);
                    format!("The picture \"{src}\" of {doc_rel}{of} {reason}.")
                });
                None
            }
        }
    }

    /// An `<svg>` element written inside a document, as its own markup (XML,
    /// with its namespace). `None` when it depends on the page around it
    /// (`class`, `var()`), and would come out black.
    pub(crate) fn of_svg(&mut self, svg: &str) -> Option<String> {
        static PAGE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\bclass\s*=|var\(|<style|<foreignobject").expect("a valid pattern")
        });
        let added = if PAGE.is_match(svg) {
            Err(NEEDS_ITS_PAGE)
        } else {
            self.add("figure", svg.as_bytes().to_vec())
        };
        match added {
            Ok(href) => Some(href),
            Err(reason) => {
                self.note(format!("A drawing written into a document {reason}."));
                None
            }
        }
    }

    /// The files found so far and the places of the missing ones, sorted, up to
    /// [`crate::MAX_PICTURE_FILES`]. Those that are there come before the
    /// others when there are too many.
    pub(crate) fn files(&self) -> Vec<PathBuf> {
        let all = self.files.iter().chain(&self.missing);
        let mut files: Vec<PathBuf> = all.take(crate::MAX_PICTURE_FILES).cloned().collect();
        files.sort_unstable();
        files
    }

    /// The pictures in the order they came, and the notes for the person. An
    /// error when the drawings became too large: no plan can tell before.
    pub(crate) fn finish(self) -> Result<(Vec<Picture>, Vec<String>), Error> {
        if self.drawn > self.limit {
            return Err(Error::TooLarge(format!(
                "The drawings of the book are larger than {} MB together.",
                self.limit / (1024 * 1024)
            )));
        }
        let mut notes: Vec<(String, usize)> = self.notes.into_iter().collect();
        notes.sort_unstable_by_key(|(_, at)| *at);
        let notes = notes.into_iter().map(|(note, _)| note).collect();
        Ok((self.items, notes))
    }

    /// Looks for a file in the document's folder and then in each folder above
    /// it, as the artifact host does. The name comes back without extension.
    fn find(&mut self, doc_rel: &str, src: &str) -> Result<(String, Vec<u8>), &'static str> {
        match scheme(src) {
            Some(s) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => {
                return Err(ON_THE_WEB);
            }
            Some(_) => return Err(OUTSIDE),
            None if src.starts_with("//") => return Err(ON_THE_WEB),
            None => {}
        }
        let address = &src[..src.find(['?', '#']).unwrap_or(src.len())];
        let address = percent_decode(address);
        let wanted = address.trim_start_matches('/');
        if wanted.split('/').any(is_hidden) {
            return Err(HIDDEN);
        }

        let mut folder: Vec<&str> = doc_rel.split('/').collect();
        folder.pop();
        let root = self.source.root;
        let mut beside = None;
        // From a folder further up, `..` leaves the kb sooner than from that of
        // the document.
        while let Some(rel) = join(&folder, wanted) {
            let place = root.join(rel);
            match canonical_in_root(&place, root) {
                Ok(None) => return Err(OUTSIDE),
                Ok(Some(path)) if path.is_file() => return self.read(&path, wanted),
                Ok(Some(_)) | Err(_) => {}
            }
            beside.get_or_insert(place);
            if folder.pop().is_none() {
                break;
            }
        }
        // The document meant a place inside the kb, where nothing was.
        self.missing.insert(beside.ok_or(OUTSIDE)?);
        Err(MISSING)
    }

    /// `path` is canonical and inside the kb.
    fn read(&mut self, path: &Path, wanted: &str) -> Result<(String, Vec<u8>), &'static str> {
        // A link with an innocent name can still lead to a hidden file.
        if is_hidden_in(path, self.source.root) {
            return Err(HIDDEN);
        }
        self.files.insert(path.to_path_buf());
        let size = path.metadata().map_err(|_| MISSING)?.len();
        if size > self.limit as u64 {
            return Err(TOO_MUCH);
        }
        let bytes = std::fs::read(path).map_err(|_| "could not be read")?;
        let name = Path::new(wanted).file_stem().unwrap_or_default();
        Ok((name.to_string_lossy().into_owned(), bytes))
    }

    /// Stores a picture, or finds the one already stored with the same bytes.
    fn add(&mut self, name: &str, bytes: Vec<u8>) -> Result<String, &'static str> {
        let kind = Kind::of(&bytes).ok_or(WRONG_KIND)?;
        // A v5 UUID is a SHA-1 of the bytes. Those of an SVG as it was
        // written, so that it is read once.
        let mut hash = Uuid::new_v5(&Uuid::NAMESPACE_OID, &bytes);
        if kind == Kind::Svg && self.at > 0 {
            // Another kb has other rules for the words in the same drawing.
            hash = Uuid::new_v5(&hash, self.source.kb.as_bytes());
        }
        if let Some(known) = self.seen.get(&hash) {
            return known.clone().ok_or(NOT_DRAWN);
        }
        // `finish` gives the error for the second.
        if bytes.len() > self.limit - self.total || self.drawn > self.limit {
            return Err(TOO_MUCH);
        }
        let written = bytes.len();
        let bytes = if kind == Kind::Svg {
            let Some(png) = self.png(&bytes) else {
                self.seen.insert(hash, None);
                return Err(NOT_DRAWN);
            };
            self.drawn += png.len();
            png
        } else {
            bytes
        };
        self.total += written;

        let (extension, media_type) = match kind {
            Kind::Png | Kind::Svg => ("png", "image/png"),
            Kind::Jpeg => ("jpg", "image/jpeg"),
            Kind::Gif => ("gif", "image/gif"),
        };
        let name =
            public_name(name, self.source.rules).and_then(|name| capture_slug_checked(&name));
        let name = name.unwrap_or_else(|| "figure".to_owned());
        let hex = hash.simple().to_string();
        let href = format!("images/{name}-{}.{extension}", &hex[..8]);
        self.seen.insert(hash, Some(href.clone()));
        self.items.push(Picture {
            href: href.clone(),
            media_type,
            bytes: if self.draw { bytes } else { Vec::new() },
        });
        Ok(href)
    }

    /// The drawing as a picture, empty for a plan.
    fn png(&self, svg: &[u8]) -> Option<Vec<u8>> {
        let svg = draw::redacted(std::str::from_utf8(svg).ok()?, self.source.rules)?;
        if self.draw {
            draw::png(&svg, None)
        } else {
            draw::is_drawable(&svg, None).then(Vec::new)
        }
    }

    fn note(&mut self, note: String) {
        // An address can hold anything, also what a terminal obeys.
        let note = tidy(&note).unwrap_or_default();
        let at = self.notes.len();
        self.notes.entry(note).or_insert(at);
    }
}

/// The bytes of a `data:` address.
fn data_uri(src: &str) -> Result<Vec<u8>, &'static str> {
    let (header, body) = src.split_once(',').ok_or(WRONG_KIND)?;
    let mut body = percent_decode(body).into_bytes();
    if !header.to_ascii_lowercase().ends_with(";base64") {
        return Ok(body);
    }
    // Long ones are often broken into lines.
    body.retain(|b| !b.is_ascii_whitespace());
    STANDARD_PAD_INDIFFERENT
        .decode(&body)
        .map_err(|_| WRONG_KIND)
}

/// `https` of `https://…`. A colon after a slash belongs to a file name.
fn scheme(src: &str) -> Option<&str> {
    let (scheme, _) = src.split_once(':')?;
    let ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    ok.then_some(scheme)
}

fn is_hidden(part: &str) -> bool {
    part.starts_with('.') && part != "." && part != ".."
}

/// Does a canonical path go through something hidden below `root`?
pub(crate) fn is_hidden_in(path: &Path, root: &Path) -> bool {
    let root = canonical_abs(root);
    let inside = path.strip_prefix(&root).unwrap_or(path);
    inside.iter().any(|part| is_hidden(&part.to_string_lossy()))
}

/// `wanted` seen from `folder`, without `.` and `..`. `None` when it leaves
/// the root.
fn join<'t>(folder: &[&'t str], wanted: &'t str) -> Option<String> {
    let mut parts = folder.to_vec();
    for part in wanted.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// An address short enough for a note.
fn shorten(src: &str) -> String {
    const LONGEST: usize = 100;
    match src.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &src[..end]),
        None => src.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use pretty_assertions::assert_eq;
    use std::fs;

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 20"><rect width="30" height="10"/></svg>"#;
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\0\0\0;";

    fn kb(root: &Path) -> Source<'_> {
        Source {
            kb: "storie",
            root,
            rules: None,
        }
    }

    /// The first bytes are all this module looks at.
    fn png(tail: &str) -> Vec<u8> {
        [&b"\x89PNG\r\n\x1a\n"[..], tail.as_bytes()].concat()
    }

    /// A kb with `files`, inside a folder that holds other things.
    fn corpus(files: &[(&str, &[u8])]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("kb");
        fs::create_dir(&root).unwrap();
        for (rel, bytes) in files {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        (dir, root)
    }

    #[test]
    fn a_picture_is_found_beside_the_document_or_above_it() {
        let (_dir, root) = corpus(&[
            ("notes/img/Mare calmo.png", &png("near")),
            ("img/Mare calmo.png", &png("far")),
            ("img/barca.gif", GIF),
        ]);
        let mut pictures = Pictures::new(kb(&root), true);
        let near = pictures
            .of_src("notes/one.md", "img/Mare%20calmo.png?v=2#top")
            .unwrap();
        assert!(near.starts_with("images/mare-calmo-"), "{near}");
        assert!(near.ends_with(".png"), "{near}");
        let above = pictures.of_src("notes/one.md", "img/barca.gif").unwrap();
        assert!(above.ends_with(".gif"), "{above}");
        assert!(pictures
            .of_src("notes/one.md", "../img/barca.gif")
            .is_some());
        assert!(pictures.of_src("notes/one.md", "/img/barca.gif").is_some());

        let (items, notes) = pictures.finish().unwrap();
        assert_eq!(notes, Vec::<String>::new());
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].bytes, png("near"));
        assert_eq!(items[1].media_type, "image/gif");
    }

    #[test]
    fn the_same_picture_is_stored_once_and_keeps_its_name() {
        let (_dir, root) = corpus(&[("a.png", &png("x")), ("b/copy.png", &png("x"))]);
        let mut pictures = Pictures::new(kb(&root), true);
        let first = pictures.of_src("one.md", "a.png").unwrap();
        assert_eq!(pictures.of_src("two.md", "b/copy.png"), Some(first.clone()));
        assert_eq!(pictures.finish().unwrap().0.len(), 1);
        let mut again = Pictures::new(kb(&root), true);
        assert_eq!(again.of_src("one.md", "a.png"), Some(first));
    }

    #[test]
    fn what_cannot_be_shown_leaves_one_note() {
        let (_dir, root) = corpus(&[
            ("notes/.private/plan.png", &png("x")),
            ("notes/letter.png", b"Dear Egon"),
        ]);
        for (src, reason) in [
            ("gone.png", MISSING),
            ("", MISSING),
            ("../../outside.png", OUTSIDE),
            ("%2e%2e/%2e%2e/outside.png", OUTSIDE),
            ("file:///etc/hostname", OUTSIDE),
            (".private/plan.png", HIDDEN),
            ("%2eprivate/plan.png", HIDDEN),
            ("https://example.com/a.png", ON_THE_WEB),
            ("//example.com/a.png", ON_THE_WEB),
            ("letter.png", WRONG_KIND),
        ] {
            let mut pictures = Pictures::new(kb(&root), true);
            assert_eq!(pictures.of_src("notes/one.md", src), None, "{src}");
            assert_eq!(pictures.of_src("notes/one.md", src), None, "{src}");
            let (items, notes) = pictures.finish().unwrap();
            assert!(items.is_empty(), "{src}");
            assert_eq!(
                notes,
                [format!("The picture \"{src}\" of notes/one.md {reason}.")]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_the_kb_or_to_a_hidden_file() {
        use std::os::unix::fs::symlink;
        let (dir, root) = corpus(&[(".private/plan.png", &png("x"))]);
        fs::write(dir.path().join("secret.png"), png("secret")).unwrap();
        symlink(dir.path().join("secret.png"), root.join("out.png")).unwrap();
        symlink(root.join(".private/plan.png"), root.join("plan.png")).unwrap();
        let mut pictures = Pictures::new(kb(&root), true);
        assert_eq!(pictures.of_src("one.md", "out.png"), None);
        assert_eq!(pictures.of_src("one.md", "plan.png"), None);
        let (items, notes) = pictures.finish().unwrap();
        assert!(items.is_empty());
        assert!(notes[0].ends_with("lies outside the kb."), "{notes:?}");
        assert!(notes[1].ends_with("is a hidden file."), "{notes:?}");
    }

    #[test]
    fn a_picture_can_be_written_into_the_address() {
        let (_dir, root) = corpus(&[]);
        let mut pictures = Pictures::new(kb(&root), true);
        let data = STANDARD.encode(png("inline"));
        let broken = format!("data:image/png;base64,{}\n {}", &data[..8], &data[8..]);
        let href = pictures.of_src("one.md", &broken).unwrap();
        assert!(href.starts_with("images/figure-"), "{href}");
        let drawing = SVG.replace('"', "'");
        assert!(pictures
            .of_src("one.md", &format!("data:image/svg+xml,{drawing}"))
            .is_some());
        assert_eq!(pictures.of_src("one.md", "data:text/plain,Elmer"), None);
        let (items, notes) = pictures.finish().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].bytes, png("inline"));
        assert_eq!(items[1].media_type, "image/png");
        assert_eq!(Kind::of(&items[1].bytes), Some(Kind::Png));
        assert_eq!(
            notes,
            ["A picture written into one.md is not a PNG, JPEG, GIF or SVG."]
        );
    }

    #[test]
    fn a_plan_names_the_pictures_without_keeping_them() {
        let drawing = format!("<?xml version=\"1.0\"?>\n<!-- Elmer -->\n{SVG}");
        let (_dir, root) = corpus(&[("a.png", &png("x")), ("b.svg", drawing.as_bytes())]);
        let read = |draw: bool| {
            let mut pictures = Pictures::new(kb(&root), draw);
            for src in ["a.png", "b.svg", "gone.png"] {
                pictures.of_src("one.md", src);
            }
            pictures.finish().unwrap()
        };
        let (planned, plan_notes) = read(false);
        let (built, notes) = read(true);
        let names =
            |items: &[Picture]| -> Vec<String> { items.iter().map(|p| p.href.clone()).collect() };
        assert_eq!(names(&planned), names(&built));
        assert_eq!(plan_notes, notes);
        assert!(planned.iter().all(|p| p.bytes.is_empty()));
        assert!(built.iter().all(|p| Kind::of(&p.bytes) == Some(Kind::Png)));
    }

    /// A plan cannot know how large they become, so the book fails: a figure
    /// that only the book leaves out would go unnoticed.
    #[test]
    fn drawings_too_large_together_are_an_error_and_not_a_note() {
        let (_dir, root) = corpus(&[("a.svg", SVG.as_bytes())]);
        for (draw, fits) in [(true, false), (false, true)] {
            let mut pictures = Pictures {
                limit: SVG.len(),
                ..Pictures::new(kb(&root), draw)
            };
            assert!(pictures.of_src("one.md", "a.svg").is_some());
            let done = pictures.finish();
            assert_eq!(done.is_ok(), fits);
            assert!(fits || matches!(done, Err(Error::TooLarge(_))));
        }
    }

    #[test]
    fn the_files_are_named_once_in_order_and_up_to_a_number() {
        let (_dir, root) = corpus(&[
            ("b.png", &png("b")),
            ("a.svg", b"<svg><broken"),
            ("c/copy.png", &png("b")),
        ]);
        let mut pictures = Pictures::new(kb(&root), true);
        for src in ["c/copy.png", "b.png", "a.svg", "b.png?v=2", "gone.png"] {
            pictures.of_src("one.md", src);
        }
        let home = root.canonicalize().unwrap();
        // The drawing is not in the book, but it will be once it is mended, and
        // so will the one that is not there yet.
        let mut named = ["a.svg", "b.png", "c/copy.png"]
            .map(|rel| home.join(rel))
            .to_vec();
        named.push(root.join("gone.png"));
        named.sort();
        assert_eq!(pictures.files(), named);

        for n in 0..=crate::MAX_PICTURE_FILES {
            fs::write(root.join(format!("n{n}.png")), png("n")).unwrap();
            pictures.of_src("one.md", &format!("n{n}.png"));
        }
        let files = pictures.files();
        assert_eq!(files.len(), crate::MAX_PICTURE_FILES);
        assert!(files.iter().all(|file| file.exists()));
    }

    #[test]
    fn two_kbs_share_one_limit() {
        let (_dir, root) = corpus(&[("a.png", &png("Elmer"))]);
        let (_other, second) = corpus(&[("a.png", &png("Egon!")), ("b.png", &png("Elmer"))]);
        let mut pictures = Pictures {
            limit: png("Elmer").len() + 1,
            ..Pictures::new(kb(&root), true)
        };
        assert!(pictures.of_src("one.md", "a.png").is_some());
        pictures.enter(kb(&second), 1, " (lavoro)");
        assert_eq!(pictures.of_src("one.md", "a.png"), None);
        // The same picture costs nothing more.
        assert!(pictures.of_src("one.md", "b.png").is_some());
        let (items, notes) = pictures.finish().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(
            notes,
            [format!(
                "The picture \"a.png\" of one.md (lavoro) {TOO_MUCH}."
            )]
        );
    }

    #[test]
    fn a_drawing_of_a_page_becomes_a_picture() {
        let (_dir, root) = corpus(&[]);
        let mut pictures = Pictures::new(kb(&root), true);
        let drawing = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 90 30"><text y="20" fill="currentColor">Elmer</text></svg>"#;
        let href = pictures.of_svg(drawing).unwrap();
        assert!(href.starts_with("images/figure-"), "{href}");
        assert_eq!(pictures.of_svg(drawing), Some(href));
        assert_eq!(pictures.finish().unwrap().0.len(), 1);
    }

    #[test]
    fn a_drawing_that_needs_its_page_is_left_out() {
        let (_dir, root) = corpus(&[]);
        let mut pictures = Pictures::new(kb(&root), true);
        for body in [
            r#"<rect class="bar" width="9" height="9"/>"#,
            r#"<rect fill="var(--ink)" width="9" height="9"/>"#,
            "<style>rect{fill:red}</style><rect width='9' height='9'/>",
            "<foreignObject><p>Egon</p></foreignObject>",
        ] {
            let drawing = format!("<svg viewBox=\"0 0 9 9\">{body}</svg>");
            assert_eq!(pictures.of_svg(&drawing), None, "{body}");
        }
        let (items, notes) = pictures.finish().unwrap();
        assert!(items.is_empty());
        assert_eq!(
            notes,
            ["A drawing written into a document takes its look from the page around it and was left out."]
        );
    }
}

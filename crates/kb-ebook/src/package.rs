//! The EPUB 3.3 container.
//!
//! Folio reads the book through Calibre 6 and makes a KF8 file for the Kindle.
//! That decides some things here: the series is written twice (EPUB 3 and
//! Calibre's own pair), there is no cover page (both make one from the
//! picture), and the styles keep to what KF8 draws.

use crate::cover::Cover;
use crate::language;
use crate::pictures::Picture;
use crate::Error;
use sha2::{Digest as _, Sha256};
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::CompressionMethod;

/// The page with title and author. No name made from a file has a `_`, so the
/// names with one are free for the book itself.
pub(crate) const TITLE_PAGE: &str = "title_page";
/// Item ids of the package that a page may not take.
pub(crate) const RESERVED: [&str; 3] = ["nav", "cover", "style"];

#[derive(Clone, Copy)]
pub(crate) struct Package<'a> {
    /// `urn:uuid:` and the uuid.
    pub identifier: &'a str,
    pub title: &'a str,
    pub author: Option<&'a str>,
    pub language: &'a str,
    pub description: Option<&'a str>,
    pub year: Option<u16>,
    pub series: Option<&'a str>,
    pub number: Option<f32>,
    /// Folio's shelf. It goes there beside the file and is not written into
    /// it, but a book on another shelf is a changed book.
    pub category: Option<&'a str>,
    /// `2026-01-31T08:00:00Z`
    pub modified: &'a str,
    /// A novel's styles, or those of a document.
    pub prose: bool,
    pub cover: &'a Cover,
    /// XHTML that stands on the title page under the author.
    pub epigraph: Option<&'a str>,
    /// In reading order, never empty.
    pub pages: &'a [Page],
    pub pictures: &'a [Picture],
}

/// One file of the book. Its name has no extension and is its id too.
pub(crate) enum Page {
    /// A part of the manifest: a page with its title alone.
    Part { name: String, title: String },
    Chapter {
        name: String,
        title: String,
        /// The title of the part that begins on this page.
        opens: Option<String>,
        /// Stands under the last part in the table of contents.
        in_part: bool,
        /// Element id, text.
        headings: Vec<(String, String)>,
        /// The content of `<body>`.
        body: String,
    },
}

impl Page {
    fn name(&self) -> &str {
        match self {
            Page::Part { name, .. } | Page::Chapter { name, .. } => name,
        }
    }

    fn title(&self) -> &str {
        match self {
            Page::Part { title, .. } | Page::Chapter { title, .. } => title,
        }
    }
}

/// The file, and the digest of the shelf and of all in the file but the date.
pub(crate) fn epub(book: &Package<'_>) -> Result<(Vec<u8>, String), Error> {
    let mut out = Container::new();
    if let Some(category) = book.category {
        out.count("category", &[category.as_bytes()]);
    }
    out.stored("mimetype", b"application/epub+zip")?;
    out.text("META-INF/container.xml", &[CONTAINER])?;
    let dateless = package_document(&Package {
        modified: "",
        ..*book
    });
    out.dated("OEBPS/book.opf", &package_document(book), &dateless)?;
    out.text("OEBPS/nav.xhtml", &[&navigation(book)])?;
    let styles = if book.prose { PROSE } else { DOCUMENT };
    out.text("OEBPS/style.css", &[COMMON, styles])?;
    out.bytes(
        &format!("OEBPS/cover.{}", book.cover.extension),
        &book.cover.bytes,
    )?;

    let head = page_head(book.language, book.title);
    out.text(
        &format!("OEBPS/{TITLE_PAGE}.xhtml"),
        &[&head, &title_page(book), PAGE_END],
    )?;
    for page in book.pages {
        let head = page_head(book.language, page.title());
        let path = format!("OEBPS/{}.xhtml", page.name());
        match page {
            Page::Part { title, .. } => {
                let body = format!(
                    "<section epub:type=\"part\">\n<h1 class=\"part-title\">{}</h1>\n</section>",
                    escape(title)
                );
                out.text(&path, &[&head, &body, PAGE_END])?;
            }
            Page::Chapter { body, .. } => out.text(
                &path,
                &[
                    &head,
                    "<section epub:type=\"chapter\" class=\"chapter\">\n",
                    body,
                    "\n</section>",
                    PAGE_END,
                ],
            )?,
        }
    }
    for picture in book.pictures {
        out.bytes(&format!("OEBPS/{}", picture.href), &picture.bytes)?;
    }
    out.finish()
}

/// The zip file. Every entry has the same date: the bytes follow from the
/// content alone.
struct Container {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    options: SimpleFileOptions,
    digest: Sha256,
}

impl Container {
    fn new() -> Self {
        Self {
            zip: ZipWriter::new(Cursor::new(Vec::new())),
            options: SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(zip::DateTime::default())
                .unix_permissions(0o644),
            digest: Sha256::new(),
        }
    }

    /// The lengths keep the end of one file apart from the beginning of the
    /// next.
    fn count(&mut self, path: &str, pieces: &[&[u8]]) {
        let length: usize = pieces.iter().map(|piece| piece.len()).sum();
        self.digest.update((path.len() as u64).to_le_bytes());
        self.digest.update(path);
        self.digest.update((length as u64).to_le_bytes());
        for piece in pieces {
            self.digest.update(piece);
        }
    }

    /// Readers look for the `mimetype` at a fixed place, not compressed.
    fn stored(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error> {
        let options = self.options.compression_method(CompressionMethod::Stored);
        self.zip.start_file(path, options).map_err(failed)?;
        self.zip.write_all(bytes).map_err(failed)
    }

    fn bytes(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error> {
        self.count(path, &[bytes]);
        self.zip.start_file(path, self.options).map_err(failed)?;
        self.zip.write_all(bytes).map_err(failed)
    }

    /// A text file, given in pieces.
    fn text(&mut self, path: &str, pieces: &[&str]) -> Result<(), Error> {
        let pieces: Vec<&[u8]> = pieces.iter().map(|piece| piece.as_bytes()).collect();
        self.count(path, &pieces);
        self.zip.start_file(path, self.options).map_err(failed)?;
        for piece in pieces {
            self.zip.write_all(piece).map_err(failed)?;
        }
        Ok(())
    }

    /// A text file with a date in it; the digest takes the text without one.
    fn dated(&mut self, path: &str, text: &str, dateless: &str) -> Result<(), Error> {
        self.count(path, &[dateless.as_bytes()]);
        self.zip.start_file(path, self.options).map_err(failed)?;
        self.zip.write_all(text.as_bytes()).map_err(failed)
    }

    fn finish(self) -> Result<(Vec<u8>, String), Error> {
        let bytes = self.zip.finish().map_err(failed)?.into_inner();
        Ok((bytes, hex::encode(self.digest.finalize())))
    }
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Write(error.to_string())
}

/// Text for XML content and attributes. Characters that XML forbids even as
/// entities are left out.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

const CONTAINER: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
<rootfiles>
<rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/>
</rootfiles>
</container>
"#;

fn package_document(book: &Package<'_>) -> String {
    let mut out = String::with_capacity(2048 + 160 * (book.pages.len() + book.pictures.len()));
    let language = escape(book.language);
    let _ = write!(
        out,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" \
         unique-identifier=\"book_id\" xml:lang=\"{language}\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
         <dc:identifier id=\"book_id\">{}</dc:identifier>\n\
         <dc:title>{}</dc:title>\n",
        escape(book.identifier),
        escape(book.title),
    );
    if let Some(author) = book.author {
        let _ = write!(
            out,
            "<dc:creator id=\"book_author\">{}</dc:creator>\n\
             <meta refines=\"#book_author\" property=\"role\" scheme=\"marc:relators\">aut</meta>\n",
            escape(author)
        );
    }
    let _ = writeln!(out, "<dc:language>{language}</dc:language>");
    if let Some(description) = book.description {
        let _ = writeln!(
            out,
            "<dc:description>{}</dc:description>",
            escape(description)
        );
    }
    if let Some(year) = book.year {
        let _ = writeln!(out, "<dc:date>{year:04}</dc:date>");
    }
    let _ = writeln!(
        out,
        "<meta property=\"dcterms:modified\">{}</meta>",
        book.modified
    );
    if let Some(series) = book.series {
        let series = escape(series);
        let _ = write!(
            out,
            "<meta property=\"belongs-to-collection\" id=\"book_series\">{series}</meta>\n\
             <meta refines=\"#book_series\" property=\"collection-type\">series</meta>\n"
        );
        if let Some(number) = book.number {
            let _ = writeln!(
                out,
                "<meta refines=\"#book_series\" property=\"group-position\">{number}</meta>"
            );
        }
        let _ = writeln!(out, "<meta name=\"calibre:series\" content=\"{series}\"/>");
        if let Some(number) = book.number {
            let _ = writeln!(
                out,
                "<meta name=\"calibre:series_index\" content=\"{number}\"/>"
            );
        }
    }
    let _ = write!(
        out,
        "<meta name=\"cover\" content=\"cover\"/>\n\
         </metadata>\n\
         <manifest>\n\
         <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" \
         properties=\"nav\"/>\n\
         <item id=\"style\" href=\"style.css\" media-type=\"text/css\"/>\n\
         <item id=\"cover\" href=\"cover.{}\" media-type=\"{}\" properties=\"cover-image\"/>\n",
        book.cover.extension, book.cover.media_type,
    );
    let names = || std::iter::once(TITLE_PAGE).chain(book.pages.iter().map(Page::name));
    for name in names() {
        let _ = writeln!(
            out,
            "<item id=\"{name}\" href=\"{name}.xhtml\" media-type=\"application/xhtml+xml\"/>"
        );
    }
    for picture in book.pictures {
        let _ = writeln!(
            out,
            "<item id=\"{}\" href=\"{}\" media-type=\"{}\"/>",
            picture_id(&picture.href),
            escape(&picture.href),
            picture.media_type
        );
    }
    out.push_str("</manifest>\n<spine>\n");
    for name in names() {
        let _ = writeln!(out, "<itemref idref=\"{name}\"/>");
    }
    out.push_str("</spine>\n</package>\n");
    out
}

/// `images/riva-1a2b3c4d.png` as an XML name. The `_` keeps it apart from the
/// pages.
fn picture_id(href: &str) -> String {
    href.chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' => c,
            _ => '_',
        })
        .collect()
}

/// One line of the table of contents.
struct Entry<'a> {
    label: &'a str,
    href: String,
    under: Vec<Entry<'a>>,
}

fn contents(pages: &[Page]) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry<'_>> = Vec::with_capacity(pages.len());
    for page in pages {
        let href = format!("{}.xhtml", page.name());
        match page {
            Page::Part { title, .. } => entries.push(Entry {
                label: title,
                href,
                under: Vec::new(),
            }),
            Page::Chapter {
                title,
                opens,
                in_part,
                headings,
                ..
            } => {
                if let Some(part) = opens {
                    entries.push(Entry {
                        label: part,
                        href: href.clone(),
                        under: Vec::new(),
                    });
                }
                let under = headings
                    .iter()
                    .filter(|(_, text)| !text.trim().is_empty())
                    .map(|(id, text)| Entry {
                        label: text,
                        href: format!("{href}#{id}"),
                        under: Vec::new(),
                    })
                    .collect();
                let entry = Entry {
                    label: title,
                    href,
                    under,
                };
                match entries.last_mut() {
                    Some(part) if *in_part => part.under.push(entry),
                    _ => entries.push(entry),
                }
            }
        }
    }
    entries
}

fn write_entries(out: &mut String, entries: &[Entry<'_>]) {
    out.push_str("<ol>\n");
    for entry in entries {
        let _ = write!(
            out,
            "<li><a href=\"{}\">{}</a>",
            escape(&entry.href),
            escape(entry.label)
        );
        if !entry.under.is_empty() {
            out.push('\n');
            write_entries(out, &entry.under);
        }
        out.push_str("</li>\n");
    }
    out.push_str("</ol>\n");
}

fn navigation(book: &Package<'_>) -> String {
    let heading = language::contents(book.language);
    let mut out = page_head(book.language, book.title);
    let _ = writeln!(
        out,
        "<nav epub:type=\"toc\" id=\"toc\">\n<h1>{heading}</h1>"
    );
    write_entries(&mut out, &contents(book.pages));
    out.push_str("</nav>");
    // Where the text starts, for a reader that opens a new book there.
    let first_text = book
        .pages
        .iter()
        .find(|page| matches!(page, Page::Chapter { .. }));
    if let Some(page) = first_text {
        let _ = write!(
            out,
            "\n<nav epub:type=\"landmarks\" id=\"landmarks\" hidden=\"hidden\">\n<ol>\n\
             <li><a epub:type=\"bodymatter\" href=\"{}.xhtml\">{}</a></li>\n</ol>\n</nav>",
            page.name(),
            escape(page.title())
        );
    }
    out.push_str(PAGE_END);
    out
}

fn page_head(language: &str, title: &str) -> String {
    let language = escape(language);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" \
         xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{language}\" \
         xml:lang=\"{language}\">\n\
         <head>\n\
         <meta charset=\"utf-8\"/>\n\
         <title>{}</title>\n\
         <link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n\
         </head>\n\
         <body>\n",
        escape(title)
    )
}

const PAGE_END: &str = "\n</body>\n</html>\n";

fn title_page(book: &Package<'_>) -> String {
    let mut out = format!(
        "<section epub:type=\"titlepage\" class=\"title-page\">\n<h1 class=\"book-title\">{}</h1>\n",
        escape(book.title)
    );
    if let Some(author) = book.author {
        let _ = writeln!(out, "<p class=\"book-author\">{}</p>", escape(author));
    }
    if let Some(epigraph) = book.epigraph {
        let _ = writeln!(out, "<div class=\"epigraph\">\n{epigraph}\n</div>");
    }
    out.push_str("</section>");
    out
}

/// What both sheets share. KF8 draws no generated content, no flex and no
/// grid, and the reader chooses the font and its size: so none of them is
/// here, and every length follows the text.
const COMMON: &str = r#"body { margin: 0; padding: 0; }
h1, h2, h3, h4, h5, h6 {
  line-height: 1.25;
  text-indent: 0;
  page-break-after: avoid;
  break-after: avoid;
}
a { color: inherit; }
sup, sub { font-size: 0.75em; line-height: 0; }
sup a { text-decoration: none; }
img { max-width: 100%; height: auto; }
figure {
  margin: 1.2em 0;
  text-align: center;
  page-break-inside: avoid;
  break-inside: avoid;
}
figure p { text-align: center; text-indent: 0; }
figcaption { margin-top: 0.5em; font-size: 0.85em; text-align: center; }
p.figure-text { font-size: 0.9em; font-style: italic; text-align: center; text-indent: 0; }
hr { width: 30%; margin: 1.5em auto; border: 0; border-top: thin solid #888; }
table { margin: 1em 0; border-collapse: collapse; font-size: 0.8em; }
caption { margin-bottom: 0.5em; text-align: left; font-style: italic; }
th, td {
  padding: 0.3em 0.5em;
  border: thin solid #999;
  text-align: left;
  text-indent: 0;
  vertical-align: top;
}
th { font-weight: bold; }
td p, th p { margin: 0; text-align: left; text-indent: 0; }
p.caption { margin: 1em 0 0.5em; font-style: italic; text-align: left; text-indent: 0; }
div.row { margin: 0 0 0.9em; padding-top: 0.4em; border-top: thin solid #999; }
p.row-name {
  margin: 0 0 0.2em;
  font-weight: bold;
  text-align: left;
  text-indent: 0;
  page-break-after: avoid;
  break-after: avoid;
}
p.row-name i { font-weight: normal; }
p.cell { margin: 0 0 0.2em 1em; text-align: left; text-indent: 0; }
code, kbd { font-family: monospace; font-size: 0.85em; }
pre {
  margin: 1em 0;
  font-family: monospace;
  font-size: 0.8em;
  line-height: 1.35;
  text-align: left;
  text-indent: 0;
  white-space: pre-wrap;
  word-wrap: break-word;
  overflow-wrap: break-word;
}
pre code { font-size: 1em; }
blockquote.note {
  margin: 1em 0;
  padding: 0 0 0 0.8em;
  border-left: medium solid #888;
}
p.note-title, p.summary { font-weight: bold; text-indent: 0; }
.footnotes { margin-top: 2em; padding-top: 0.5em; border-top: thin solid #888; font-size: 0.85em; }
.footnotes p { text-indent: 0; }
nav ol { list-style-type: none; }
.title-page { text-align: center; }
h1.book-title { margin: 30% 0 0; font-size: 2.2em; text-align: center; }
p.book-author { margin: 1.5em 0 0; font-size: 1.2em; text-align: center; text-indent: 0; }
.epigraph { margin: 25% 0 0 40%; font-size: 0.9em; text-align: left; }
.epigraph p { margin: 0 0 0.4em; text-align: left; text-indent: 0; }
h1.part-title { margin: 40% 0 0; font-size: 1.8em; text-align: center; }
"#;

/// A novel: indented paragraphs without space between them.
const PROSE: &str = r#"p { margin: 0; text-align: justify; text-indent: 1.3em; }
p.first { text-indent: 0; }
p.break { margin: 1.1em 0; text-align: center; text-indent: 0; }
h1, h2, h3, h4, h5, h6 { font-weight: normal; text-align: center; }
h1 { margin: 18% 0 2em; font-size: 1.6em; }
h2 { margin: 2em 0 1em; font-size: 1.3em; }
h3, h4, h5, h6 { margin: 1.6em 0 0.8em; font-size: 1.1em; }
.chapter > h2:first-child { margin: 18% 0 1.8em; font-size: 1.5em; }
.chapter > h3:first-child { margin: 18% 0 1.8em; font-size: 1.4em; }
p.part { margin: 18% 0 0; font-size: 1.1em; text-align: center; text-indent: 0; }
p.part + h2, p.part + h3 { margin: 1.2em 0 1.8em; font-size: 1.4em; }
blockquote { margin: 1em 1.5em; }
ul, ol { margin: 1em 0; padding-left: 1.5em; }
li p { text-indent: 0; }
"#;

/// A text to work with: space between paragraphs, headings that stand out.
const DOCUMENT: &str = r#"p { margin: 0 0 0.7em; text-align: left; text-indent: 0; }
p.break { margin: 1.1em 0; text-align: center; }
h1, h2, h3, h4, h5, h6 { font-weight: bold; text-align: left; }
h1 { margin: 0 0 1em; font-size: 1.6em; }
h2 { margin: 1.6em 0 0.6em; font-size: 1.3em; }
h3 { margin: 1.4em 0 0.5em; font-size: 1.15em; }
h4, h5, h6 { margin: 1.2em 0 0.4em; font-size: 1em; }
.chapter > h2:first-child { margin-top: 0; font-size: 1.5em; }
p.part { margin: 0 0 1.5em; font-size: 1.1em; text-align: left; }
blockquote { margin: 1em 0 1em 1em; }
ul, ol { margin: 0 0 0.7em; padding-left: 1.5em; }
li p { margin-bottom: 0.3em; }
dt { font-weight: bold; }
dd { margin: 0 0 0.5em 1.5em; }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_safe_in_xml() {
        assert_eq!(
            escape("Elmer & \"Egon\" <1>\u{0}\u{b}"),
            "Elmer &amp; &quot;Egon&quot; &lt;1&gt;"
        );
    }

    #[test]
    fn the_styles_keep_to_what_a_kindle_draws() {
        for sheet in [COMMON, PROSE, DOCUMENT] {
            for never in ["px", "::", "content:", "flex", "grid", "@font-face", "rgb("] {
                assert!(!sheet.contains(never), "{never}");
            }
            assert_eq!(sheet.matches('{').count(), sheet.matches('}').count());
        }
    }
}

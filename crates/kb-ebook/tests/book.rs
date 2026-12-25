//! Whole books, made in a temporary folder and read back through the zip, as
//! a reader sees them.

use kb_core::scrub::{CompiledRule, OutboundCache};
use kb_ebook::{build, plan, starter, CoverSource, Doc, Ebook, Error, Input, Plan, Target};
use pretty_assertions::assert_eq;
use regex::Regex;
use resvg::usvg::roxmltree;
use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

/// Enough small words to tell the language.
const PROSE: &str =
    "Elmer scese alla riva e non disse che il mare era salito. L'acqua era fredda, \
ma la barca di Egon sembrava più vicina, e per un momento gli parve che non ci fosse una ragione \
per tornare a casa con la rete vuota.";

struct Kb {
    dir: TempDir,
    docs: Vec<Doc>,
}

impl Kb {
    /// Files by path; the Markdown and HTML ones are documents of the kb.
    fn new(files: &[(&str, &str)]) -> Self {
        let mut kb = Kb {
            dir: tempfile::tempdir().unwrap(),
            docs: Vec::new(),
        };
        for (rel, text) in files {
            kb.write(rel, text);
        }
        kb
    }

    fn write(&mut self, rel: &str, text: &str) {
        let path = self.dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let markdown = rel.ends_with(".md");
        if (markdown || rel.ends_with(".html")) && self.docs.iter().all(|d| d.rel != rel) {
            self.docs.push(Doc {
                rel: rel.to_string(),
                markdown,
            });
        }
    }

    fn rename(&mut self, from: &str, to: &str) {
        let root = self.dir.path();
        std::fs::create_dir_all(root.join(to).parent().unwrap()).unwrap();
        std::fs::rename(root.join(from), root.join(to)).unwrap();
        for doc in &mut self.docs {
            if let Some(rest) = doc.rel.strip_prefix(from) {
                doc.rel = format!("{to}{rest}");
            }
        }
    }

    fn input(&self, target: Target) -> Input<'_> {
        Input {
            kb: "storie",
            root: self.dir.path(),
            target,
            docs: &self.docs,
            rules: None,
            author: None,
            language: None,
        }
    }

    fn folder(&self, rel: &str) -> Ebook {
        build(&self.input(folder(rel))).unwrap()
    }

    fn file(&self, rel: &str) -> Ebook {
        build(&self.input(file(rel))).unwrap()
    }

    fn folder_error(&self, rel: &str) -> Error {
        plan(&self.input(folder(rel))).unwrap_err()
    }
}

fn folder(rel: &str) -> Target {
    Target::Folder(rel.to_string())
}

fn file(rel: &str) -> Target {
    Target::File(rel.to_string())
}

/// The entries of the zip in their order, as text where they are text.
fn entries(book: &Ebook) -> Vec<(String, String)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&book.bytes)).unwrap();
    (0..zip.len())
        .map(|at| {
            let mut entry = zip.by_index(at).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            (entry.name().unwrap().into_owned(), text)
        })
        .collect()
}

fn entry(book: &Ebook, name: &str) -> String {
    entries(book)
        .into_iter()
        .find(|(own, _)| own == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .1
}

fn opf(book: &Ebook) -> String {
    entry(book, "OEBPS/book.opf")
}

fn spine(book: &Ebook) -> Vec<String> {
    Regex::new(r#"<itemref idref="([^"]+)"/>"#)
        .unwrap()
        .captures_iter(&opf(book))
        .map(|found| found[1].to_string())
        .collect()
}

/// The list of the table of contents without the white space between tags.
fn contents(book: &Ebook) -> String {
    let nav = entry(book, "OEBPS/nav.xhtml");
    let toc = nav.split("</nav>").next().unwrap();
    let list = &toc[toc.find("<ol>").unwrap()..];
    let between = Regex::new(r">\s+<").unwrap();
    between.replace_all(list.trim(), "><").into_owned()
}

/// The entries that are pictures, as they are.
fn pictures(book: &Ebook) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&book.bytes)).unwrap();
    let mut found = Vec::new();
    for at in 0..zip.len() {
        let mut entry = zip.by_index(at).unwrap();
        let name = entry.name().unwrap().into_owned();
        if name.contains("/images/") {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            found.push((name, bytes));
        }
    }
    found
}

fn rule(pattern: &str, replacement: &str) -> OutboundCache {
    OutboundCache {
        strip_kb_prompt: false,
        rules: vec![CompiledRule {
            regex: Regex::new(pattern).unwrap(),
            replacement: replacement.to_string(),
        }],
    }
}

fn with_rule<'a>(kb: &'a Kb, target: Target, rules: &'a OutboundCache) -> Input<'a> {
    Input {
        rules: Some(rules),
        ..kb.input(target)
    }
}

/// The only page of a book that is one HTML document.
fn body_of(html: &str) -> String {
    let kb = Kb::new(&[("uno/pagina.html", html)]);
    entry(&kb.folder("uno"), "OEBPS/pagina.xhtml")
}

fn chapter_paths(plan: &Plan) -> Vec<&str> {
    plan.chapters.iter().map(|c| c.path.as_str()).collect()
}

fn assert_xml(name: &str, xml: &str) {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    if let Err(e) = roxmltree::Document::parse_with_options(xml, options) {
        panic!("{name}: {e} in {xml}");
    }
}

fn novel() -> Kb {
    let chapter = |title: &str| format!("# {title}\n\n{PROSE}\n\n***\n\n{PROSE}\n");
    let cut = format!(
        "{}\nNote dell'autore: questo capitolo va riscritto.\n\nSEGRETO\n",
        chapter("La rete")
    );
    Kb::new(&[
        ("romanzo/capitolo_10.md", &chapter("La foce")),
        ("romanzo/capitolo_2.md", &cut),
        ("romanzo/capitolo_1.md", &chapter("La riva")),
        (
            "romanzo/capitolo_1_alt.md",
            &chapter("La riva, prima stesura"),
        ),
        ("romanzo/intermezzo.md", &chapter("Intermezzo")),
        (
            "romanzo/ebook.toml",
            r#"title = "Il mare di Elmer"
author = "Serena Bianchi"
description = "Una barca & una rete."
year = 2026
series = "Due rive"
number = 1.5
category = "fiction/sf"
stop_before = ["Note dell'autore"]
skip = ["*_alt*"]

[[part]]
title = "Parte I"
chapters = ["capitolo_1.md", "intermezzo.md", "capitolo_[2-9]*"]

[[part]]
title = "Parte II"
chapters = ["capitolo_*"]
"#,
        ),
    ])
}

fn story() -> Kb {
    Kb::new(&[(
        "racconti/la-diga.md",
        &format!(
            "# La diga\n\nPer Egon, che sa nuotare.\n\n\
             ## Prima parte\n\n### La riva\n\n{PROSE}\n\n***\n\n{PROSE}\n\n### Il ponte\n\n{PROSE}\n\n\
             ## Seconda parte\n\n### La foce\n\n{PROSE}\n\n\
             ## Epilogo\n\n{PROSE}\n"
        ),
    )])
}

#[test]
fn a_novel_is_read_in_the_order_of_its_manifest() {
    let book = novel().folder("romanzo");
    assert_eq!(
        spine(&book),
        [
            "title_page",
            "part_01",
            "capitolo-1",
            "intermezzo",
            "capitolo-2",
            "part_02",
            "capitolo-10",
        ]
    );
    assert_eq!(
        contents(&book),
        "<ol><li><a href=\"part_01.xhtml\">Parte I</a><ol>\
         <li><a href=\"capitolo-1.xhtml\">La riva</a></li>\
         <li><a href=\"intermezzo.xhtml\">Intermezzo</a></li>\
         <li><a href=\"capitolo-2.xhtml\">La rete</a></li></ol></li>\
         <li><a href=\"part_02.xhtml\">Parte II</a><ol>\
         <li><a href=\"capitolo-10.xhtml\">La foce</a></li></ol></li></ol>"
    );
    assert!(entry(&book, "OEBPS/nav.xhtml").contains("<h1>Indice</h1>"));
    assert!(entry(&book, "OEBPS/part_01.xhtml").contains(">Parte I</h1>"));

    let cut = entry(&book, "OEBPS/capitolo-2.xhtml");
    assert!(cut.contains("la rete vuota"));
    assert!(!cut.contains("Note dell") && !cut.contains("SEGRETO"));

    let parts: Vec<_> = book
        .plan
        .chapters
        .iter()
        .map(|c| c.part.as_deref())
        .collect();
    assert_eq!(
        parts,
        [
            Some("Parte I"),
            Some("Parte I"),
            Some("Parte I"),
            Some("Parte II")
        ]
    );
    assert_eq!(book.plan.language, "it");
    assert_eq!(
        book.plan.file_name,
        "Il mare di Elmer - Serena Bianchi.epub"
    );
    assert_eq!(book.plan.manifest.as_deref(), Some("romanzo/ebook.toml"));
}

#[test]
fn the_package_is_an_epub_with_what_folio_reads() {
    let book = novel().folder("romanzo");
    let mut zip = zip::ZipArchive::new(Cursor::new(&book.bytes)).unwrap();
    let first = zip.by_index(0).unwrap();
    assert_eq!(first.name().unwrap(), "mimetype");
    assert_eq!(first.compression(), zip::CompressionMethod::Stored);
    drop(first);
    assert_eq!(&book.bytes[30..58], b"mimetypeapplication/epub+zip");

    let opf = opf(&book);
    for expected in [
        format!("<dc:identifier id=\"book_id\">{}<", book.plan.identifier).as_str(),
        "<dc:title>Il mare di Elmer</dc:title>",
        ">Serena Bianchi</dc:creator>",
        "property=\"role\" scheme=\"marc:relators\">aut<",
        "<dc:language>it</dc:language>",
        "<dc:description>Una barca &amp; una rete.</dc:description>",
        "<dc:date>2026</dc:date>",
        "property=\"belongs-to-collection\" id=\"book_series\">Due rive<",
        "property=\"collection-type\">series<",
        "property=\"group-position\">1.5<",
        "<meta name=\"calibre:series\" content=\"Due rive\"/>",
        "<meta name=\"calibre:series_index\" content=\"1.5\"/>",
        "<meta name=\"cover\" content=\"cover\"/>",
        "properties=\"cover-image\"",
    ] {
        assert!(opf.contains(expected), "{expected} not in {opf}");
    }
    // Everything listed is there, and everything there is listed.
    let href = Regex::new(r#"<item id="[^"]+" href="([^"]+)""#).unwrap();
    let mut listed: Vec<String> = href
        .captures_iter(&opf)
        .map(|found| format!("OEBPS/{}", &found[1]))
        .collect();
    let mut there: Vec<String> = entries(&book)
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| name.starts_with("OEBPS/") && name != "OEBPS/book.opf")
        .collect();
    listed.sort();
    there.sort();
    assert_eq!(listed, there);

    for (name, text) in entries(&book) {
        if name.ends_with(".xhtml") || name.ends_with(".opf") || name.ends_with(".xml") {
            assert_xml(&name, &text);
        }
    }
}

#[test]
fn a_file_with_parts_and_scenes() {
    let book = story().file("racconti/la-diga.md");
    assert_eq!(book.plan.title, "La diga");
    assert_eq!(
        spine(&book),
        [
            "title_page",
            "section-01",
            "section-02",
            "section-03",
            "section-04"
        ]
    );
    assert_eq!(
        contents(&book),
        "<ol><li><a href=\"section-01.xhtml\">Prima parte</a><ol>\
         <li><a href=\"section-01.xhtml\">La riva</a></li>\
         <li><a href=\"section-02.xhtml\">Il ponte</a></li></ol></li>\
         <li><a href=\"section-03.xhtml\">Seconda parte</a><ol>\
         <li><a href=\"section-03.xhtml\">La foce</a></li></ol></li>\
         <li><a href=\"section-04.xhtml\">Epilogo</a></li></ol>"
    );
    // The dedication stands on the title page and is no chapter.
    assert!(entry(&book, "OEBPS/title_page.xhtml").contains("Per Egon, che sa nuotare."));
    let titles: Vec<_> = book
        .plan
        .chapters
        .iter()
        .map(|c| c.title.as_str())
        .collect();
    assert_eq!(titles, ["La riva", "Il ponte", "La foce", "Epilogo"]);
    assert_eq!(book.plan.chapters[3].part, None);
    // Prose wears a novel's styles.
    assert!(entry(&book, "OEBPS/style.css").contains("text-indent: 1.3em"));
}

#[test]
fn a_long_opening_is_a_section_called_like_the_book() {
    let kb = Kb::new(&[(
        "diga.md",
        &format!("# La diga\n\n{PROSE}\n\n{PROSE}\n\n{PROSE}\n\n## La riva\n\n{PROSE}\n"),
    )]);
    let book = kb.file("diga.md");
    assert_eq!(spine(&book), ["title_page", "section-01", "section-02"]);
    assert_eq!(book.plan.chapters[0].title, "La diga");
    assert!(!entry(&book, "OEBPS/title_page.xhtml").contains("epigraph"));
}

#[test]
fn a_folder_without_a_manifest_is_in_natural_order() {
    let text = format!("# Titolo\n\n{PROSE}\n");
    let kb = Kb::new(&[
        ("due-mondi/14.md", &text),
        ("due-mondi/13_5.md", &text),
        ("due-mondi/2.md", &text),
        ("due-mondi/13.md", &text),
        ("due-mondi/README.md", &text),
        ("due-mondi/bozze/1.md", &text),
        ("due-mondi/note/a/1.md", &text),
        ("altro/1.md", &text),
    ]);
    let plan = plan(&kb.input(folder("due-mondi"))).unwrap();
    assert_eq!(
        chapter_paths(&plan),
        [
            "due-mondi/README.md",
            "due-mondi/2.md",
            "due-mondi/13.md",
            "due-mondi/13_5.md",
            "due-mondi/14.md",
        ]
    );
    assert_eq!(plan.title, "Titolo");
    assert_eq!(plan.manifest, None);
    assert_eq!(plan.manifest_path, "due-mondi/ebook.toml");
    assert_eq!(plan.cover, CoverSource::Drawn);
    assert_eq!(plan.notes.len(), 1);
    assert!(
        plan.notes[0].contains("`bozze`, `note`"),
        "{}",
        plan.notes[0]
    );
}

#[test]
fn a_folder_without_an_index_is_called_by_its_name() {
    let text = format!("# Uno\n\n{PROSE}\n");
    let kb = Kb::new(&[("libri/due-mondi/1.md", &text), ("indice/index.md", PROSE)]);
    let title = |rel: &str| plan(&kb.input(folder(rel))).unwrap().title;
    assert_eq!(title("libri/due-mondi"), "Due mondi");
    // An index without a heading has no title of its own.
    assert_eq!(title("indice"), "Indice");
}

#[test]
fn a_folder_without_documents_says_where_they_are() {
    let kb = Kb::new(&[
        ("libri/uno/1.md", PROSE),
        ("libri/due/1.md", PROSE),
        ("vuoto/nota.txt", "niente"),
    ]);
    let Error::Refused(message) = kb.folder_error("libri") else {
        panic!("not refused");
    };
    assert!(message.contains("`due`, `uno`"), "{message}");
    assert!(matches!(kb.folder_error("vuoto"), Error::Refused(_)));
    assert!(matches!(
        plan(&kb.input(file("vuoto/nota.txt"))),
        Err(Error::Refused(_))
    ));
}

#[test]
fn a_mistake_in_the_manifest_is_named_with_its_line() {
    let mut kb = novel();
    let cases = [
        ("author = \"Egon\"\ntitel = \"X\"\n", "line 2", "titel"),
        ("chapters = [\n  \"capitolo_1.md\",\n  \"capitolo_7*\",\n]\n", "line 3", "capitolo_7*"),
        ("\nskip = [\"bozza*\"]\n", "line 2", "bozza*"),
        ("category = \"Fiction\"\n", "line 1", "category"),
        ("year = 12026\n", "line 1", "year"),
        ("number = \"uno\"\n", "line 1", "number"),
        ("style = \"novel\"\n", "line 1", "prose"),
        ("year = 1\nyear = 2\n", "line 2", "duplicate"),
        ("\n\ncover = \"manca.png\"\n", "line 3", "cover"),
        ("cover = \"../../fuori.png\"\n", "line 1", "cover"),
        (
            "chapters = [\"*\"]\n[[part]]\ntitle = \"I\"\nchapters = [\"*\"]\n",
            "line 1",
            "[[part]]",
        ),
        (
            "[[part]]\ntitle = \"I\"\nchapters = [\"*\"]\n[[part]]\ntitle = \"II\"\nchapters = [\"*\"]\n",
            "line 5",
            "II",
        ),
    ];
    for (text, line, word) in cases {
        kb.write("romanzo/ebook.toml", text);
        let Error::Manifest(message) = kb.folder_error("romanzo") else {
            panic!("no manifest error for {text}");
        };
        assert!(message.starts_with("romanzo/ebook.toml: "), "{message}");
        assert!(
            message.contains(line) && message.contains(word),
            "{message}"
        );
    }
}

#[test]
fn the_manifest_of_a_file_has_no_chapters() {
    let mut kb = story();
    for text in [
        "chapters = [\"*\"]\n",
        "skip = [\"*\"]\n",
        "[[part]]\ntitle = \"I\"\nchapters = [\"*\"]\n",
    ] {
        kb.write("racconti/la-diga.ebook.toml", text);
        let error = plan(&kb.input(file("racconti/la-diga.md"))).unwrap_err();
        assert!(matches!(error, Error::Manifest(_)), "{error}");
        assert!(error.to_string().contains("line 1"), "{error}");
    }
    kb.write(
        "racconti/la-diga.ebook.toml",
        "title = \"La diga vecchia\"\n",
    );
    let plan = plan(&kb.input(file("racconti/la-diga.md"))).unwrap();
    assert_eq!(plan.title, "La diga vecchia");
}

#[test]
fn a_manifest_reaches_only_documents_of_the_kb() {
    let mut kb = Kb::new(&[("libro/1.md", PROSE), ("libro/privato.md", PROSE)]);
    kb.docs.retain(|doc| doc.rel != "libro/privato.md");
    assert_eq!(chapter_paths(&kb.folder("libro").plan), ["libro/1.md"]);
    kb.write(
        "libro/ebook.toml",
        "chapters = [\"1.md\", \"privato.md\"]\n",
    );
    assert!(kb.folder_error("libro").to_string().contains("privato.md"));
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_kb_is_not_followed() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("m.toml"), "title = \"SEGRETO\"\n").unwrap();
    let kb = Kb::new(&[("libro/1.md", PROSE)]);
    std::os::unix::fs::symlink(
        outside.path().join("m.toml"),
        kb.dir.path().join("libro/ebook.toml"),
    )
    .unwrap();
    let error = kb.folder_error("libro");
    assert!(matches!(error, Error::Refused(_)), "{error}");
    assert!(!error.to_string().contains("SEGRETO"));
}

#[test]
fn links_between_chapters_stay_in_the_book() {
    let kb = Kb::new(&[
        (
            "corso/a.md",
            "# Uno\n\nVai [alla riva](b.html#riva), [al secondo](b.html), \
             [allo stesso posto](b.html#manca) o [altrove](../altro/c.md).\n",
        ),
        (
            "corso/b.html",
            "<html lang=\"it\"><body><main><h1>Due</h1><p>Torna <a href=\"a.md\">al primo</a>.</p>\
             <h2 id=\"riva\">La riva</h2><p>Qui.</p></main></body></html>",
        ),
        ("altro/c.md", "# Tre\n\nFuori dal libro.\n"),
    ]);
    let book = kb.folder("corso");
    let a = entry(&book, "OEBPS/a.xhtml");
    assert!(a.contains("href=\"b.xhtml#riva\""), "{a}");
    assert_eq!(a.matches("href=\"b.xhtml\"").count(), 2, "{a}");
    assert!(a.contains("altrove") && !a.contains("altro/c"), "{a}");
    assert!(entry(&book, "OEBPS/b.xhtml").contains("href=\"a.xhtml\""));
}

#[test]
fn a_link_across_the_sections_of_a_file() {
    let kb = Kb::new(&[(
        "corso.html",
        "<html lang=\"it\"><body><main><h1>Corso</h1><h2 id=\"uno\">Uno</h2>\
         <p>Vedi <a href=\"#tavola\">la tavola</a>.</p>\
         <h2>Due</h2><p id=\"tavola\">Una tavola.</p></main></body></html>",
    )]);
    let book = kb.file("corso.html");
    let first = entry(&book, "OEBPS/section-01.xhtml");
    assert!(
        first.contains("href=\"section-02.xhtml#tavola\""),
        "{first}"
    );
}

#[test]
fn the_same_files_give_the_same_bytes() {
    let kb = novel();
    let before = kb.folder("romanzo");
    assert!(before.bytes == kb.folder("romanzo").bytes);

    let touched = std::fs::File::options()
        .write(true)
        .open(kb.dir.path().join("romanzo/capitolo_1.md"))
        .unwrap();
    touched
        .set_modified(SystemTime::now() + Duration::from_secs(3600))
        .unwrap();
    let after = kb.folder("romanzo");
    let modified = Regex::new(r"(dcterms:modified.>)\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ<").unwrap();
    for ((name, old), (_, new)) in entries(&before).into_iter().zip(entries(&after)) {
        if name == "OEBPS/book.opf" {
            assert!(old != new);
            assert_eq!(modified.replace(&old, "$1<"), modified.replace(&new, "$1<"));
        } else {
            assert!(old == new, "{name} changed");
        }
    }
}

#[test]
fn a_new_chapter_leaves_the_other_pages_alone() {
    let mut kb = Kb::new(&[("libro/2.md", PROSE), ("libro/Àncora.md", PROSE)]);
    let before = spine(&kb.folder("libro"));
    assert_eq!(before, ["title_page", "text-2", "ancora"]);
    kb.write("libro/1.md", PROSE);
    kb.write("libro/nav.md", PROSE);
    kb.write("libro/глава.md", PROSE);
    let after = spine(&kb.folder("libro"));
    assert_eq!(after.len(), 6);
    assert!(before.iter().all(|page| after.contains(page)), "{after:?}");
    let distinct: HashSet<_> = after.iter().collect();
    assert_eq!(distinct.len(), after.len());
    assert!(!after.contains(&"nav".to_string()));
}

#[test]
fn the_identity_is_the_place_in_the_kb_or_the_id() {
    let mut kb = Kb::new(&[("libro/1.md", "# Uno\n\nElmer.\n")]);
    let id = |kb: &Kb, rel: &str| plan(&kb.input(folder(rel))).unwrap().identifier;
    let first = id(&kb, "libro");
    assert!(first.starts_with("urn:uuid:") && first.len() == "urn:uuid:".len() + 36);

    kb.write("libro/1.md", "# Un altro titolo\n\nEgon.\n");
    kb.write("libro/ebook.toml", "title = \"Nuovo\"\n");
    assert_eq!(id(&kb, "libro"), first);
    kb.rename("libro", "archivio/libro");
    assert_ne!(id(&kb, "archivio/libro"), first);

    kb.write("archivio/libro/ebook.toml", "id = \"mare\"\n");
    let named = id(&kb, "archivio/libro");
    kb.rename("archivio/libro", "libro");
    assert_eq!(id(&kb, "libro"), named);
}

/// The plan without what the manifest itself changes.
fn without_manifest(mut plan: Plan) -> Plan {
    plan.manifest = None;
    plan.notes.clear();
    plan
}

#[test]
fn a_starter_manifest_gives_the_same_book() {
    let mut plain = Kb::new(&[
        (
            "libro/index.md",
            &format!("# Il \"mare\" \\ la riva\n\n{PROSE}\n"),
        ),
        ("libro/10.md", PROSE),
        ("libro/2 [bozza].md", PROSE),
        ("libro/altro/1.md", PROSE),
    ]);
    let before = plan(&plain.input(folder("libro"))).unwrap();
    let text = starter(&plain.input(folder("libro"))).unwrap();
    assert!(
        text.contains(
            "chapters = [\n    \"index.md\",\n    \"2 [bozza].md\",\n    \"10.md\",\n]\n"
        ),
        "{text}"
    );
    plain.write("libro/ebook.toml", &text);
    let after = plan(&plain.input(folder("libro"))).unwrap();
    assert_eq!(without_manifest(after), without_manifest(before));

    // A manifest that is already there keeps what it says.
    let mut parts = novel();
    let before = plan(&parts.input(folder("romanzo"))).unwrap();
    let text = starter(&parts.input(folder("romanzo"))).unwrap();
    parts.write("romanzo/ebook.toml", &text);
    assert_eq!(plan(&parts.input(folder("romanzo"))).unwrap(), before);

    let mut story = story();
    let target = || file("racconti/la-diga.md");
    let before = plan(&story.input(target())).unwrap();
    let text = starter(&story.input(target())).unwrap();
    assert!(
        !text.contains("chapters") && !text.contains("skip"),
        "{text}"
    );
    story.write("racconti/la-diga.ebook.toml", &text);
    let after = plan(&story.input(target())).unwrap();
    assert_eq!(without_manifest(after), without_manifest(before));
}

#[test]
fn what_is_shown_is_what_is_made() {
    let kb = novel();
    assert_eq!(
        plan(&kb.input(folder("romanzo"))).unwrap(),
        kb.folder("romanzo").plan
    );
    let kb = story();
    let target = file("racconti/la-diga.md");
    assert_eq!(
        plan(&kb.input(target.clone())).unwrap(),
        build(&kb.input(target)).unwrap().plan
    );
}

#[test]
fn the_generation_prompt_is_in_no_entry() {
    let kb = Kb::new(&[
        (
            "corso/a.html",
            "<html lang=\"it\"><head><title>Uno</title></head><body>\
             <template id=\"kb-prompt\">PAROLA-NASCOSTA</template>\
             <main><h1>Uno</h1><p>Testo.</p></main></body></html>",
        ),
        (
            "corso/b.md",
            "# Due\n\n<template id=\"kb-prompt\">\nPAROLA-NASCOSTA\n</template>\n\nTesto.\n",
        ),
    ]);
    for (name, text) in entries(&kb.folder("corso")) {
        assert!(!text.contains("PAROLA-NASCOSTA"), "{name}");
    }
}

#[test]
fn author_and_language_come_from_the_nearest_source() {
    let page = |author: &str, lang: &str| {
        format!(
            "<html lang=\"{lang}\"><head><meta name=\"author\" content=\"{author}\"></head>\
             <body><main><h1>Titolo</h1><p>Breve.</p></main></body></html>"
        )
    };
    let mut kb = Kb::new(&[
        ("uno/a.html", &page("Serena Bianchi", "fr")),
        ("uno/b.html", &page("Serena Bianchi", "fr")),
        ("due/a.html", &page("Serena Bianchi", "fr")),
        ("due/b.html", &page("Egon", "de")),
    ]);
    let look = |kb: &Kb, rel: &str| {
        let mut input = kb.input(folder(rel));
        input.author = Some("Elmer");
        input.language = Some("es");
        let plan = plan(&input).unwrap();
        (plan.author.unwrap(), plan.language)
    };
    let is = |author: &str, language: &str| (author.to_string(), language.to_string());
    assert_eq!(look(&kb, "uno"), is("Serena Bianchi", "fr"));
    // They disagree, and the text is too short to tell.
    assert_eq!(look(&kb, "due"), is("Elmer", "es"));
    kb.write(
        "uno/ebook.toml",
        "author = \"Egon\"\nlanguage = \"pt-BR\"\n",
    );
    assert_eq!(look(&kb, "uno"), is("Egon", "pt-BR"));
}

#[test]
fn the_file_name_is_safe_anywhere() {
    let mut kb = Kb::new(&[("a.md", "# Uno\n\nTesto.\n")]);
    let mut name = |title: &str| {
        kb.write(
            "a.ebook.toml",
            &format!("title = '''{title}'''\nauthor = \"Egon\"\n"),
        );
        plan(&kb.input(file("a.md"))).unwrap().file_name
    };
    assert_eq!(
        name("Che \"fine\": un/altro $mare?"),
        "Che fine un altro mare - Egon.epub"
    );
    assert_eq!(name("../-x"), "x - Egon.epub");
    let long = name(&"è".repeat(200));
    assert!(long.len() <= 150 && long.ends_with("è.epub"), "{long}");
}

#[test]
fn many_notes_are_counted() {
    let files: Vec<(String, &str)> = (1..=25)
        .map(|n| (format!("libro/{n}.md"), "# Solo un titolo\n"))
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(rel, text)| (rel.as_str(), *text))
        .collect();
    let notes = plan(&Kb::new(&files).input(folder("libro"))).unwrap().notes;
    assert_eq!(notes.len(), 21);
    assert_eq!(notes[0], "`libro/1.md` has no text.");
    assert!(notes[20].contains("5 more"), "{}", notes[20]);
}

#[test]
fn a_document_that_is_gone_is_an_error() {
    let kb = Kb::new(&[("libro/1.md", PROSE), ("libro/2.md", PROSE)]);
    std::fs::remove_file(kb.dir.path().join("libro/2.md")).unwrap();
    let error = kb.folder_error("libro");
    assert!(
        matches!(&error, Error::Read { path, .. } if path == "libro/2.md"),
        "{error}"
    );
}

/// `links` clip paths, each cut by the next.
fn endless_drawing(links: usize) -> String {
    let chain: String = (0..links)
        .map(|n| {
            let next = n + 1;
            format!("<clipPath id=\"c{n}\" clip-path=\"url(#c{next})\"><rect width=\"9\" height=\"9\"/></clipPath>")
        })
        .collect();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 9 9\">\
         <rect width=\"9\" height=\"9\" clip-path=\"url(#c0)\"/>{chain}</svg>"
    )
}

/// A filter that keeps five buffers of 576 MB.
const GREEDY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 1200"><filter id="f" x="-2" y="-2" width="5" height="5"><feFlood result="a"/><feFlood result="b"/><feFlood result="c"/><feFlood result="d"/><feFlood result="e"/><feMerge><feMergeNode in="a"/><feMergeNode in="b"/><feMergeNode in="c"/><feMergeNode in="d"/><feMergeNode in="e"/></feMerge></filter><rect width="1200" height="1200" filter="url(#f)"/></svg>"#;

#[test]
fn a_drawing_that_would_end_the_daemon_is_left_out_and_named() {
    let circle = endless_drawing(2).replace("url(#c2)", "url(#c0)");
    let mut kb = Kb::new(&[
        ("figure/catena.svg", &endless_drawing(40_000)),
        ("figure/cerchio.svg", &circle),
        ("figure/filtro.svg", GREEDY),
        (
            "figure.md",
            &format!(
                "# Figure\n\n![Una catena](figure/catena.svg)\n\n![Un cerchio](figure/cerchio.svg)\n\n\
                 ![Un filtro](figure/filtro.svg)\n\n<div>{}</div>\n",
                endless_drawing(20_000)
            ),
        ),
    ]);
    let planned = plan(&kb.input(file("figure.md"))).unwrap();
    let book = kb.file("figure.md");
    assert_eq!(planned, book.plan);
    assert!(pictures(&book).is_empty());
    assert_eq!(planned.notes.len(), 4, "{:?}", planned.notes);
    for name in ["catena", "cerchio", "filtro", "written into a document"] {
        assert!(
            planned
                .notes
                .iter()
                .any(|note| note.contains(name) && note.ends_with("could not be drawn.")),
            "{name}: {:?}",
            planned.notes
        );
    }

    for cover in ["catena", "filtro"] {
        kb.write(
            "figure.ebook.toml",
            &format!("cover = \"figure/{cover}.svg\"\n"),
        );
        let error = plan(&kb.input(file("figure.md"))).unwrap_err();
        assert!(
            matches!(&error, Error::Refused(text) if text.contains(cover)),
            "{error}"
        );
    }
}

/// As the tools write them: labels word by word, markers, style sheets with
/// references, patterns, shadows, layers of some opacity.
#[test]
fn the_drawings_of_diagram_tools_are_drawn() {
    let mut nodes = String::new();
    for n in 0..300 {
        let (x, y) = (n % 20 * 60, n / 20 * 60);
        nodes.push_str(&format!(
            r##"<g class="node default" transform="translate({x},{y})"><rect class="basic" width="40" height="24"/><g class="label"><text><tspan class="row" x="0" dy="1em"><tspan font-weight="normal">Nodo</tspan><tspan font-weight="normal"> {n}</tspan></tspan></text></g></g><path d="M{x} {y}h20v10l5 5" class="flow" marker-end="url(#m_point)"/>"##
        ));
    }
    let mermaid = format!(
        r##"<svg id="m" xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="-8 -8 1216 916" style="max-width: 1216px;"><style>#m .node rect{{fill:#ECECFF;stroke:#9370DB;filter:drop-shadow(1px 2px 2px rgba(0,0,0,.2))}}#m .flow{{fill:none;stroke:#333}}#m .marker{{fill:#333}}</style><g><marker id="m_point" class="marker" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="8" markerHeight="8" orient="auto"><path d="M0 0 L10 5 L0 10 z"/></marker><g class="root">{nodes}</g></g></svg>"##
    );
    let mut classes = String::new();
    let mut shapes = String::new();
    for n in 0..150 {
        classes.push_str(&format!(".c{n}{{fill:url(#g{n});clip-path:url(#k{n})}}"));
        shapes.push_str(&format!(
            r##"<linearGradient id="g{n}"{}><stop offset="0"/><stop offset="1" stop-color="red"/></linearGradient><clipPath id="k{n}"><rect class="c-none" width="600" height="400"/></clipPath><g class="c{n}"><path d="M{n} 0h9v9z"/></g>"##,
            if n > 0 { r##" href="#g0""## } else { "" }
        ));
    }
    let exported = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 400"><defs><style>{classes}.c-none{{fill:none}}</style></defs>{shapes}</svg>"#
    );
    let sketch = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="800" height="1100"><style type="text/css"><![CDATA[.overlay{fill:url(#streaks);mix-blend-mode:multiply}.shape{filter:url(#shadow)}]]></style><defs><pattern id="streaks" x="0" y="0" width="60" height="60" patternUnits="userSpaceOnUse"><path fill="#000" fill-opacity=".1" d="M0 0h9v60h-9zM20 0h3v60h-3z"/></pattern><filter id="shadow" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="4" in="SourceAlpha"/><feOffset dx="3" dy="5" result="o"/><feFlood flood-opacity=".3"/><feComposite in2="o" operator="in"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs><g class="shape"><rect width="780" height="1080" fill="#fff" stroke="#000"/></g><rect class="overlay" width="780" height="1080"/><mask id="labels" maskUnits="userSpaceOnUse" x="0" y="0" width="800" height="1100"><rect width="800" height="1100" fill="white"/><rect x="90" y="90" width="90" height="20" fill="black"/></mask><path d="M0 100 L800 900" stroke="#000" mask="url(#labels)"/></svg>"##;
    let bars: String = (0..12)
        .map(|n| {
            let (x, h) = (n * 60, 50 + n * 20);
            format!(r#"<g opacity=".8"><g opacity=".9"><rect x="{x}" y="{}" width="40" height="{h}" fill="url(#sky)" filter="url(#s)"/></g></g>"#, 400 - h)
        })
        .collect();
    let chart = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 760 420"><defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="navy"/><stop offset="1" stop-color="blue"/></linearGradient><filter id="s"><feDropShadow dx="2" dy="2" stdDeviation="3"/></filter></defs>{bars}</svg>"#
    );
    let kb = Kb::new(&[
        ("mermaid.svg", &mermaid),
        ("exported.svg", &exported),
        ("sketch.svg", sketch),
        ("chart.svg", &chart),
        (
            "figure.md",
            "# Figure\n\nEcco.\n\n![a](mermaid.svg)\n\n![b](exported.svg)\n\n![c](sketch.svg)\n\n![d](chart.svg)\n",
        ),
    ]);
    let book = kb.file("figure.md");
    assert_eq!(book.plan.notes, Vec::<String>::new());
    assert_eq!(pictures(&book).len(), 4);
}

#[test]
fn the_plan_names_every_drawing_the_book_will_lack() {
    let labels = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 90 90"><rect width="9" height="9"/><foreignObject width="90" height="20"><div>Elmer</div></foreignObject></svg>"#;
    let huge = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 9 9\">{}<rect width=\"9\" height=\"9\"/></svg>",
        " ".repeat(4 * 1024 * 1024)
    );
    let kb = Kb::new(&[
        ("etichette.svg", labels),
        ("enorme.svg", &huge),
        (
            "rotto.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect></svg>",
        ),
        (
            "figure.md",
            "# Figure\n\n![a](etichette.svg)\n\n![b](enorme.svg)\n\n![c](rotto.svg)\n",
        ),
    ]);
    let planned = plan(&kb.input(file("figure.md"))).unwrap();
    assert_eq!(
        planned.notes,
        ["etichette.svg", "enorme.svg", "rotto.svg"]
            .map(|name| format!("The picture \"{name}\" of figure.md could not be drawn."))
    );
    assert_eq!(planned, kb.file("figure.md").plan);
}

#[test]
fn headings_of_the_first_level_are_all_chapters() {
    let chapters = |source: &str| {
        let kb = Kb::new(&[("il-faro.md", source)]);
        let plan = plan(&kb.input(file("il-faro.md"))).unwrap();
        let titles: Vec<String> = plan.chapters.into_iter().map(|c| c.title).collect();
        (plan.title, titles)
    };
    let is = |title: &str, chapters: &[&str]| {
        let chapters: Vec<String> = chapters.iter().map(|c| c.to_string()).collect();
        (title.to_string(), chapters)
    };
    let two = format!("# Capitolo 1\n\n{PROSE}\n\n# Capitolo 2\n\n{PROSE}\n");
    assert_eq!(
        chapters(&format!("---\ntitle: Il mare\n---\n{two}")),
        is("Il mare", &["Capitolo 1", "Capitolo 2"])
    );
    assert_eq!(chapters(&two), is("Il faro", &["Capitolo 1", "Capitolo 2"]));
    // Nothing of its own before the next heading, or no other one.
    assert_eq!(
        chapters(&format!("# Il mare\n\n{two}")),
        is("Il mare", &["Capitolo 1", "Capitolo 2"])
    );
    assert_eq!(
        chapters(&format!("# Il mare\n\n# Unico\n\n{PROSE}\n")),
        is("Il mare", &["Unico"])
    );
    assert_eq!(
        chapters(&format!(
            "# Il mare\n\n## Uno\n\n{PROSE}\n\n## Due\n\n{PROSE}\n\n# Appendice\n\n{PROSE}\n"
        )),
        is("Il mare", &["Uno", "Due", "Appendice"])
    );

    let kb = Kb::new(&[
        ("il-faro.md", &two),
        ("il-faro.ebook.toml", "title = \"Il mare\"\n"),
    ]);
    let first = entry(&kb.file("il-faro.md"), "OEBPS/section-01.xhtml");
    assert!(first.contains(">Capitolo 1</h1>"), "{first}");
}

#[test]
fn a_title_that_must_not_be_shown_does_not_come_back_from_the_file_name() {
    let rules = rule("(?i)falco", "");
    let kb = Kb::new(&[
        ("falco.md", &format!("# Falco\n\n{PROSE}\n")),
        (
            "falco/falco.md",
            &format!("---\ntitle: Falco\n---\n{PROSE}\n"),
        ),
        ("note/progetto-falco.md", "Breve.\n"),
    ]);
    for target in [file("falco.md"), folder("falco")] {
        let book = build(&with_rule(&kb, target, &rules)).unwrap();
        assert_eq!(book.plan.title, "Senza titolo");
        assert_eq!(book.plan.file_name, "Senza titolo.epub");
        assert_eq!(book.plan.chapters[0].title, "Senza titolo");
        for (name, text) in entries(&book) {
            assert!(!name.to_lowercase().contains("falco"), "{name}");
            assert!(!text.to_lowercase().contains("falco"), "{name}: {text}");
        }
    }
    let chapter = build(&with_rule(&kb, folder("falco"), &rules)).unwrap();
    let page = spine(&chapter).pop().unwrap();
    let page = entry(&chapter, &format!("OEBPS/{page}.xhtml"));
    assert!(page.contains("<h1>Senza titolo</h1>"), "{page}");

    let mut input = with_rule(&kb, file("note/progetto-falco.md"), &rules);
    assert_eq!(plan(&input).unwrap().title, "Progetto");
    let rules = rule("Progetto falco", "");
    let kb = Kb::new(&[("Progetto-falco.md", "Breve.\n")]);
    input = with_rule(&kb, file("Progetto-falco.md"), &rules);
    assert_eq!(plan(&input).unwrap().title, "Untitled");
}

#[test]
fn the_rules_reach_the_drawings_and_the_names_of_the_pictures() {
    let drawing = |words: &str| {
        format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE svg [<!ENTITY ink \"#123456\">]>\n\
             <svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
             xmlns:x=\"urn:x\" viewBox=\"0 0 400 60\"><x:view zoom=\"1\"/>\
             <style><![CDATA[text > tspan {{ font-weight: bold }}]]></style>\
             <defs><g id=\"r\"><rect y=\"40\" width=\"90\" height=\"9\" fill=\"&ink;\"/></g></defs>\
             <use xlink:href=\"#r\"/>{words}</svg>"
        )
    };
    let label = |name: &str| {
        drawing(&format!(
            "<text y=\"20\">Il {name} &amp; il mare</text><text y=\"39\">{name}</text>"
        ))
    };
    let (secret, clean) = (label("Progetto Falco"), label("cane"));
    // Word by word, as diagram tools write it.
    let split = drawing(
        "<text><tspan x=\"0\" y=\"20\"><tspan>Progetto</tspan><tspan> Falco</tspan></tspan></text>",
    );
    let joined = drawing("<text><tspan x=\"0\" y=\"20\"><tspan>cane</tspan></tspan></text>");
    let page = |name: &str| {
        let words = name.replace(' ', "%20");
        format!(
            "<html lang=\"it\"><body><main><h1>Uno</h1><p>Testo.</p>\
             <img src=\"img/Progetto%20Falco.svg\"><img src=\"img/progetto-falco-2.svg\">\
             <img src=\"img/Progetto%20Falco.gif\"><img src=\"data:image/svg+xml,\
             <svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 300 60'>\
             <text y='40'>{words}</text></svg>\"></main></body></html>"
        )
    };
    let gif = "GIF89a\u{1}\0\u{1}\0\0\0\0;";
    let kb = |name: &str, drawing: &str, split: &str| {
        Kb::new(&[
            ("uno/pagina.html", &page(name)),
            ("uno/img/Progetto Falco.svg", drawing),
            ("uno/img/progetto-falco-2.svg", split),
            ("uno/img/Progetto Falco.gif", gif),
            ("uno/copertina.svg", drawing),
            ("uno/ebook.toml", "cover = \"copertina.svg\"\n"),
        ])
    };
    let rules = rule("(?i)progetto falco", "cane");
    let secret_kb = kb("Progetto Falco", &secret, &split);
    let book = build(&with_rule(&secret_kb, folder("uno"), &rules)).unwrap();
    let expected = kb("cane", &clean, &joined).folder("uno");
    assert_eq!(book.plan.notes, Vec::<String>::new());

    let shown = |book: &Ebook| -> Vec<Vec<u8>> {
        let mut pictures: Vec<_> = pictures(book).into_iter().map(|(_, bytes)| bytes).collect();
        pictures.sort();
        pictures
    };
    assert_eq!(pictures(&book).len(), 4);
    assert!(
        shown(&book) == shown(&expected),
        "a drawing shows what it must not"
    );
    let cover = |book: &Ebook| {
        let mut zip = zip::ZipArchive::new(Cursor::new(&book.bytes)).unwrap();
        let mut bytes = Vec::new();
        zip.by_name("OEBPS/cover.png")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    };
    assert!(
        cover(&book) == cover(&expected),
        "the cover shows what it must not"
    );
    for (name, text) in entries(&book) {
        assert!(!name.to_lowercase().contains("falco"), "{name}");
        assert!(
            name.ends_with(".png") || !text.to_lowercase().contains("falco"),
            "{name}: {text}"
        );
    }
    assert_eq!(
        plan(&with_rule(&secret_kb, folder("uno"), &rules)).unwrap(),
        book.plan
    );
}

#[test]
fn a_rule_matches_words_that_the_markup_splits() {
    let kb = Kb::new(&[(
        "uno/1.md",
        "# Progetto *Falco* al via\n\nIl progetto **Falco** e [progetto](https://example.com) falco.\n\n\
         ## Progetto `Falco`\n\nFine.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
    )]);
    let rules = rule("(?i)progetto falco", "[omesso]");
    let book = build(&with_rule(&kb, folder("uno"), &rules)).unwrap();
    assert_eq!(book.plan.chapters[0].title, "[omesso] al via");
    assert!(
        contents(&book).contains(">[omesso]</a>"),
        "{}",
        contents(&book)
    );
    let page = entry(&book, "OEBPS/text-1.xhtml");
    assert!(!page.contains("Falco"), "{page}");
    assert!(
        page.contains("Il [omesso] e <a href=\"https://example.com\">[omesso]</a>."),
        "{page}"
    );
    let single = plan(&with_rule(&kb, file("uno/1.md"), &rules)).unwrap();
    assert_eq!(single.title, "[omesso] al via");
}

#[test]
fn a_hidden_cover_is_refused() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 5 8\"><rect width=\"5\" height=\"8\"/></svg>";
    let mut kb = Kb::new(&[
        ("libro/1.md", PROSE),
        ("libro/.privato/piano.svg", svg),
        ("libro/.piano.svg", svg),
        ("libro/ebook.toml", ""),
    ]);
    let mut covers = vec![".privato/piano.svg", ".piano.svg"];
    #[cfg(unix)]
    {
        let link = kb.dir.path().join("libro/cover.svg");
        std::os::unix::fs::symlink(".privato/piano.svg", link).unwrap();
        covers.push("cover.svg");
    }
    for cover in covers {
        kb.write(
            "libro/ebook.toml",
            &format!("title = \"Uno\"\ncover = \"{cover}\"\n"),
        );
        let error = kb.folder_error("libro");
        assert!(matches!(error, Error::Manifest(_)), "{error}");
        let text = error.to_string();
        assert!(text.contains("line 2") && text.contains("hidden"), "{text}");
    }
}

#[test]
fn two_documents_of_one_name_are_two_books() {
    let mut kb = Kb::new(&[
        ("rapporto.md", "# Uno\n\nTesto.\n"),
        ("rapporto.html", "<h1>Uno</h1><p>Testo.</p>"),
        ("rapporto/1.md", "# Uno\n\nTesto.\n"),
    ]);
    let id = |kb: &Kb, target: Target| plan(&kb.input(target)).unwrap().identifier;
    let ids: HashSet<String> = [
        file("rapporto.md"),
        file("rapporto.html"),
        folder("rapporto"),
    ]
    .map(|target| id(&kb, target))
    .into();
    assert_eq!(ids.len(), 3);
    // Who writes an `id` means it.
    kb.write("rapporto.ebook.toml", "id = \"rapporto\"\n");
    assert_eq!(id(&kb, file("rapporto.md")), id(&kb, file("rapporto.html")));
}

#[test]
fn an_article_is_the_page_only_when_nothing_else_says_a_word() {
    let cards = body_of(
        "<body><h1>Schede</h1><section><p>Prima parte.</p></section>\
         <article class=\"card\"><p>Una scheda.</p></article><section>Terza parte.</section></body>",
    );
    for text in ["Prima parte.", "Una scheda.", "Terza parte."] {
        assert!(cards.contains(text), "{text} not in {cards}");
    }
    let framed = body_of(
        "<body><a href=\"#c\">Skip to content</a><header><p>Sito</p></header><nav>Indice</nav>\
         <div><div id=\"c\"><article><h1>Il testo</h1><p>Tutto qui.</p></article></div></div>\
         <aside>Altro</aside><script>var x;</script><style>p {}</style><footer>Piede</footer></body>",
    );
    assert!(framed.contains("Tutto qui."), "{framed}");
    for frame in ["Sito", "Indice", "Altro", "Piede", "var x"] {
        assert!(!framed.contains(frame), "{frame} in {framed}");
    }
}

#[test]
fn a_formula_keeps_what_its_numbers_are_worth() {
    let shown = |math: &str| {
        let page = body_of(&format!("<main><h1>F</h1><p>Vale {math}.</p></main>"));
        let from = page.find("Vale ").unwrap() + 5;
        let end = from + page[from..].find(".</p>").unwrap();
        page[from..end].to_string()
    };
    for (math, text) in [
        ("<msup><mn>10</mn><mn>6</mn></msup>", "10<sup>6</sup>"),
        ("<mfrac><mn>1</mn><mn>2</mn></mfrac>", "1/2"),
        (
            "<msubsup>\n <mi>x</mi>\n <mn>1</mn>\n <mn>2</mn>\n</msubsup>",
            "x<sub>1</sub><sup>2</sup>",
        ),
        (
            "<mfrac><mrow><mi>a</mi><mo>+</mo><mn>1</mn></mrow><mrow><mi>b</mi></mrow></mfrac>",
            "(a+1)/b",
        ),
        (
            "<munderover><mo>\u{2211}</mo><mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><mi>i</mi>",
            "\u{2211}<sub>i=1</sub><sup>n</sup>i",
        ),
        ("<msqrt><mn>2</mn></msqrt>", "\u{221a}2"),
        ("<msqrt><mi>x</mi><mo>+</mo><mn>1</mn></msqrt>", "\u{221a}(x+1)"),
        ("<mroot><mn>8</mn><mn>3</mn></mroot>", "<sup>3</sup>\u{221a}8"),
        (
            "<mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd><mtd><mn>4</mn></mtd></mtr></mtable>",
            "1 2; 3 4",
        ),
        (
            "<mi>sin</mi><mo>\u{2061}</mo><mi>x</mi><mo>\u{2062}</mo><mi>y</mi>",
            "sin xy",
        ),
        (
            "<semantics><annotation encoding=\"application/x-tex\">\\frac{1}{2} &lt; x</annotation></semantics>",
            "<code>\\frac{1}{2} &lt; x</code>",
        ),
    ] {
        assert_eq!(shown(&format!("<math>{math}</math>")), text, "{math}");
    }

    // KaTeX writes each formula twice, and its source a third time.
    let katex = r#"<span class="katex"><span class="katex-mathml"><math xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mrow><mi>N</mi><mo>=</mo><mfrac><mn>3</mn><mn>4</mn></mfrac><mo>⋅</mo><mn>1</mn><msup><mn>0</mn><mn>6</mn></msup></mrow><annotation encoding="application/x-tex">N = \frac{3}{4} \cdot 10^6</annotation></semantics></math></span><span class="katex-html" aria-hidden="true"><span class="base"><span class="mord mathnormal">N</span><span class="mrel">=</span></span><span class="base"><span class="mord"><span class="mord">3</span><span class="mord">4</span></span><span class="mord">1</span><span class="mord">0<span class="msupsub">6</span></span></span></span></span>"#;
    assert_eq!(shown(katex), "N=3/4⋅10<sup>6</sup>");
}

/// The table of contents has no markup.
#[test]
fn a_power_in_a_heading_is_one_in_the_contents() {
    let kb = Kb::new(&[(
        "uno/a.html",
        "<html lang=\"it\"><main><h1>Da 10<sup>6</sup> a CO<sub>2</sub>, il 1<sup>er</sup> e 10<sup>-3</sup></h1><p>Testo.</p></main></html>",
    )]);
    let plan = plan(&kb.input(folder("uno"))).unwrap();
    assert_eq!(plan.chapters[0].title, "Da 10⁶ a CO₂, il 1er e 10^-3");
}

#[test]
fn a_link_holds_no_other_link() {
    let page = body_of(
        "<main><h1>L</h1><p><a href=\"https://example.com\"><span id=\"y\">uno</span> <b id=\"z\">\
         <span id=\"w\">due</span></b></a> <a href=\"#y\">su</a></p></main>",
    );
    assert_xml("page", &page);
    let doc = roxmltree::Document::parse_with_options(
        &page,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )
    .unwrap();
    let links = doc.descendants().filter(|node| node.has_tag_name("a"));
    for link in links {
        assert!(
            link.descendants()
                .skip(1)
                .all(|inside| !inside.has_tag_name("a")),
            "{page}"
        );
    }
    for id in ["y", "z", "w"] {
        assert_eq!(
            page.matches(&format!("id=\"{id}\"")).count(),
            1,
            "{id}: {page}"
        );
    }
    assert!(page.contains("href=\"pagina.xhtml#y\""), "{page}");
}

#[test]
fn a_note_holds_nothing_a_terminal_obeys() {
    let kb = Kb::new(&[(
        "uno/a.html",
        "<main><h1>A</h1><p>Testo.</p><img src=\"&#27;]0;x&#7;&#155;2J.png\"></main>",
    )]);
    let notes = plan(&kb.input(folder("uno"))).unwrap().notes;
    assert_eq!(notes.len(), 1);
    assert!(
        notes[0].contains("]0;x") && !notes[0].contains(char::is_control),
        "{notes:?}"
    );
}

/// Compared one with another, these take a minute.
#[test]
fn a_hundred_thousand_missing_pictures_are_noted_at_once() {
    let images: String = (100_000..200_000)
        .map(|n| format!("<img src=\"https://example.com/foto/{n}.png\">"))
        .collect();
    let kb = Kb::new(&[(
        "uno/a.html",
        &format!("<main><h1>A</h1><p>Testo.</p>{images}</main>"),
    )]);
    let start = std::time::Instant::now();
    let notes = plan(&kb.input(folder("uno"))).unwrap().notes;
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    assert!(notes[0].contains("100000.png"), "{}", notes[0]);
    assert_eq!(notes[20], "And 99980 more like these.");
}

//! Whole books, made in a temporary folder and read back through the zip, as
//! a reader sees them.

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

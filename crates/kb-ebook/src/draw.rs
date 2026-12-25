//! SVG to PNG, with this crate's fonts only.

use crate::limits::{self, MAX_DEPTH};
use crate::pictures::Kind;
use crate::text;
use kb_core::reader_html::redact_text;
use kb_core::scrub::OutboundCache;
use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg::roxmltree::{self, Document};
use resvg::usvg::{
    Font, FontData, FontFamily, FontKey, FontResolver, FontStyle, ImageHrefResolver, ImageKind,
    Node, Options, Resolvers, Tree,
};
use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::Arc;

/// Bytes of one SVG.
const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;
/// Pixels on the longest side of a drawing at its own size.
const MAX_SIDE: f32 = 2400.0;
/// The same when the caller names the width: a cover is 2560 high.
const MAX_SIDE_ASKED: f32 = 4800.0;
/// Pixels of one PNG.
const MAX_PIXELS: f32 = 12_000_000.0;
/// Bytes and pixels of a picture inside a drawing. A small file can unpack to
/// gigabytes.
const MAX_INNER_BYTES: usize = 16 * 1024 * 1024;
const MAX_INNER_PIXELS: u64 = 24_000_000;

/// See `fonts/README.md`. The order is the [`FontKey`].
static FACES: [&[u8]; 6] = [
    include_bytes!("../fonts/Serif-400.ttf"),
    include_bytes!("../fonts/Serif-600.ttf"),
    include_bytes!("../fonts/Serif-400-italic.ttf"),
    include_bytes!("../fonts/Sans-400.ttf"),
    include_bytes!("../fonts/Sans-700.ttf"),
    include_bytes!("../fonts/Mono-400.ttf"),
];
const SERIF: u64 = 0;
const SERIF_BOLD: u64 = 1;
const SERIF_ITALIC: u64 = 2;
const SANS: u64 = 3;
const SANS_BOLD: u64 = 4;
const MONO: u64 = 5;

/// Draws `svg` as a PNG. `width` is the width in pixels, `None` its own size
/// (doubled for small drawings, for the sharp screens of e-readers), always
/// within a sane limit. `None` when it is not an SVG that can be drawn.
pub(crate) fn png(svg: &str, width: Option<u32>) -> Option<Vec<u8>> {
    let Drawing { tree, fit, size } = Drawing::new(svg, width)?;
    let mut page = Pixmap::new(size.0, size.1)?;
    // E-readers show a transparent picture on whatever is behind it, black in
    // some of them.
    page.fill(Color::WHITE);
    resvg::render(&tree, fit, &mut page.as_mut());
    page.encode_png().ok()
}

/// Would [`png`] draw it? Every reason not to is found before the first pixel.
pub(crate) fn is_drawable(svg: &str, width: Option<u32>) -> bool {
    Drawing::new(svg, width).is_some()
}

/// A drawing that was read and found to be within the limits.
struct Drawing {
    tree: Tree,
    /// From the drawing to the page.
    fit: Transform,
    /// Of the page, in pixels.
    size: (u32, u32),
}

impl Drawing {
    fn new(svg: &str, width: Option<u32>) -> Option<Self> {
        // Diagram tools put their labels in HTML inside the drawing, and only
        // some add plain text beside it (`<switch>`). A figure without its
        // words says something else than the author did.
        if svg.contains("<foreignObject") && !svg.contains("<switch") {
            return None;
        }
        let tree = parse(svg)?;
        // Nothing to see in it.
        tree.root().layer_bounding_box()?;
        let (w, h) = (tree.size().width(), tree.size().height());
        let (wanted, side) = match width {
            Some(pixels) => (pixels as f32 / w, MAX_SIDE_ASKED),
            None => (2.0, MAX_SIDE),
        };
        let scale = wanted
            .min(side / w.max(h))
            .min((MAX_PIXELS / (w * h)).sqrt());
        let pixels = |length: f32| ((length * scale).round() as u32).max(1);
        let size = (pixels(w), pixels(h));
        let fit = Transform::from_scale(size.0 as f32 / w, size.1 as f32 / h);
        limits::buffers_fit(&tree, fit, size.0, size.1).then_some(Self { tree, fit, size })
    }
}

/// The drawing after the outbound rules, which hold for its texts and its
/// attributes. `None` when it cannot be read, and so not cleaned. Every
/// drawing comes through here, a file as well as one written into a page.
pub(crate) fn redacted<'s>(svg: &'s str, rules: Option<&OutboundCache>) -> Option<Cow<'s, str>> {
    if rules.is_none_or(|cache| cache.rules.is_empty()) {
        return Some(Cow::Borrowed(svg));
    }
    let xml = read(svg)?;
    let root = xml.root_element();
    let mut out = String::with_capacity(svg.len());
    // The text that stands for all the texts of the element, and the element.
    let mut instead: Option<(Option<String>, roxmltree::Node<'_, '_>)> = None;
    let mut next = Some(root);
    while let Some(node) = next {
        let mut inside = false;
        if let Some(text) = node.text().filter(|_| node.is_text()) {
            match &mut instead {
                Some((whole, _)) if text.trim().is_empty() || whole.is_none() => {}
                Some((whole, _)) => text::escape(&whole.take().unwrap_or_default(), &mut out),
                None => text::escape(&redact_text(text, rules), &mut out),
            }
        } else if open(node, rules, &mut out) {
            inside = true;
            if node.has_tag_name("text") && instead.is_none() {
                instead = rule_across(node, rules).map(|text| (Some(text), node));
            }
        }
        next = node.first_child().filter(|_| inside);
        let mut at = node;
        while next.is_none() {
            if inside {
                let _ = write!(out, "</{}>", at.tag_name().name());
                instead = instead.filter(|(_, whole)| *whole != at);
            }
            if at == root {
                break;
            }
            next = at.next_sibling();
            if next.is_none() {
                at = at.parent()?;
                inside = true;
            }
        }
    }
    Some(out.into())
}

/// Diagram tools set each word or line of a label as a piece of its own. A
/// rule for two words matches only the whole label: that is then one text.
fn rule_across(label: roxmltree::Node<'_, '_>, rules: Option<&OutboundCache>) -> Option<String> {
    let pieces: Vec<String> = label
        .descendants()
        .filter(|node| node.is_text())
        .map(|text| redact_text(text.text().unwrap_or_default(), rules))
        .collect();
    ["", " "].iter().find_map(|between| {
        let whole = pieces.join(between);
        let whole = whole.split_whitespace().collect::<Vec<_>>().join(" ");
        let clean = redact_text(&whole, rules);
        (clean != whole).then_some(clean)
    })
}

/// Writes the opening tag of an element that usvg reads. `false`, and nothing
/// written, for what it leaves out: the elements and attributes that drawing
/// programs add for themselves.
fn open(node: roxmltree::Node<'_, '_>, rules: Option<&OutboundCache>, out: &mut String) -> bool {
    const SVG: &str = "http://www.w3.org/2000/svg";
    const XLINK: &str = "http://www.w3.org/1999/xlink";
    if !node.is_element() || !matches!(node.tag_name().namespace(), None | Some(SVG)) {
        return false;
    }
    out.push('<');
    out.push_str(node.tag_name().name());
    if node.parent_element().is_none() {
        text::attribute("xmlns", SVG, out);
        text::attribute("xmlns:xlink", XLINK, out);
    }
    for attribute in node.attributes() {
        let prefix = match attribute.namespace() {
            None => "",
            Some(XLINK) => "xlink:",
            Some(roxmltree::NS_XML_URI) => "xml:",
            Some(_) => continue,
        };
        let name = format!("{prefix}{}", attribute.name());
        text::attribute(&name, &redact_text(attribute.value(), rules), out);
    }
    out.push('>');
    true
}

/// A line of text as the serif face sets it.
pub(crate) struct Measured {
    /// Its width at font size 1, kerning included.
    pub width: f32,
    /// The characters our fonts do not have.
    pub missing: String,
}

/// Measures each text in the serif face of this weight.
pub(crate) fn measure(texts: &[&str], weight: u16) -> Vec<Measured> {
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1" font-family="serif" font-size="1000" font-weight="{weight}">"#
    );
    for (i, text) in texts.iter().enumerate() {
        let _ = write!(svg, r#"<text id="t{i}">{}</text>"#, escape(text));
    }
    svg.push_str("</svg>");
    let tree = parse(&svg);
    (0..texts.len())
        .map(|i| {
            let node = tree.as_ref().and_then(|t| t.node_by_id(&format!("t{i}")));
            let Some(Node::Text(text)) = node else {
                return Measured {
                    width: 0.0,
                    missing: String::new(),
                };
            };
            Measured {
                width: text.bounding_box().width() / 1000.0,
                missing: text
                    .layouted()
                    .iter()
                    .flat_map(|span| &span.positioned_glyphs)
                    .filter(|glyph| glyph.id.0 == 0)
                    .map(|glyph| glyph.text.as_str())
                    .collect(),
            }
        })
        .collect()
}

/// Text for an SVG: markup characters escaped, and the control characters XML
/// cannot hold left out.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\u{fffe}' | '\u{ffff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn read(svg: &str) -> Option<Document<'_>> {
    if svg.len() > MAX_SVG_BYTES {
        return None;
    }
    let options = roxmltree::ParsingOptions {
        // Illustrator writes one.
        allow_dtd: true,
        ..Default::default()
    };
    Document::parse_with_options(svg, options).ok()
}

/// Reads an SVG without touching the machine: fonts from [`FACES`], pictures
/// only from inside the drawing.
fn parse(svg: &str) -> Option<Tree> {
    let xml = read(svg)?;
    if !limits::nesting_fits(&xml) {
        return None;
    }
    let options = Options {
        font_family: "serif".to_owned(),
        // What a browser gives a text that names no size.
        font_size: 16.0,
        max_depth: MAX_DEPTH,
        ..Options::default()
    };
    let resolvers = Resolvers {
        image_href: ImageHrefResolver {
            resolve_data: Box::new(|_, data, _, _| inner_picture(data)),
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &OurFonts,
    };
    Tree::from_xmltree(&xml, &options, &resolvers).ok()
}

/// A picture inside a drawing, by its first bytes and not by the type it
/// claims.
fn inner_picture(data: Arc<Vec<u8>>) -> Option<ImageKind> {
    if data.len() > MAX_INNER_BYTES {
        return None;
    }
    let fits = |(w, h): (u32, u32)| u64::from(w) * u64::from(h) <= MAX_INNER_PIXELS;
    match Kind::of(&data)? {
        Kind::Png => fits(png_size(&data)?).then_some(ImageKind::PNG(data)),
        Kind::Jpeg => fits(jpeg_size(&data)?).then_some(ImageKind::JPEG(data)),
        Kind::Gif => fits(gif_size(&data)?).then_some(ImageKind::GIF(data)),
        Kind::Svg => None,
    }
}

/// Width and height from the IHDR chunk, which always comes first.
fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    let size = data.get(16..24)?;
    Some((
        u32::from_be_bytes(size[..4].try_into().ok()?),
        u32::from_be_bytes(size[4..].try_into().ok()?),
    ))
}

fn gif_size(data: &[u8]) -> Option<(u32, u32)> {
    let size = data.get(6..10)?;
    Some((
        u32::from(u16::from_le_bytes([size[0], size[1]])),
        u32::from(u16::from_le_bytes([size[2], size[3]])),
    ))
}

/// Walks the segments of a JPEG to its frame header.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        let head = data.get(at..at + 4)?;
        if head[0] != 0xff {
            return None;
        }
        match head[1] {
            // A fill byte before the marker.
            0xff => at += 1,
            // C4, C8 and CC are tables, the other C markers start a frame.
            0xc0..=0xcf if !matches!(head[1], 0xc4 | 0xc8 | 0xcc) => {
                let size = data.get(at + 5..at + 9)?;
                return Some((
                    u32::from(u16::from_be_bytes([size[2], size[3]])),
                    u32::from(u16::from_be_bytes([size[0], size[1]])),
                ));
            }
            _ => at += 2 + usize::from(u16::from_be_bytes([head[2], head[3]])),
        }
    }
}

struct OurFonts;

impl FontResolver for OurFonts {
    /// The first family of the list that says what kind it is decides, so
    /// `"Segoe UI", Georgia, serif` and `system-ui` both come out right.
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        let bold = font.weight() > 500;
        let family = font.families().iter().find_map(kind_of);
        let face = match family.unwrap_or(SERIF) {
            SANS if bold => SANS_BOLD,
            SERIF if font.style() != FontStyle::Normal => SERIF_ITALIC,
            SERIF if bold => SERIF_BOLD,
            face => face,
        };
        Some(FontKey(face))
    }

    /// Every face has the same characters, near enough: no other one helps.
    fn select_fallback(&self, _: char, _: &Font, _: &[FontKey]) -> Option<FontKey> {
        None
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let face: &'static [u8] = FACES.get(usize::try_from(key.0).ok()?)?;
        Some(FontData::new(face, 0))
    }
}

/// Serif, sans or mono, for a family whose name tells.
fn kind_of(family: &FontFamily) -> Option<u64> {
    const MONO_NAMES: [&str; 5] = ["mono", "courier", "consol", "menlo", "code"];
    const SANS_NAMES: [&str; 8] = [
        "sans",
        "arial",
        "helvetica",
        "inter",
        "roboto",
        "verdana",
        "segoe",
        "system-ui",
    ];
    const SERIF_NAMES: [&str; 5] = ["serif", "times", "georgia", "garamond", "palatino"];
    let name = match family {
        FontFamily::Monospace => return Some(MONO),
        FontFamily::SansSerif => return Some(SANS),
        FontFamily::Serif | FontFamily::Cursive | FontFamily::Fantasy => return Some(SERIF),
        FontFamily::Named(name) => name.to_lowercase(),
    };
    let has = |names: &[&str]| names.iter().any(|n| name.contains(n));
    if has(&MONO_NAMES) {
        Some(MONO)
    } else if has(&SANS_NAMES) {
        Some(SANS)
    } else if has(&SERIF_NAMES) {
        Some(SERIF)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use pretty_assertions::assert_eq;

    fn svg(attributes: &str, body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" {attributes}>{body}</svg>"#)
    }

    fn size_of(png: &[u8]) -> (u32, u32) {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        png_size(png).unwrap()
    }

    /// Pixels darker than the middle grey.
    fn ink(png: &[u8]) -> usize {
        Pixmap::decode_png(png)
            .unwrap()
            .pixels()
            .iter()
            .filter(|p| p.red() < 128)
            .count()
    }

    #[test]
    fn the_same_drawing_gives_the_same_png() {
        let drawing = svg(
            r#"viewBox="0 0 200 100""#,
            r#"<circle cx="50" cy="50" r="40"/><text x="90" y="60">Egon</text>"#,
        );
        assert_eq!(png(&drawing, None).unwrap(), png(&drawing, None).unwrap());
    }

    #[test]
    fn a_drawing_has_twice_its_own_size_or_the_width_asked_for() {
        let dot = r#"<circle cx="5" cy="5" r="4"/>"#;
        let boxed = svg(r#"viewBox="0 0 300 200""#, dot);
        assert_eq!(size_of(&png(&boxed, None).unwrap()), (600, 400));
        assert_eq!(size_of(&png(&boxed, Some(1500)).unwrap()), (1500, 1000));
        let sized = svg(r#"width="30" height="20" viewBox="0 0 300 200""#, dot);
        assert_eq!(size_of(&png(&sized, None).unwrap()), (60, 40));
    }

    #[test]
    fn a_huge_drawing_is_made_smaller() {
        let dot = r#"<circle cx="5" cy="5" r="4"/>"#;
        let wide = svg(r#"width="90000" height="30000""#, dot);
        assert_eq!(size_of(&png(&wide, None).unwrap()), (2400, 800));
        let tall = svg(r#"viewBox="0 0 100 9000""#, dot);
        let (w, h) = size_of(&png(&tall, Some(1600)).unwrap());
        assert!(w >= 1 && h <= 4800, "{w} x {h}");
        assert!(png(&svg("", &" ".repeat(MAX_SVG_BYTES)), None).is_none());
    }

    #[test]
    fn a_transparent_drawing_gets_white_paper() {
        let drawing = svg(
            r#"viewBox="0 0 10 10""#,
            r#"<rect width="2" height="2" fill="red"/>"#,
        );
        let page = Pixmap::decode_png(&png(&drawing, None).unwrap()).unwrap();
        let corner = page.pixel(19, 19).unwrap();
        assert_eq!(
            (corner.red(), corner.green(), corner.blue(), corner.alpha()),
            (255, 255, 255, 255)
        );
    }

    #[test]
    fn text_is_drawn_whatever_font_it_asks_for() {
        for family in ["No Such Font", "Fancy Mono", "Arial", "serif", ""] {
            let drawing = svg(
                r#"viewBox="0 0 300 60""#,
                &format!(
                    r#"<text x="5" y="40" font-size="40" font-family="{family}">Elmer</text>"#
                ),
            );
            assert!(ink(&png(&drawing, None).unwrap()) > 500, "{family}");
        }
    }

    #[test]
    fn a_family_name_picks_the_kind_of_letters() {
        let kind = |name: &str| kind_of(&FontFamily::Named(name.to_owned()));
        assert_eq!(kind("Fira Mono"), Some(MONO));
        assert_eq!(kind("Courier New"), Some(MONO));
        assert_eq!(kind("Lucida Console"), Some(MONO));
        assert_eq!(kind("Helvetica Neue"), Some(SANS));
        assert_eq!(kind("Open Sans"), Some(SANS));
        assert_eq!(kind("Georgia"), Some(SERIF));
        assert_eq!(kind("Whatever"), None);
    }

    #[test]
    fn figures_have_their_arrows_and_greek_letters() {
        for weight in [400, 600] {
            for text in measure(&["a → b ⇒ c", "α ≤ β ≈ π", "città, perché…"], weight)
            {
                assert_eq!(text.missing, "");
                assert!(text.width > 1.0);
            }
        }
        assert_eq!(measure(&["Mare 海"], 600)[0].missing, "海");
    }

    #[test]
    fn a_picture_inside_a_drawing_must_be_inside_it() {
        let black = png(
            &svg(
                r#"viewBox="0 0 10 10""#,
                r#"<rect width="10" height="10"/>"#,
            ),
            None,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("black.png");
        std::fs::write(&file, &black).unwrap();
        let show = |href: &str| {
            let drawing = svg(
                r#"viewBox="0 0 10 10""#,
                &format!(
                    r##"<rect width="1" height="1" fill="#eee"/><image width="10" height="10" href="{href}"/>"##
                ),
            );
            ink(&png(&drawing, None).unwrap())
        };
        let data = base64::engine::general_purpose::STANDARD.encode(&black);
        assert_eq!(show(&format!("data:image/png;base64,{data}")), 400);
        assert_eq!(show(file.to_str().unwrap()), 0);
        assert_eq!(show("https://example.com/black.png"), 0);
    }

    #[test]
    fn a_picture_that_unpacks_to_gigabytes_is_not_opened() {
        let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bomb.extend(60_000u32.to_be_bytes());
        bomb.extend(60_000u32.to_be_bytes());
        assert!(inner_picture(Arc::new(bomb)).is_none());
    }

    #[test]
    fn what_cannot_be_drawn_is_none() {
        assert!(png("Serena Bianchi", None).is_none());
        assert!(png("<svg", None).is_none());
        assert!(png(&svg(r#"viewBox="0 0 10 10""#, ""), None).is_none());
        let labels = r#"<rect width="9" height="9"/><foreignObject><p>Elmer</p></foreignObject>"#;
        assert!(png(&svg(r#"viewBox="0 0 10 10""#, labels), None).is_none());
    }
}

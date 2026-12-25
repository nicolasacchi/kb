//! The cover: a picture of the corpus, or one drawn from title and author.
//!
//! A drawn cover belongs to a series: title on warm paper above, a panel in
//! one dark ink below with a line ornament. Ink and ornament change from book
//! to book. It has to work in 16 greys at the width of a thumb, so the lines
//! are thick and the two tones far apart.

use crate::draw::{self, escape};
use crate::pictures::Kind;
use crate::Error;
use kb_core::scrub::OutboundCache;
use std::f32::consts::TAU;
use std::fmt::Write as _;
use std::path::Path;

/// Bytes of a cover file.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

const WIDTH: f32 = 1600.0;
const HEIGHT: f32 = 2560.0;
/// Where the paper ends and the ornament begins.
const PANEL: f32 = 1180.0;
const PANEL_HEIGHT: f32 = HEIGHT - PANEL;
const MARGIN: f32 = 130.0;
const COLUMN: f32 = WIDTH - 2.0 * MARGIN;
/// Top of the capitals of the title's first line.
const TOP: f32 = 140.0;

const TITLE_WEIGHT: u16 = 600;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TITLE_SIZE: f32 = 280.0;
const MAX_LINES: usize = 6;
/// Height of the title with an author under it, and without.
const TITLE_HEIGHT: f32 = 800.0;
const TITLE_HEIGHT_ALONE: f32 = 900.0;
const LEADING: f32 = 1.08;
const AUTHOR_SIZE: f32 = 84.0;

const PAPER: &str = "#f3ecdd";
/// Dark enough to be nearly black in grey, each with a colour of its own.
const INKS: [&str; 7] = [
    "#1f3a4f", "#5c2826", "#2c4536", "#3d3150", "#4d3a1f", "#17414a", "#2b2b30",
];

/// Draws into the panel, whose top left corner is 0, 0.
type Ornament = fn(&mut Dice, ink: &str) -> String;
const ORNAMENTS: [Ornament; 6] = [arcs, tide, grid, orbits, hatching, sun];

pub(crate) struct Cover {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
    pub extension: &'static str,
}

impl Cover {
    fn png(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            media_type: "image/png",
            extension: "png",
        }
    }
}

/// `path` is already known to lie inside the corpus. PNG and JPEG as they
/// are, SVG drawn 1600 pixels wide. Without `draw` an SVG is only checked, and
/// the cover is empty.
pub(crate) fn from_file(
    path: &Path,
    rules: Option<&OutboundCache>,
    draw: bool,
) -> Result<Cover, Error> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let unreadable = |source| Error::Read {
        path: name.to_string(),
        source,
    };
    if path.metadata().map_err(unreadable)?.len() > MAX_FILE_BYTES {
        return Err(Error::TooLarge(format!(
            "the cover {name} is larger than 20 MB"
        )));
    }
    let bytes = std::fs::read(path).map_err(unreadable)?;
    match Kind::of(&bytes) {
        Some(Kind::Png) => Ok(Cover::png(bytes)),
        Some(Kind::Jpeg) => Ok(Cover {
            bytes,
            media_type: "image/jpeg",
            extension: "jpg",
        }),
        Some(Kind::Svg) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|svg| draw::redacted(svg, rules))
            .and_then(|svg| {
                let width = Some(WIDTH as u32);
                if draw {
                    draw::png(&svg, width)
                } else {
                    draw::is_drawable(&svg, width).then(Vec::new)
                }
            })
            .map(Cover::png)
            .ok_or_else(|| {
                Error::Refused(format!(
                    "the cover {name} is an SVG that cannot be drawn; a PNG or JPEG of it will do"
                ))
            }),
        Some(Kind::Gif) | None => Err(Error::Refused(format!(
            "the cover {name} is not a PNG, JPEG or SVG"
        ))),
    }
}

/// 1600 x 2560. `seed` picks the ornament: the same book has the same cover
/// each time, another book another one.
pub(crate) fn drawn(title: &str, author: Option<&str>, seed: &[u8]) -> Result<Cover, Error> {
    draw::png(&design(title, author, seed), Some(WIDTH as u32))
        .map(Cover::png)
        .ok_or_else(|| Error::Write("the cover could not be drawn".to_owned()))
}

fn design(title: &str, author: Option<&str>, seed: &[u8]) -> String {
    let mut dice = Dice::new(seed);
    let ink = INKS[dice.below(INKS.len())];
    let ornament = ORNAMENTS[dice.below(ORNAMENTS.len())];
    let author = author.map(tidy).filter(|a| !a.is_empty());

    // The paper goes over the ornament, which may reach above its panel.
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}"><rect width="{WIDTH}" height="{HEIGHT}" fill="{ink}"/><g transform="translate(0 {PANEL})" fill="none" stroke="{PAPER}" stroke-width="10" stroke-linecap="round" stroke-linejoin="round">{}</g><rect width="{WIDTH}" height="{PANEL}" fill="{PAPER}"/><g font-family="serif" fill="{ink}">"#,
        ornament(&mut dice, ink)
    );
    let height = if author.is_some() {
        TITLE_HEIGHT
    } else {
        TITLE_HEIGHT_ALONE
    };
    if let Some(Fitted { size, lines }) = fit(&tidy(&cut(title)), height) {
        // Large letters carry white on their left: a little further out they
        // stand on the same line as the author's name.
        let x = MARGIN - size * 0.03;
        let mut y = TOP + size * 0.72;
        for line in &lines {
            let _ = write!(
                svg,
                r#"<text x="{x:.1}" y="{y:.1}" font-size="{size:.1}" font-weight="{TITLE_WEIGHT}">{}</text>"#,
                escape(line)
            );
            y += size * LEADING;
        }
    }
    if let Some(author) = author {
        let width = draw::measure(&[&author], 400)[0].width;
        let size = AUTHOR_SIZE.min(COLUMN / width);
        let y = PANEL - 80.0;
        let _ = write!(
            svg,
            r#"<text x="{MARGIN}" y="{y}" font-size="{size:.1}">{}</text>"#,
            escape(&author)
        );
    }
    svg.push_str("</g></svg>");
    svg
}

/// At most [`MAX_TITLE_CHARS`], ending with a whole word and an ellipsis when
/// something had to go.
fn cut(title: &str) -> String {
    let title = title.trim();
    if title.chars().count() <= MAX_TITLE_CHARS {
        return title.to_owned();
    }
    let head: String = title.chars().take(MAX_TITLE_CHARS - 1).collect();
    let whole = head
        .rsplit_once(' ')
        .map_or(head.as_str(), |(whole, _)| whole);
    format!(
        "{}…",
        whole.trim_end_matches(|c: char| !c.is_alphanumeric())
    )
}

/// One line with single spaces and printer's apostrophes, without the
/// characters our fonts would show as empty boxes (an emoji, mostly).
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = ' ';
    for c in text.chars() {
        let c = match c {
            '\'' if before.is_alphanumeric() => '’',
            // What an emoji leaves behind: joiners and variation selectors.
            '\u{200b}'..='\u{200d}' | '\u{fe00}'..='\u{fe0f}' => continue,
            c if c.is_whitespace() || c.is_control() => ' ',
            c => c,
        };
        out.push(c);
        before = c;
    }
    let missing = &draw::measure(&[&out], TITLE_WEIGHT)[0].missing;
    out.retain(|c| c.is_ascii() || !missing.contains(c));
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Fitted {
    size: f32,
    lines: Vec<String>,
}

/// The largest size at which `title` stands in the column within `height` and
/// [`MAX_LINES`], with lines of about the same length. One long word makes
/// the whole title smaller: it is never broken. `None` without a title.
fn fit(title: &str, height: f32) -> Option<Fitted> {
    let words = words(title);
    let mut texts: Vec<&str> = words.iter().map(String::as_str).collect();
    texts.extend(["n n", "n"]);
    let measured = draw::measure(&texts, TITLE_WEIGHT);
    let (measured, probe) = measured.split_at(words.len());
    let space = probe[0].width - 2.0 * probe[1].width;
    let widths: Vec<f32> = measured.iter().map(|m| m.width).collect();
    let widest = widths.iter().copied().fold(0.0, f32::max);
    if widest <= 0.0 {
        return None;
    }

    let mut size = MAX_TITLE_SIZE.min(COLUMN / widest);
    loop {
        for count in 1..=MAX_LINES.min(words.len()) {
            if size * (LEADING * (count - 1) as f32 + 1.0) > height {
                break;
            }
            if let Some(lines) = wrap(&words, &widths, space, count, COLUMN / size) {
                return Some(Fitted { size, lines });
            }
        }
        size *= 0.98;
    }
}

/// The words of a title. An elided article written apart (`dell' acqua`)
/// stays with its noun.
fn words(title: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in title.split_whitespace() {
        match words.last_mut() {
            Some(last) if last.ends_with(['\'', '’']) => {
                last.push(' ');
                last.push_str(word);
            }
            _ => words.push(word.to_owned()),
        }
    }
    words
}

/// Breaks the words into exactly `count` lines no wider than `limit`, leaving
/// as little and as even a gap as possible at their ends. `None` when they do
/// not go in.
fn wrap(
    words: &[String],
    widths: &[f32],
    space: f32,
    count: usize,
    limit: f32,
) -> Option<Vec<String>> {
    /// A line that ends with "di" or "the" reads badly; it costs as much as a
    /// gap of about a quarter of the line.
    const SHORT_END: f32 = 0.08;
    let total = words.len();
    // best[n][end]: the cost of the first `end` words in `n` lines, and where
    // the last of these lines starts.
    let mut best = vec![vec![(f32::INFINITY, 0); total + 1]; count + 1];
    best[0][0].0 = 0.0;
    for n in 1..=count {
        for end in n..=total {
            let mut width = -space;
            let short = end < total && words[end - 1].chars().count() <= 3;
            for start in (n - 1..end).rev() {
                width += space + widths[start];
                // The widest word fills its line exactly.
                if width > limit * 1.0001 {
                    break;
                }
                let gap = 1.0 - width / limit;
                let cost = best[n - 1][start].0 + gap * gap + if short { SHORT_END } else { 0.0 };
                if cost < best[n][end].0 {
                    best[n][end] = (cost, start);
                }
            }
        }
    }
    if best[count][total].0.is_infinite() {
        return None;
    }
    let mut lines = Vec::with_capacity(count);
    let mut end = total;
    for n in (1..=count).rev() {
        let start = best[n][end].1;
        lines.push(words[start..end].join(" "));
        end = start;
    }
    lines.reverse();
    Some(lines)
}

/// Numbers that look thrown and come out of the seed (FNV-1a, then
/// SplitMix64): the same on every machine and in every version.
struct Dice(u64);

impl Dice {
    fn new(seed: &[u8]) -> Self {
        Self(seed.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
        }))
    }

    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 to `n` - 1.
    fn below(&mut self, n: usize) -> usize {
        (((self.roll() >> 32) * n as u64) >> 32) as usize
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        // 24 bits are what an f32 holds exactly.
        low + (high - low) * ((self.roll() >> 40) as f32 / (1u32 << 24) as f32)
    }
}

/// Quarter circles nested in the corners of large tiles. Their ends meet at
/// the edges, so they join into paths.
fn arcs(dice: &mut Dice, _: &str) -> String {
    const TILE: f32 = 400.0;
    let mut out = String::new();
    for row in 0..4 {
        for column in 0..4 {
            let corner = dice.below(4);
            let (right, bottom) = (matches!(corner, 1 | 2), matches!(corner, 2 | 3));
            let x = TILE * (column + i32::from(right)) as f32;
            let y = TILE * (row + i32::from(bottom)) as f32;
            let sweep = i32::from(right == bottom);
            for ring in 0..5 {
                let r = 40.0 + 80.0 * ring as f32;
                let from = if right { x - r } else { x + r };
                let to = if bottom { y - r } else { y + r };
                let _ = write!(
                    out,
                    r#"<path d="M{from} {y}A{r} {r} 0 0 {sweep} {x} {to}"/>"#
                );
            }
        }
    }
    out
}

/// Long waves, flat and thin far away, high and thick near by.
fn tide(dice: &mut Dice, _: &str) -> String {
    const LINES: usize = 17;
    let height = dice.between(34.0, 60.0);
    let phase = dice.between(0.0, TAU);
    let waves = dice.between(1.2, 2.0);
    let mut out = String::new();
    for line in 0..LINES {
        let k = line as f32;
        let depth = k / (LINES - 1) as f32;
        let swell = 0.35 + 0.65 * (depth * TAU / 2.0).sin();
        let _ = write!(out, r#"<path stroke-width="{:.1}" d=""#, 6.0 + 0.9 * k);
        for step in 0..=40 {
            let x = -20.0 + 41.0 * step as f32;
            let angle = x / WIDTH * TAU * waves;
            let y = 70.0
                + (PANEL_HEIGHT - 60.0) * depth
                + height * swell * (angle + phase + 0.33 * k).sin()
                + height * 0.6 * (angle / 2.0 - phase + 0.2 * k).sin();
            let _ = write!(out, "{}{x} {y:.1}", if step == 0 { 'M' } else { 'L' });
        }
        out.push_str(r#""/>"#);
    }
    out
}

/// Squares in rows, one of them loose.
fn grid(dice: &mut Dice, _: &str) -> String {
    const COLUMNS: usize = 7;
    const ROWS: usize = 6;
    const CELL: f32 = 150.0;
    const STEP: f32 = CELL + 48.5;
    let loose = (1 + dice.below(COLUMNS - 2), 1 + dice.below(ROWS - 2));
    let tilt = dice.between(14.0, 32.0) * if dice.below(2) == 0 { -1.0 } else { 1.0 };
    let top = (PANEL_HEIGHT - STEP * (ROWS - 1) as f32 - CELL) / 2.0;
    let place =
        |column: usize, row: usize| (MARGIN - 0.5 + STEP * column as f32, top + STEP * row as f32);
    let mut out = String::new();
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            if (column, row) != loose {
                let (x, y) = place(column, row);
                let _ = write!(
                    out,
                    r#"<rect x="{x:.1}" y="{y:.1}" width="{CELL}" height="{CELL}"/>"#
                );
            }
        }
    }
    let (x, y) = place(loose.0, loose.1);
    let _ = write!(
        out,
        r#"<rect x="{x:.1}" y="{y:.1}" width="{CELL}" height="{CELL}" fill="{PAPER}" transform="rotate({tilt:.1} {:.1} {:.1}) translate(14 22)"/>"#,
        x + CELL / 2.0,
        y + CELL / 2.0
    );
    out
}

/// Circles around a sun, with a few planets on them.
fn orbits(dice: &mut Dice, ink: &str) -> String {
    const SUN: f32 = 84.0;
    const RINGS: usize = 9;
    const PLANETS: usize = 5;
    let x = WIDTH * dice.between(0.3, 0.7);
    let y = PANEL_HEIGHT * dice.between(0.42, 0.62);
    let mut angle = dice.between(0.0, TAU);
    let mut out = format!(r#"<circle cx="{x:.1}" cy="{y:.1}" r="{SUN}" fill="{PAPER}"/>"#);
    for ring in 1..=RINGS {
        let r = SUN + 128.0 * ring as f32;
        let _ = write!(
            out,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{r}" stroke-width="7"/>"#
        );
        if ring > PLANETS {
            continue;
        }
        angle += dice.between(1.7, 2.9);
        let size = [26, 34, 44, 56][dice.below(4)];
        // The rim in the colour of the ground parts the planet from its orbit.
        let _ = write!(
            out,
            r#"<circle cx="{:.1}" cy="{:.1}" r="{size}" fill="{PAPER}" stroke="{ink}" stroke-width="22"/>"#,
            x + r * angle.cos(),
            y + r * angle.sin()
        );
    }
    out
}

/// Five bands of slanted strokes, each with its own density.
fn hatching(dice: &mut Dice, _: &str) -> String {
    const BANDS: usize = 5;
    const SLANT: f32 = 240.0;
    let band = PANEL_HEIGHT / BANDS as f32;
    let mut out = String::from(r#"<g stroke-linecap="butt">"#);
    for n in 0..BANDS {
        let gap = [34.0, 46.0, 62.0, 84.0][dice.below(4)];
        let rising = (n + dice.below(2)) % 2 == 1;
        let (top, bottom) = (band * n as f32 + 16.0, band * (n + 1) as f32 - 16.0);
        let _ = write!(out, r#"<path stroke-width="{:.1}" d=""#, gap * 0.28);
        let mut x = -SLANT;
        while x < WIDTH {
            let (low, high) = if rising {
                (x, x + SLANT)
            } else {
                (x + SLANT, x)
            };
            let _ = write!(out, "M{low} {bottom:.1}L{high} {top:.1}");
            x += gap;
        }
        out.push_str(r#""/>"#);
    }
    out.push_str("</g>");
    out
}

/// A disc cut by lines that widen downwards, as over water.
fn sun(dice: &mut Dice, _: &str) -> String {
    const STRIPES: usize = 12;
    let r = dice.between(500.0, 570.0);
    let x = WIDTH / 2.0 + dice.between(-150.0, 150.0);
    let y = PANEL_HEIGHT / 2.0;
    let stripe = 2.0 * r / STRIPES as f32;
    let mut out = format!(
        r##"<clipPath id="disc"><circle cx="{x:.1}" cy="{y:.1}" r="{r:.1}"/></clipPath><g clip-path="url(#disc)" fill="{PAPER}" stroke="none">"##
    );
    for n in 0..STRIPES {
        let share = 0.93 - 0.68 * n as f32 / (STRIPES - 1) as f32;
        let _ = write!(
            out,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}"/>"#,
            x - r,
            y - r + stripe * n as f32,
            2.0 * r,
            stripe * share
        );
    }
    out.push_str("</g>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::collections::HashSet;

    const LONG: &str = "Una storia abbastanza lunga da occupare più di una riga, e poi \
                        ancora un'altra, con dell'acqua e un finale rimasto aperto";

    fn size_of(png: &[u8]) -> (u32, u32) {
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (number(16), number(20))
    }

    #[test]
    fn a_book_has_the_same_cover_each_time() {
        let cover = || drawn("Il token successivo", Some("Serena Bianchi"), b"token").unwrap();
        let first = cover();
        assert_eq!(size_of(&first.bytes), (1600, 2560));
        assert_eq!((first.media_type, first.extension), ("image/png", "png"));
        assert!(first.bytes == cover().bytes);
    }

    #[test]
    fn books_have_different_covers() {
        let covers: HashSet<String> = (0..40u8).map(|n| design("Due mondi", None, &[n])).collect();
        assert_eq!(covers.len(), 40);
    }

    #[test]
    fn every_ornament_can_be_drawn() {
        for (n, ornament) in ORNAMENTS.iter().enumerate() {
            let lines = ornament(&mut Dice::new(b"Elmer"), INKS[0]);
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{PANEL_HEIGHT}"><g stroke="black">{lines}</g></svg>"#
            );
            assert!(draw::png(&svg, Some(160)).is_some(), "ornament {n}");
        }
    }

    #[test]
    fn titles_of_any_length_stay_inside_the_margins() {
        let endless = "Egon conta le onde del mare ".repeat(11);
        let one_word = "Supercalifragilistichespiralidoso".repeat(3);
        for title in ["Io", "Notturno", "Due mondi", LONG, &endless, &one_word] {
            let title = tidy(&cut(title));
            let fitted = fit(&title, TITLE_HEIGHT).unwrap();
            let lines: Vec<&str> = fitted.lines.iter().map(String::as_str).collect();
            assert_eq!(lines.join(" "), title);
            assert!(lines.len() <= MAX_LINES, "{lines:?}");
            assert!(fitted.size <= MAX_TITLE_SIZE);
            let height = fitted.size * (LEADING * (lines.len() - 1) as f32 + 1.0);
            assert!(height <= TITLE_HEIGHT, "{lines:?}: {height}");
            for line in draw::measure(&lines, TITLE_WEIGHT) {
                let width = line.width * fitted.size;
                assert!(width <= COLUMN + 2.0, "{lines:?}: {width}");
            }
        }
    }

    #[test]
    fn a_short_title_is_large_and_a_long_one_uses_its_lines() {
        assert_eq!(fit("Io", TITLE_HEIGHT).unwrap().size, MAX_TITLE_SIZE);
        let long = fit(&tidy(LONG), TITLE_HEIGHT).unwrap();
        assert!(long.lines.len() >= 4, "{:?}", long.lines);
        assert!(long.size > 100.0, "{}", long.size);
        assert!(fit("", TITLE_HEIGHT).is_none());
    }

    #[test]
    fn a_title_beyond_200_characters_ends_with_an_ellipsis() {
        let title = cut(&"Egon conta le onde ".repeat(16));
        assert!(title.ends_with(" onde Egon…"), "{title}");
        assert!(title.chars().count() <= MAX_TITLE_CHARS);
        let exact = "a".repeat(MAX_TITLE_CHARS);
        assert_eq!(cut(&exact), exact);
    }

    #[test]
    fn an_elided_article_stays_with_its_word() {
        assert_eq!(
            words(&tidy("Il giro dell' isola")),
            ["Il", "giro", "dell’ isola"]
        );
        assert_eq!(words(&tidy("L'arte di Egon")), ["L’arte", "di", "Egon"]);
    }

    #[test]
    fn a_title_is_text_and_never_markup() {
        let title = "Elmer & <Egon> \"1 < 2\"\u{1}\n";
        let svg = design(title, Some("Bianchi & figli"), b"x");
        assert!(svg.contains("&amp;") && !svg.contains("<Egon"), "{svg}");
        assert!(drawn(title, Some("Bianchi & figli"), b"x").is_ok());
    }

    #[test]
    fn what_the_font_lacks_is_left_out() {
        assert_eq!(tidy("🚀 Piano  di\u{a0}Egon ❤️"), "Piano di Egon");
        assert!(drawn("🚀", None, b"x").is_ok());
    }

    #[test]
    fn a_cover_without_an_author_has_only_the_title() {
        let texts = |author| design("Notturno", author, b"x").matches("<text").count();
        assert_eq!(texts(Some("Serena Bianchi")), 2);
        assert_eq!(texts(Some("  ")), 1);
        assert_eq!(texts(None), 1);
    }

    #[test]
    fn a_cover_file_is_known_by_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            from_file(&path, None, true)
        };
        let png = file("cover.jpg", b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert_eq!(png.extension, "png");
        assert_eq!(png.bytes, b"\x89PNG\r\n\x1a\nrest");
        let jpeg = file("photo", b"\xff\xd8\xff\xe0rest").unwrap();
        assert_eq!((jpeg.extension, jpeg.media_type), ("jpg", "image/jpeg"));
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 5 8"><rect width="5" height="8"/></svg>"#;
        assert_eq!(
            size_of(&file("cover.svg", svg).unwrap().bytes),
            (1600, 2560)
        );
        for (name, bytes) in [
            ("cover.png", &b"Dear Elmer"[..]),
            ("cover.gif", &b"GIF89a"[..]),
        ] {
            match file(name, bytes) {
                Err(Error::Refused(text)) => {
                    assert!(text.contains(name) && text.contains("PNG, JPEG or SVG"));
                }
                other => panic!("{name}: {:?}", other.map(|c| c.extension)),
            }
        }
    }
}

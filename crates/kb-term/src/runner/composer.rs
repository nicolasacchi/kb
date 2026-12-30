//! Is the input box of the tool on the screen empty?
//!
//! What this answers decides whether kb may stop a terminal, so the two
//! mistakes are not alike: an empty box taken for a full one costs a pause, a
//! draft taken for an empty box costs the draft. `Some(true)` is therefore only
//! said of a screen that is known as a whole:
//!
//! * the cursor stands on the row with the tool's prompt mark, right after it;
//! * the box has that one row and no other;
//! * what stands right of the cursor, if anything, is a suggestion for certain.
//!
//! A screen that is not recognised (a menu, a question, another look of the
//! tool, a new version) is `None`, and no caller may take that for empty.
//!
//! The shapes are those of Claude Code 2.1.358 and omp 19.9.0. Screens of both,
//! as tmux gave them, are in `tests/fixtures/screens`; the test below reads
//! every one.

/// How a character is drawn, as far as it matters here. The colours are `None`
/// when they are the terminal's own.
#[derive(Debug, Clone, Copy, Default)]
struct Pen {
    dim: bool,
    inverse: bool,
    text: Option<Colour>,
    ground: Option<Colour>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Colour {
    /// One of the 256.
    Of256(u8),
    Rgb(u8, u8, u8),
}

/// One character of the screen.
#[derive(Debug, Clone, Copy)]
struct Cell {
    ch: char,
    pen: Pen,
}

type Row = Vec<Cell>;

/// Whether the input box of `harness` is empty: `screen` is what tmux shows
/// with its attributes (`capture-pane -e`), `x` and `y` the cursor. `None` when
/// the screen is not one that is known.
///
/// Codex, Grok and opencode are read as before, by the row of the cursor alone:
/// nobody took their screens yet. kb never pauses them by itself.
pub fn empty(harness: &str, screen: &[&str], x: usize, y: usize) -> Option<bool> {
    let rows = rows(screen);
    match harness {
        "claude" => claude(&rows, x, y),
        "omp" => omp(&rows, x, y),
        "codex" | "grok" | "opencode" => {
            let row = rows.get(y)?;
            Some(row.iter().take(x).all(|c| is_decoration(c.ch)))
        }
        _ => None,
    }
}

/// Claude Code: the text stands between two lines over the whole width, its
/// first row after the mark, every other row two columns in.
///
/// ```text
/// ───────────────────── name of the session ─
/// ❯ first row
///   second row
/// ───────────────────────────────────────────
/// ```
fn claude(rows: &[Row], x: usize, y: usize) -> Option<bool> {
    let (top, bottom) = claudes_box(rows, y)?;
    let first = &rows[top + 1];
    let mark = first.first()?.ch;
    // Ctrl+S puts a draft away and leaves the box empty. It is lost all the same.
    // Claude Code says so above the box in full screen, below it otherwise.
    let put_away = rows[top.saturating_sub(1)..top]
        .iter()
        .chain(&rows[bottom + 1..])
        .any(|row| text(row).contains("draft stashed"));
    let right = first.get(2..).unwrap_or_default();
    Some(
        mark == '❯'
            && y == top + 1
            && bottom == y + 1
            && x == 2
            && !put_away
            && (is_blank(right) || is_claudes_suggestion(right)),
    )
}

/// The two lines around the box in which the cursor stands.
fn claudes_box(rows: &[Row], y: usize) -> Option<(usize, usize)> {
    let bottom = (y + 1..rows.len()).find(|&i| {
        let row = text(&rows[i]);
        !row.is_empty() && row.chars().all(|c| c == '─')
    })?;
    // A name takes the place of the line, all but its end.
    let top = (0..y).rev().find(|&i| {
        let row = text(&rows[i]);
        row.ends_with('─') && row.starts_with(['─', ' '])
    })?;
    let first = &rows[top + 1];
    let mark = first.first()?.ch;
    if !matches!(mark, '❯' | '!') || first.get(1).is_some_and(|c| !c.ch.is_whitespace()) {
        return None;
    }
    Some((top, bottom))
}

/// The text in the input box of Claude Code or omp, up to the cursor at its end
/// and without its spaces: a box breaks a long line where it likes, and what it
/// broke at does not show. `None` when the screen is not known or something
/// stands behind the cursor.
pub fn typed(harness: &str, screen: &[&str], x: usize, y: usize) -> Option<String> {
    let rows = rows(screen);
    let last = rows.get(y)?;
    // The rows of the text, and the columns before each.
    let (lines, indent) = match harness {
        "claude" => {
            let (top, bottom) = claudes_box(&rows, y)?;
            if bottom != y + 1 || rows[top + 1].first()?.ch != '❯' {
                return None;
            }
            (top + 1..bottom, 2)
        }
        "omp" => {
            let first = omps_first_row(&rows, y)?;
            if !rows[y + 1..].iter().all(|row| is_blank(row)) {
                return None;
            }
            (first..y + 1, 3)
        }
        _ => return None,
    };
    if x < indent || !is_blank(last.get(x..).unwrap_or_default()) {
        return None;
    }
    let text = rows[lines].iter().flat_map(|r| r.iter().skip(indent));
    Some(text.map(|c| c.ch).filter(|c| !c.is_whitespace()).collect())
}

/// `text` as [`typed`] gives it.
pub fn squeezed(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// A suggestion of Claude Code is dim. The cursor is drawn over its first
/// letter, which may show that one as it shows a typed letter: a single letter
/// is text.
fn is_claudes_suggestion(right: &[Cell]) -> bool {
    let mut dim = false;
    for (i, c) in right.iter().enumerate() {
        if c.ch.is_whitespace() || (i == 0 && c.pen.inverse) {
            continue;
        }
        if !c.pen.dim {
            return false;
        }
        dim = true;
    }
    dim
}

/// omp: a band with its status, the first row of the text after a corner, every
/// other row three columns in, and nothing below.
///
/// ```text
///  π > model > folder ▶─2%────────────1M─
/// ╰─ first row
///    second row
/// ```
///
/// Its suggestion differs from typed text by a colour of the theme only, see
/// [`is_omps_suggestion`].
fn omp(rows: &[Row], x: usize, y: usize) -> Option<bool> {
    let first = omps_first_row(rows, y)?;
    let status = &rows[first - 1];
    // An empty row between two others looks like the end of the text, so
    // everything below is looked at.
    let right = rows[first].get(3..).unwrap_or_default();
    Some(
        y == first
            && x == 3
            && (is_blank(right) || is_omps_suggestion(status, right))
            && rows[y + 1..].iter().all(|row| is_blank(row)),
    )
}

/// The first row of the box in which the cursor stands; the band is above it.
fn omps_first_row(rows: &[Row], y: usize) -> Option<usize> {
    let first = (0..=y.min(rows.len().checked_sub(1)?)).rev().find(|&i| {
        let row = text(&rows[i]);
        row == "╰─" || row.starts_with("╰─ ")
    })?;
    let band = text(rows.get(first.checked_sub(1)?)?);
    let known = band.ends_with('─') && !band.starts_with(['│', '╭']);
    known.then_some(first)
}

/// The two themes kb starts omp with (`theme.dark` and `theme.light` of its
/// overlay), each in 24-bit colours and in 256: the ground of the status band,
/// the lines on it, and a suggestion. Typed text is drawn in one other colour,
/// whatever it says.
const OMP_THEMES: [[Colour; 3]; 4] = [
    [
        Colour::Rgb(15, 18, 22),
        Colour::Rgb(42, 48, 56),
        Colour::Rgb(141, 148, 163),
    ],
    [Colour::Of256(233), Colour::Of256(236), Colour::Of256(246)],
    [
        Colour::Rgb(241, 241, 241),
        Colour::Rgb(128, 128, 128),
        Colour::Rgb(109, 109, 109),
    ],
    [Colour::Of256(255), Colour::Of256(244), Colour::Of256(242)],
];

/// What omp proposes as the next message after a turn, told by its colour, and
/// only in a theme whose colours are known: another theme may draw typed text
/// in this one. It begins under the cursor. A hint of omp stands further right
/// (also the one that goes with an open question) and counts as text.
fn is_omps_suggestion(status: &[Cell], right: &[Cell]) -> bool {
    OMP_THEMES.iter().any(|&[ground, lines, suggestion]| {
        status.first().is_some_and(|c| c.pen.ground == Some(ground))
            && status.iter().any(|c| c.pen.text == Some(lines))
            && right.first().is_some_and(|c| !c.ch.is_whitespace())
            && right
                .iter()
                .all(|c| c.ch.is_whitespace() || c.pen.text == Some(suggestion))
    })
}

fn text(row: &[Cell]) -> String {
    let all: String = row.iter().map(|c| c.ch).collect();
    all.trim_end().to_string()
}

fn is_blank(cells: &[Cell]) -> bool {
    cells.iter().all(|c| c.ch.is_whitespace())
}

/// Glyphs that frame or lead an input line without being typed text.
fn is_decoration(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '│' | '┃'
                | '|'
                | '>'
                | '❯'
                | '›'
                | '»'
                | '$'
                | '╭'
                | '╮'
                | '╰'
                | '╯'
                | '┌'
                | '┐'
                | '└'
                | '┘'
                | '─'
                | '▌'
                | '▐'
        )
}

/// The characters of the screen without its escape sequences. An attribute
/// holds until it is taken back, over the end of a row too.
fn rows(screen: &[&str]) -> Vec<Row> {
    let mut pen = Pen::default();
    let mut out = Vec::with_capacity(screen.len());
    for line in screen {
        let mut row = Row::new();
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            if ch != '\u{1b}' {
                if !ch.is_control() {
                    row.push(Cell { ch, pen });
                }
                continue;
            }
            match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    for c in chars.by_ref() {
                        if !('\u{40}'..='\u{7e}').contains(&c) {
                            params.push(c);
                            continue;
                        }
                        if c == 'm' {
                            pen.set(&params);
                        }
                        break;
                    }
                }
                // A link: up to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && chars.next().is_some()) {
                            break;
                        }
                    }
                }
                Some('(' | ')') => {
                    chars.next();
                }
                _ => {}
            }
        }
        out.push(row);
    }
    out
}

impl Pen {
    /// One `ESC [ … m`. The numbers of a colour (`38;2;7;2;22`) are no
    /// attributes. A colour that is not read is none.
    fn set(&mut self, params: &str) {
        let mut words = params.split(';');
        while let Some(word) = words.next() {
            match word {
                "" | "0" => *self = Self::default(),
                "2" => self.dim = true,
                "22" => self.dim = false,
                "7" => self.inverse = true,
                "27" => self.inverse = false,
                "38" => self.text = colour(&mut words),
                "48" => self.ground = colour(&mut words),
                "58" => {
                    colour(&mut words);
                }
                _ if word.starts_with("38:") => self.text = None,
                _ if word.starts_with("48:") => self.ground = None,
                _ => match word.parse::<u8>() {
                    Ok(30..=39 | 90..=97) => self.text = None,
                    Ok(40..=49 | 100..=107) => self.ground = None,
                    _ => {}
                },
            }
        }
    }
}

/// What follows a `38` or `48`: `5;N` or `2;R;G;B`.
fn colour<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<Colour> {
    let kind = words.next()?;
    let mut number = || words.next().and_then(|w| w.parse::<u8>().ok());
    match kind {
        "5" => number().map(Colour::Of256),
        "2" => {
            let (r, g, b) = (number(), number(), number());
            Some(Colour::Rgb(r?, g?, b?))
        }
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::runner::memory::parse_tmux_facts;

    /// The answer of the facts query for a real screen.
    macro_rules! screen {
        ($name:literal) => {
            include_str!(concat!("../../tests/fixtures/screens/", $name, ".screen"))
        };
    }

    pub(crate) const CLAUDE_EMPTY: &str = screen!("claude-empty");
    pub(crate) const CLAUDE_TWO_LINES: &str = screen!("claude-two-lines-empty-last");
    pub(crate) const CLAUDE_AT_START: &str = screen!("claude-cursor-at-start");
    const OMP_PREDICTION: &str = screen!("omp-prediction");
    pub(crate) const OMP_EMPTY: &str = screen!("omp-empty");
    pub(crate) const OMP_TWO_LINES: &str = screen!("omp-two-lines-empty-last");
    pub(crate) const CLAUDE_RESUME: &str = screen!("claude-resume-typed");
    pub(crate) const CLAUDE_QUESTION: &str = screen!("claude-question");
    pub(crate) const OMP_QUESTION: &str = screen!("omp-question");
    pub(crate) const OMP_RESUME: &str = screen!("omp-resume-typed");

    fn read(harness: &str, facts: &str) -> Option<bool> {
        parse_tmux_facts(facts, Some(harness)).composer_empty
    }

    #[test]
    fn every_screen_of_claude_code_gives_the_right_answer() {
        for (name, facts, want) in [
            ("empty", CLAUDE_EMPTY, Some(true)),
            ("a suggestion", screen!("claude-suggestion"), Some(true)),
            ("a named session", screen!("claude-named"), Some(true)),
            ("one line", screen!("claude-one-line"), Some(false)),
            ("cursor at the start", CLAUDE_AT_START, Some(false)),
            (
                "cursor at the start of one letter",
                screen!("claude-one-letter-cursor-at-start"),
                Some(false),
            ),
            (
                "a suggestion that was taken, cursor at the start",
                screen!("claude-suggestion-taken"),
                Some(false),
            ),
            ("two lines, the last empty", CLAUDE_TWO_LINES, Some(false)),
            (
                "a long line, cursor at the start",
                screen!("claude-long-cursor-at-start"),
                Some(false),
            ),
            ("one space", screen!("claude-one-space"), Some(false)),
            ("shell mode", screen!("claude-shell-mode"), Some(false)),
            ("the slash list", screen!("claude-slash"), Some(false)),
            ("a draft put away", screen!("claude-stashed"), Some(false)),
            ("the same, narrow", screen!("claude-narrow"), Some(false)),
            // Not full screen, which is how kb starts it unless told otherwise.
            (
                "empty, classic",
                screen!("claude-classic-empty"),
                Some(true),
            ),
            (
                "a draft put away, classic",
                screen!("claude-classic-stashed"),
                Some(false),
            ),
            (
                "the same, classic and narrow",
                screen!("claude-classic-stashed-narrow"),
                Some(false),
            ),
            ("an open question", screen!("claude-question"), None),
            ("a menu", screen!("claude-menu"), None),
            ("the transcript", screen!("claude-transcript"), None),
        ] {
            assert_eq!(read("claude", facts), want, "{name}");
        }
    }

    #[test]
    fn every_screen_of_omp_gives_the_right_answer() {
        for (name, facts, want) in [
            ("empty", OMP_EMPTY, Some(true)),
            ("one line", screen!("omp-one-line"), Some(false)),
            (
                "cursor at the start",
                screen!("omp-cursor-at-start"),
                Some(false),
            ),
            ("two lines, the last empty", OMP_TWO_LINES, Some(false)),
            (
                "two lines, cursor at the start",
                screen!("omp-two-lines-cursor-at-start"),
                Some(false),
            ),
            (
                "text under two empty lines",
                screen!("omp-blank-then-text"),
                Some(false),
            ),
            (
                "a long line, cursor at the start",
                screen!("omp-long-cursor-at-start"),
                Some(false),
            ),
            ("one space", screen!("omp-one-space"), Some(false)),
            ("shell mode", screen!("omp-shell-mode"), Some(false)),
            ("the slash list", screen!("omp-slash"), Some(false)),
            (
                "an open question, cursor under it",
                screen!("omp-question"),
                Some(false),
            ),
            (
                "an open question left for the box",
                screen!("omp-question-aside"),
                Some(false),
            ),
            // Told apart by their colour only.
            ("a prediction", OMP_PREDICTION, Some(true)),
            (
                "a prediction that was taken, cursor at the start",
                screen!("omp-prediction-taken"),
                Some(false),
            ),
            (
                "a prediction, light",
                screen!("omp-light-prediction"),
                Some(true),
            ),
            (
                "the same, taken",
                screen!("omp-light-prediction-taken"),
                Some(false),
            ),
            (
                "a prediction in 256 colours",
                screen!("omp-256-prediction"),
                Some(true),
            ),
            (
                "the same, taken",
                screen!("omp-256-prediction-taken"),
                Some(false),
            ),
            (
                "the hint of a new session",
                screen!("omp-fresh"),
                Some(false),
            ),
        ] {
            assert_eq!(read("omp", facts), want, "{name}");
        }
    }

    /// What was typed is read back whole, also where the box broke it, and with
    /// what a person had there before.
    #[test]
    fn the_typed_text_is_read_back() {
        let typed = |harness: &str, facts: &str| crate::runner::memory::parse_typed(facts, harness);
        let claude = squeezed("/resume aaaaaaa3-0000-4000-8000-000000000003");
        let omp = squeezed("/resume 00000003-0000-7000-8000-000000000003");
        for (name, harness, facts, want) in [
            ("claude", "claude", CLAUDE_RESUME, &claude),
            (
                "claude, narrow",
                "claude",
                screen!("claude-resume-typed-narrow"),
                &claude,
            ),
            ("omp", "omp", OMP_RESUME, &omp),
            (
                "omp, narrow",
                "omp",
                screen!("omp-resume-typed-narrow"),
                &claude,
            ),
        ] {
            assert_eq!(typed(harness, facts).as_ref(), Some(want), "{name}");
        }
        let more = CLAUDE_RESUME
            .replace("\t46\t", "\t48\t")
            .replace("/resume", "hi/resume");
        assert_eq!(typed("claude", &more), Some(format!("hi{claude}")));
        // Text behind the cursor, another program, and a question.
        assert_eq!(typed("claude", CLAUDE_AT_START), None);
        assert_eq!(typed("omp", screen!("omp-cursor-at-start")), None);
        assert_eq!(typed("codex", CLAUDE_RESUME), None);
        // A cursor below the rows that came.
        let short = OMP_RESUME.trim_end().lines().collect::<Vec<_>>();
        let rows = &short[1..];
        assert_eq!(super::typed("omp", rows, 3, rows.len()), None);
        assert_eq!(typed("claude", screen!("claude-question")), None);
    }

    /// In a theme nobody knows, typed text may have the colour a suggestion has
    /// here.
    #[test]
    fn a_suggestion_of_omp_in_another_theme_is_text() {
        for (known, other) in [
            ("48;2;15;18;22m", "48;2;15;18;23m"),
            ("38;2;42;48;56m", "38;2;42;48;57m"),
            ("38;2;141;148;163m", "38;2;141;148;164m"),
            ("38;2;141;148;163m", "39m"),
            ("38;2;141;148;163m", "38:2::141:148:163m"),
        ] {
            assert!(OMP_PREDICTION.contains(known), "{known}");
            let facts = OMP_PREDICTION.replace(known, other);
            assert_eq!(read("omp", &facts), Some(false), "{other}");
        }
    }

    /// The screen of one tool says nothing about another, and a tool nobody
    /// knows has no empty box.
    #[test]
    fn a_screen_that_is_not_known_is_never_empty() {
        for (harness, facts) in [("omp", CLAUDE_EMPTY), ("claude", OMP_EMPTY)] {
            assert_ne!(read(harness, facts), Some(true), "{harness}");
        }
        for harness in ["claude", "omp", "nosuch"] {
            for (screen, x, y) in [
                (&[""; 0][..], 0, 0),
                (&[""][..], 0, 0),
                (&["❯ "][..], 2, 0),
                (&["$ "][..], 2, 0),
                (&["│ > "][..], 4, 0),
                (&["╰─ "][..], 3, 0),
                (&["────", "❯ "][..], 2, 1),
                (&["❯ ", "────"][..], 2, 0),
                (&["────", "❯ ", "────"][..], 2, 9),
                (&["│ draft", "╰─ "][..], 3, 1),
            ] {
                assert_eq!(empty(harness, screen, x, y), None, "{harness} {screen:?}");
            }
        }
        assert_eq!(parse_tmux_facts(CLAUDE_EMPTY, None).composer_empty, None);
    }

    /// The other tools, as before: text left of the cursor on its row.
    #[test]
    fn the_other_tools_are_read_by_the_row_of_the_cursor() {
        assert_eq!(empty("codex", &["› placeholder"], 2, 0), Some(true));
        assert_eq!(empty("grok", &["│ > hello"], 9, 0), Some(false));
        assert_eq!(empty("opencode", &["only"], 4, 9), None);
    }

    /// A draft in a colour whose numbers read like "dim" is not dim, and dim
    /// goes on over the end of a row until it is taken back.
    #[test]
    fn attributes_are_read_and_colours_are_not() {
        let draft = |sgr: &str| {
            let row = format!("❯ \u{1b}[7mh\u{1b}[0;{sgr}mello");
            empty("claude", &["────", &row, "────"], 2, 1)
        };
        assert_eq!(draft("2"), Some(true));
        for colour in ["38;2;2;2;2", "38;5;2", "48;2;1;2;3", "4:2", "2;22", "2;0"] {
            assert_eq!(draft(colour), Some(false), "{colour}");
        }
        let over = ["\u{1b}[2m────", "❯ hello", "────"];
        assert_eq!(empty("claude", &over, 2, 1), Some(true));
        // A link and a change of the character set are no text.
        let link = "❯ \u{1b}]8;;https://example.org\u{1b}\\\u{1b}(B\u{e}\u{1b}]8;;\u{7}";
        assert_eq!(empty("claude", &["────", link, "────"], 2, 1), Some(true));
    }
}

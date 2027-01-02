//! The word rules of every search that reads text itself: past conversations
//! and boards. (Documents are searched by the index, which has its own rules.)
//!
//! Two texts are the same when they are after [`fold`]: lower case, accents
//! off, one kind of apostrophe, quote and dash, one space between words. So
//! `perche` finds `perché` and the other way round.
//!
//! [`Folded`] remembers where each part stood in the text as it was written, so
//! a match can be shown and marked there. [`Asked`] is what somebody typed: the
//! whole phrase, and its words.
//!
//! Pure: no index, no file, no clock. Nothing here is `Debug`: a conversation
//! or a question must not reach a log line by accident.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;

use crate::invisible::is_format_char;

/// A word this short counts only as a whole word. As a beginning it would be
/// in nearly every text.
const WHOLE_WORD_CHARS: usize = 2;

/// What Markdown writes around a word and a page does not show.
const PAGE_MARKS: [char; 2] = ['*', '`'];

/// `text` as it is compared.
pub fn fold(text: &str) -> String {
    Folded::new(text).text
}

/// A place where the folded text stops running in step with the written one.
struct Mark {
    folded: usize,
    written: usize,
    /// One written character that became something else: any part of it is all
    /// of it.
    whole: bool,
}

/// A text as it is compared, and where each part of it was written.
pub struct Folded {
    text: String,
    marks: Vec<Mark>,
    written_len: usize,
}

impl Folded {
    pub fn new(written: &str) -> Self {
        let mut text = String::with_capacity(written.len());
        let mut marks: Vec<Mark> = Vec::new();
        for (at, c) in written.char_indices() {
            let folded = text.len();
            push_folded(&mut text, c);
            if text.len() == folded {
                continue;
            }
            let whole = c.len_utf8() != 1 || text.len() - folded != 1;
            let in_step = marks
                .last()
                .is_some_and(|m| !m.whole && !whole && m.written + (folded - m.folded) == at);
            if !in_step {
                marks.push(Mark {
                    folded,
                    written: at,
                    whole,
                });
            }
        }
        Self {
            text,
            marks,
            written_len: written.len(),
        }
    }

    /// The text as it is compared.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The bytes of the written text that `at`, a range of [`Self::text`],
    /// stands for. Accents that follow a letter belong to it.
    pub fn written(&self, at: Range<usize>) -> Range<usize> {
        if at.start >= at.end || at.end > self.text.len() {
            return 0..0;
        }
        self.start_of(at.start)..self.end_of(at.end)
    }

    fn start_of(&self, at: usize) -> usize {
        let m = &self.marks[self.mark_of(at)];
        if m.whole {
            m.written
        } else {
            m.written + (at - m.folded)
        }
    }

    fn end_of(&self, at: usize) -> usize {
        if at == self.text.len() {
            return self.written_len;
        }
        let i = self.mark_of(at);
        let m = &self.marks[i];
        if !m.whole || at == m.folded {
            return m.written + (at - m.folded);
        }
        self.marks
            .get(i + 1)
            .map_or(self.written_len, |n| n.written)
    }

    /// The mark `at` stands under. There is one at 0 whenever there is text.
    fn mark_of(&self, at: usize) -> usize {
        self.marks.partition_point(|m| m.folded <= at) - 1
    }

    /// Every word, as ranges of [`Self::text`]: runs of letters and digits.
    pub(crate) fn words(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut rest = self.text.char_indices().peekable();
        std::iter::from_fn(move || {
            let start = rest.find(|(_, c)| c.is_alphanumeric())?.0;
            while rest.next_if(|(_, c)| c.is_alphanumeric()).is_some() {}
            let end = rest.peek().map_or(self.text.len(), |(i, _)| *i);
            Some(start..end)
        })
    }
}

/// `c` as it is compared, at the end of `out`. Nothing for what cannot be seen.
fn push_folded(out: &mut String, c: char) {
    if c.is_ascii() && !c.is_ascii_control() && c != ' ' {
        out.push(c.to_ascii_lowercase());
        return;
    }
    if c.is_whitespace() || c.is_control() {
        if !out.ends_with(' ') {
            out.push(' ');
        }
        return;
    }
    if is_format_char(c) {
        return;
    }
    for part in std::iter::once(c).nfkd() {
        match part {
            // The accents, as marks of their own.
            '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' => {}
            ' ' if out.ends_with(' ') => {}
            // Letters that are not a plain letter with an accent.
            'ß' | 'ẞ' => out.push_str("ss"),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'þ' | 'Þ' => out.push_str("th"),
            'ø' | 'Ø' => out.push('o'),
            'đ' | 'Đ' | 'ð' | 'Ð' => out.push('d'),
            'ł' | 'Ł' => out.push('l'),
            'ı' => out.push('i'),
            'ς' => out.push('σ'),
            '‘' | '’' | '‛' | 'ʼ' => out.push('\''),
            '“' | '”' | '„' | '«' | '»' => out.push('"'),
            '‐' | '‒' | '–' | '—' | '−' => out.push('-'),
            other => out.extend(other.to_lowercase()),
        }
    }
}

/// What somebody typed.
#[derive(Clone, PartialEq, Eq)]
pub struct Asked {
    phrase: String,
    words: Vec<String>,
}

impl Asked {
    /// `None` when nothing that can be seen was typed. Quotes around the whole
    /// of it say "exactly this" and are not looked for.
    pub fn new(typed: &str) -> Option<Self> {
        let folded = Folded::new(typed.trim());
        let phrase = unquoted(folded.text().trim());
        if phrase.is_empty() {
            return None;
        }
        let mut words: Vec<String> = Vec::new();
        for at in folded.words() {
            let word = &folded.text()[at];
            if !words.iter().any(|w| w == word) {
                words.push(word.to_string());
            }
        }
        Some(Self {
            phrase: phrase.to_string(),
            words,
        })
    }

    /// The whole of it, folded.
    pub fn phrase(&self) -> &str {
        &self.phrase
    }

    /// Its words, folded, each once, in the order they were typed. Empty when
    /// it is made of signs only.
    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// Where the whole phrase stands, in the bytes of the written text: the
    /// first place where it begins a word, else the first place at all. A sentence
    /// copied from a page is found where it was written with [`PAGE_MARKS`].
    pub fn phrase_in(&self, text: &Folded) -> Option<Range<usize>> {
        let at = self.place_in(text.text());
        let at = at.or_else(|| self.place_without_marks(text.text()))?;
        Some(text.written(at))
    }

    fn place_in(&self, hay: &str) -> Option<Range<usize>> {
        let first = hay.find(&self.phrase)?;
        let begins_word = |at: usize| {
            let before = hay[..at].chars().next_back();
            !before.is_some_and(char::is_alphanumeric)
        };
        let at = hay
            .match_indices(&self.phrase)
            .map(|(at, _)| at)
            .find(|at| begins_word(*at))
            .unwrap_or(first);
        Some(at..at + self.phrase.len())
    }

    fn place_without_marks(&self, hay: &str) -> Option<Range<usize>> {
        let marked = hay.contains(PAGE_MARKS) && !self.phrase.contains(PAGE_MARKS);
        if !marked || self.words.len() < 2 || !self.words.iter().all(|w| hay.contains(w)) {
            return None;
        }
        let mut bare = String::with_capacity(hay.len());
        // Where the text goes on after a mark: `(in bare, in hay)`.
        let mut steps = vec![(0, 0)];
        let mut from = 0;
        for (at, mark) in hay.match_indices(PAGE_MARKS) {
            bare.push_str(&hay[from..at]);
            from = at + mark.len();
            // A mark that stood alone leaves one blank, not two.
            if bare.ends_with(' ') && hay[from..].starts_with(' ') {
                from += 1;
            }
            steps.push((bare.len(), from));
        }
        bare.push_str(&hay[from..]);
        let place = self.place_in(&bare)?;
        let written = |at: usize| {
            let (begun, there) = steps[steps.partition_point(|(b, _)| *b <= at) - 1];
            there + (at - begun)
        };
        Some(written(place.start)..written(place.end - 1) + 1)
    }

    /// For each of [`Self::words`] the first word of the text that begins with
    /// it, in the bytes of the written text. A word of one or two characters
    /// must be the whole word.
    pub fn words_in(&self, text: &Folded) -> Vec<Option<Range<usize>>> {
        let mut found: Vec<Option<Range<usize>>> = vec![None; self.words.len()];
        let mut missing = self.words.len();
        for at in text.words() {
            if missing == 0 {
                break;
            }
            let there = &text.text()[at.clone()];
            for (word, place) in self.words.iter().zip(&mut found) {
                if place.is_none() && begins(there, word) {
                    *place = Some(text.written(at.start..at.start + word.len()));
                    missing -= 1;
                }
            }
        }
        found
    }

    /// How many of [`Self::words`] the text has.
    pub fn count_in(&self, text: &Folded) -> usize {
        self.words_in(text).iter().flatten().count()
    }

    /// Whether the text has every word. Never when no word was typed.
    pub fn all_in(&self, text: &Folded) -> bool {
        !self.words.is_empty() && self.count_in(text) == self.words.len()
    }
}

/// Without the one pair of quotes around `phrase`, which is folded.
fn unquoted(phrase: &str) -> &str {
    phrase
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.contains('"'))
        .unwrap_or(phrase)
}

fn begins(there: &str, word: &str) -> bool {
    if word.chars().count() <= WHOLE_WORD_CHARS {
        there == word
    } else {
        there.starts_with(word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(typed: &str) -> Asked {
        Asked::new(typed).expect("something was typed")
    }

    /// The written text the phrase stands for.
    fn phrase<'a>(typed: &str, text: &'a str) -> Option<&'a str> {
        asked(typed)
            .phrase_in(&Folded::new(text))
            .map(|at| &text[at])
    }

    fn words<'a>(typed: &str, text: &'a str) -> Vec<Option<&'a str>> {
        let places = asked(typed).words_in(&Folded::new(text));
        places.into_iter().map(|p| p.map(|at| &text[at])).collect()
    }

    #[test]
    fn an_accent_and_a_capital_make_no_difference() {
        // The last two are written as a letter and a mark of its own.
        let same = [
            "perché",
            "PERCHÉ",
            "Perche",
            "perche\u{301}",
            "PERCHE\u{300}",
        ];
        for a in same {
            assert_eq!(fold(a), "perche", "{a}");
            for b in same {
                assert_eq!(phrase(a, b), Some(b), "{a} in {b}");
                assert!(asked(a).all_in(&Folded::new(b)), "{a} in {b}");
            }
        }
        assert_eq!(
            fold("Città, più, così, l'Aquila"),
            "citta, piu, cosi, l'aquila"
        );
        assert_eq!(fold("Straße Œuvre Łódź Ærø"), "strasse oeuvre lodz aero");
        assert_eq!(fold("ΟΔΟΣ"), fold("οδος"));
    }

    #[test]
    fn signs_that_look_the_same_are_the_same() {
        assert_eq!(fold("l’agente – “sì”"), "l'agente - \"si\"");
        assert_eq!(fold("one\u{a0}\n\t two"), "one two");
        assert_eq!(fold("in\u{ad}visi\u{200b}ble"), "invisible");
        // A line separator ends a word; it does not join two.
        assert_eq!(fold("one\u{2028}two"), "one two");
        assert_eq!(fold("ﬁle"), "file");
    }

    #[test]
    fn a_place_is_given_in_the_text_as_it_was_written() {
        let text = "Ecco  perche\u{301} la\ncittà dorme";
        assert_eq!(
            phrase("perché la citta", text),
            Some("perche\u{301} la\ncittà")
        );
        assert_eq!(phrase("dorme", text), Some("dorme"));
        assert_eq!(phrase("ecco perche", text), Some("Ecco  perche\u{301}"));
        assert_eq!(words("citta ecco", text), [Some("città"), Some("Ecco")]);
        // Half of a letter that became two is the whole letter.
        assert_eq!(phrase("stras", "Die Straße"), Some("Straß"));
        assert_eq!(phrase("se", "Die Straße"), Some("ße"));
        assert_eq!(Folded::new("abc").written(1..9), 0..0);
        assert_eq!(Folded::new("").written(0..0), 0..0);
    }

    #[test]
    fn every_place_can_be_cut_out_of_the_written_text() {
        let text = "ß è\u{301}\u{200b} ﬁ…  “Łódź” 日本 が 🙂 x\u{301}";
        let folded = Folded::new(text);
        let cuts: Vec<usize> = folded
            .text()
            .char_indices()
            .map(|(i, _)| i)
            .chain([folded.text().len()])
            .collect();
        for (i, from) in cuts.iter().enumerate() {
            for to in &cuts[i + 1..] {
                let at = folded.written(*from..*to);
                assert!(
                    text.get(at.clone()).is_some_and(|t| !t.is_empty()),
                    "{at:?}"
                );
            }
        }
        assert_eq!(folded.written(0..folded.text().len()), 0..text.len());
    }

    #[test]
    fn a_word_is_found_by_its_beginning_and_a_short_one_only_whole() {
        assert_eq!(words("paint", "two painted doors"), [Some("paint")]);
        assert_eq!(words("inted", "two painted doors"), [None]);
        assert_eq!(
            words("a 2 litre", "about 25 litres"),
            [None, None, Some("litre")]
        );
        assert_eq!(
            words("a 2 litre", "a tin of 2 litre"),
            [Some("a"), Some("2"), Some("litre")]
        );
        // A name is its parts, so it is found however it is joined.
        assert_eq!(
            words("build-report.json", "build_report and JSON"),
            [Some("build"), Some("report"), Some("JSON")]
        );
    }

    #[test]
    fn the_phrase_prefers_the_place_where_it_begins_a_word() {
        let text = "the threshold: hold it";
        let at = asked("hold").phrase_in(&Folded::new(text));
        assert_eq!(at, Some(15..19));
        // Inside a word is still a place.
        assert_eq!(phrase("reshol", text), Some("reshol"));
        assert_eq!(phrase("held", text), None);
    }

    #[test]
    fn a_sentence_copied_from_a_page_is_found_where_it_was_written_with_marks() {
        let text = "Così: the **red** `needle` is *here*, **per\u{300} ora**.";
        assert_eq!(
            phrase("the red needle is here", text),
            Some("the **red** `needle` is *here")
        );
        assert_eq!(
            phrase("red needle", text),
            Some("red** `needle"),
            "the marks around it are not part of it"
        );
        assert_eq!(
            phrase("here, per ora.", text),
            Some("here*, **per\u{300} ora**.")
        );
        assert_eq!(phrase("one two", "one ** two"), Some("one ** two"));
        // As it was written is better, and a mark that was typed is looked for.
        assert_eq!(phrase("a b", "a *b* and a b"), Some("a b"));
        assert_eq!(phrase("red* needle", text), None);
        assert_eq!(phrase("needle red", text), None);
    }

    #[test]
    fn quotes_around_the_whole_question_are_not_looked_for() {
        assert_eq!(
            phrase("“Mirror disks”", "two mirror disks"),
            Some("mirror disks")
        );
        // Quotes inside, or nothing between them, are part of the question.
        assert_eq!(asked("\"a\" or \"b\"").phrase(), "\"a\" or \"b\"");
        assert_eq!(asked("\"\"").phrase(), "\"\"");
    }

    #[test]
    fn some_or_all_of_the_words() {
        let text = Folded::new("The backup of the server failed");
        assert!(asked("server backup").all_in(&text));
        assert!(!asked("server backup sunday").all_in(&text));
        assert_eq!(asked("server backup sunday").count_in(&text), 2);
        assert_eq!(asked("Backup, backup; BACKUP").words(), ["backup"]);
    }

    #[test]
    fn signs_alone_are_a_phrase_without_words() {
        let only = asked("  => ");
        assert_eq!(only.phrase(), "=>");
        assert!(only.words().is_empty());
        assert!(!only.all_in(&Folded::new("a => b")));
        assert_eq!(phrase("=>", "a => b"), Some("=>"));
        for nothing in ["", "  \n ", "\u{200b}"] {
            assert!(Asked::new(nothing).is_none());
        }
    }
}

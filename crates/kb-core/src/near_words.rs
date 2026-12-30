//! The nearest words that really exist, for a search that found nothing or
//! almost nothing.
//!
//! No list of words is kept. The caller asks the index for the few texts that
//! hold a word near a typed one, and [`Near`] reads the words out of those texts,
//! as they are written there: the index itself has only stems (`raspberri`).
//!
//! Near is, on the words as [`crate::find_words`] compares them: the same letters
//! with other accents, one letter more, less or other, two letters swapped, one
//! word written as two, two as one. A word of eight letters and more may have two
//! of these errors, one under five only a swap, one under four only an accent. A
//! word with a digit in it is never changed: `2025` is no typing error for `2026`.
//!
//! A word is taken only from a text it is still in after the secrets scrub.
//!
//! Pure: no index, no file, no clock, and the same texts in the same order give
//! the same answer. Nothing here is `Debug`: a question or a text must not reach
//! a log line by accident.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use crate::find_words::Folded;
use crate::slate::find::clean;

/// So many words of a question are looked at. The rest is left as typed.
const MAX_WORDS: usize = 8;
/// So many words of one question are corrected. With more there is no guess.
const MAX_CHANGES: usize = 2;
/// The index keeps no longer word.
const MAX_WORD_CHARS: usize = 39;
/// So many bytes of one text are read.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// How many texts are remembered for one candidate, and how many are scrubbed
/// for one question, to see that the word is not a part of a secret.
const TEXTS_OF_ONE: usize = 3;
const MAX_SCRUBS: usize = 12;

/// The accents a vowel at the end of an Italian word can have.
const ACCENTED: [(char, &[char]); 5] = [
    ('a', &['à']),
    ('e', &['è', 'é']),
    ('i', &['ì']),
    ('o', &['ò']),
    ('u', &['ù']),
];

/// One word of a question.
#[derive(Clone)]
struct Word {
    /// As it was typed, in lower case.
    written: String,
    /// As it is compared.
    key: String,
    at: Range<usize>,
    wanted: bool,
}

/// A question as it was typed, and its words.
#[derive(Clone)]
pub struct Question {
    text: String,
    words: Vec<Word>,
    cut: bool,
}

impl Question {
    /// `wanted(word, around)`: whether a search looks for `word`. `around` is what
    /// stands around it up to the next spaces, such as `tag:rust`.
    pub fn new(text: &str, mut wanted: impl FnMut(&str, &str) -> bool) -> Self {
        let folded = Folded::new(text);
        let mut words: Vec<Word> = Vec::new();
        let mut looked = HashSet::new();
        let mut cut = false;
        for part in folded.words() {
            let key = folded.text()[part.clone()].to_string();
            let at = folded.written(part);
            let start = text[..at.start]
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace())
                .map_or(0, |(i, c)| i + c.len_utf8());
            let end = text[at.end..]
                .find(char::is_whitespace)
                .map_or(text.len(), |i| at.end + i);
            let written = text[at.clone()].to_lowercase();
            let mut take = wanted(&written, &text[start..end]);
            if take && !looked.contains(&written) {
                if looked.len() == MAX_WORDS {
                    (take, cut) = (false, true);
                } else {
                    looked.insert(written.clone());
                }
            }
            words.push(Word {
                written,
                key,
                at,
                wanted: take,
            });
        }
        Self {
            text: text.to_string(),
            words,
            cut,
        }
    }

    /// The words that are looked for, each once, with their numbers.
    pub fn wanted(&self) -> Vec<(usize, &str)> {
        let mut out: Vec<(usize, &str)> = Vec::new();
        for (i, word) in self.words.iter().enumerate() {
            if word.wanted && out.iter().all(|(_, w)| *w != word.written) {
                out.push((i, &word.written));
            }
        }
        out
    }

    /// There were more words than are looked at.
    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// What to ask the index for, to find texts with a word near word `i`.
    pub fn lookups(&self, i: usize) -> Vec<Lookup> {
        let word = &self.words[i];
        let chars: Vec<char> = word.written.chars().collect();
        let n = chars.len();
        if n > MAX_WORD_CHARS || most_errors(&word.key).is_none() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if n >= 5 {
            out.push(Lookup {
                terms: word.written.clone(),
                letters: 1,
                same_start: false,
            });
        }
        // The index knows no swap, and it takes an ending off before it takes an
        // accent off, so these are asked for as they would be written.
        let mut forms = vec![word.key.clone()];
        for at in (1..n).filter(|_| n >= 4) {
            let mut swapped = chars.clone();
            swapped.swap(at - 1, at);
            forms.push(swapped.into_iter().collect());
        }
        if let Some(last) = chars.last() {
            let accents = ACCENTED.iter().find(|(plain, _)| plain == last);
            for accent in accents.map_or(&[][..], |(_, with)| *with) {
                let mut form = chars.clone();
                form[n - 1] = *accent;
                forms.push(form.into_iter().collect());
            }
        }
        forms.retain(|f| *f != word.written);
        out.push(Lookup::of(&forms));
        if n >= 4 {
            let parts: Vec<String> = (2..n - 1)
                .flat_map(|at| [&chars[..at], &chars[at..]])
                .map(|part| part.iter().collect())
                .collect();
            out.push(Lookup::of(&parts));
        }
        if n >= 8 {
            out.push(Lookup {
                terms: word.written.clone(),
                letters: 2,
                same_start: true,
            });
        }
        out.retain(|l| !l.terms.is_empty());
        out
    }

    /// The same for words that were typed as two and are one.
    pub fn joined_lookup(&self) -> Option<Lookup> {
        let joined: Vec<String> = self
            .neighbours()
            .map(|i| format!("{}{}", self.words[i].written, self.words[i + 1].written))
            .collect();
        (!joined.is_empty()).then(|| Lookup::of(&joined))
    }

    /// The words that stand beside the next one with only a space or a dash
    /// between them.
    fn neighbours(&self) -> impl Iterator<Item = usize> + '_ {
        let last = self.words.len().min(MAX_WORDS + 1).saturating_sub(1);
        (0..last).filter(move |&i| {
            let (a, b) = (&self.words[i], &self.words[i + 1]);
            let between = self.text[a.at.end..b.at.start].trim();
            let chars = a.key.chars().count() + b.key.chars().count();
            (between.is_empty() || between == "-")
                && (a.wanted || b.wanted)
                && (4..=MAX_WORD_CHARS).contains(&chars)
                && is_letters(&a.key)
                && is_letters(&b.key)
        })
    }
}

/// One request to the index.
pub struct Lookup {
    /// Any of these words.
    pub terms: String,
    /// How many letters may be more, less or other.
    pub letters: u32,
    /// The first letter must be the same.
    pub same_start: bool,
}

impl Lookup {
    fn of(words: &[String]) -> Self {
        Self {
            terms: words.join(" "),
            letters: 0,
            same_start: false,
        }
    }
}

/// What is compared with every word of a text: a word of the question, or two
/// beside each other as one.
struct Target {
    from: usize,
    to: usize,
    key: String,
    chars: Vec<char>,
    errors: usize,
}

/// A word, or two, that could be meant.
#[derive(Default)]
struct Candidate {
    errors: usize,
    other_start: bool,
    docs: usize,
    /// Some of the texts it is in.
    texts: Vec<usize>,
}

struct Text {
    text: String,
    /// It has been through the secrets scrub.
    clean: bool,
}

/// A question with one or two words written as they are in what was searched.
pub struct Suggestion {
    pub text: String,
    /// What was typed, and what is there instead.
    pub changed: Vec<(String, String)>,
}

/// The words of the texts that were read, as far as they are near a word of the
/// question.
pub struct Near {
    question: Question,
    targets: Vec<Target>,
    /// What each word that was met is near to, and by how many errors.
    met: HashMap<String, Vec<(usize, usize)>>,
    candidates: BTreeMap<(usize, String), Candidate>,
    texts: Vec<Text>,
}

impl Near {
    pub fn new(question: Question) -> Self {
        let words = &question.words;
        let singles = question.wanted().into_iter().filter_map(|(i, _)| {
            let key = &words[i].key;
            Some((i, i, key.clone(), most_errors(key)?))
        });
        let pairs = question.neighbours().map(|i| {
            let key = format!("{}{}", words[i].key, words[i + 1].key);
            (i, i + 1, key, 0)
        });
        let targets = singles
            .chain(pairs)
            .map(|(from, to, key, errors)| Target {
                from,
                to,
                chars: key.chars().collect(),
                key,
                errors,
            })
            .collect();
        Self {
            question,
            targets,
            met: HashMap::new(),
            candidates: BTreeMap::new(),
            texts: Vec::new(),
        }
    }

    /// Read one document. `clean`: its secrets were taken out already.
    pub fn read(&mut self, text: &str, clean: bool) {
        let text = head(text);
        let folded = Folded::new(text);
        let mut found: HashSet<(usize, String, usize)> = HashSet::new();
        let mut before: Option<Range<usize>> = None;
        for at in folded.words() {
            let written = text[folded.written(at.clone())].to_lowercase();
            let key = &folded.text()[at.clone()];
            let targets = &self.targets;
            let near = match self.met.get(&written) {
                Some(near) => near,
                None => {
                    let near = near_to(targets, key);
                    &*self.met.entry(written.clone()).or_insert(near)
                }
            };
            for (target, errors) in near {
                found.insert((*target, written.clone(), *errors));
            }
            if let Some(before) = before.filter(|b| beside(&folded, b, &at)) {
                let first = &folded.text()[before.clone()];
                for (i, target) in targets.iter().enumerate() {
                    if target.from == target.to && is_split(&target.key, first, key) {
                        let first = text[folded.written(before.clone())].to_lowercase();
                        found.insert((i, format!("{first} {written}"), 1));
                    }
                }
            }
            before = Some(at);
        }
        let n = self.texts.len();
        let mut kept = false;
        for (target, form, errors) in found {
            let own = &self.targets[target];
            if own.from == own.to && form == self.question.words[own.from].written {
                continue;
            }
            let other_start = form.chars().next() != own.chars.first().copied() && errors > 0;
            let candidate = self.candidates.entry((target, form)).or_default();
            candidate.errors = errors;
            candidate.other_start = other_start;
            candidate.docs += 1;
            if candidate.texts.len() < TEXTS_OF_ONE {
                candidate.texts.push(n);
                kept = true;
            }
        }
        if kept {
            self.texts.push(Text {
                text: text.to_string(),
                clean,
            });
        }
    }

    /// Whether more texts could lead to a proposal.
    pub fn can_suggest(&self, missing: &[usize]) -> bool {
        match missing.is_empty() {
            true => self.targets.iter().any(|t| t.from != t.to),
            false => missing.len() <= MAX_CHANGES,
        }
    }

    /// The question with every word of `missing` (numbers of
    /// [`Question::wanted`]) as it could be meant. `None` when there is no such
    /// word for one of them: the search would still not find it. `fits` has the
    /// last say about a word. Without a missing word only two words that are one
    /// are proposed.
    pub fn suggest(
        &self,
        missing: &[usize],
        mut fits: impl FnMut(&str) -> bool,
    ) -> Option<Suggestion> {
        if missing.len() > MAX_CHANGES {
            return None;
        }
        let words = &self.question.words;
        let lost =
            |word: &Word| word.wanted && missing.iter().any(|i| words[*i].written == word.written);
        let scrubs = Cell::new(0);
        let mut changes: Vec<(usize, usize, String)> = Vec::new();
        if missing.is_empty() {
            changes.push(self.best(|t| t.from != t.to, &scrubs, &mut fits)?);
        }
        for (i, word) in words.iter().enumerate().filter(|(_, w)| lost(w)) {
            let next = changes.last().map_or(0, |(_, to, _)| to + 1);
            if i < next {
                continue;
            }
            // A word that was typed twice is a target only once.
            let first = words
                .iter()
                .position(|w| w.wanted && w.written == word.written)?;
            let of_word = |t: &Target| {
                if t.from == t.to {
                    t.from == first
                } else {
                    t.from >= next && (t.from == i || t.to == i)
                }
            };
            let (from, to, form) = self.best(of_word, &scrubs, &mut fits)?;
            let (from, to) = if from == to { (i, i) } else { (from, to) };
            changes.push((from, to, form));
        }
        let mut text = String::new();
        let mut done = 0;
        let mut changed: Vec<(String, String)> = Vec::new();
        for (from, to, form) in changes {
            let at = words[from].at.start..words[to].at.end;
            text.push_str(&self.question.text[done..at.start]);
            text.push_str(&form);
            done = at.end;
            let change = (self.question.text[at].to_string(), form);
            if !changed.contains(&change) {
                changed.push(change);
            }
        }
        text.push_str(&self.question.text[done..]);
        Some(Suggestion { text, changed })
    }

    /// The best candidate for the targets `of` takes: the fewest errors, the same
    /// first letter, one word before two, in the most documents.
    fn best(
        &self,
        of: impl Fn(&Target) -> bool,
        scrubs: &Cell<usize>,
        fits: &mut impl FnMut(&str) -> bool,
    ) -> Option<(usize, usize, String)> {
        let mut ranked: Vec<_> = self
            .candidates
            .iter()
            .filter(|((target, _), _)| of(&self.targets[*target]))
            .collect();
        ranked.sort_by(|a, b| rank(*a).cmp(&rank(*b)));
        ranked.into_iter().find_map(|((target, form), candidate)| {
            let target = &self.targets[*target];
            let good = form.split(' ').any(&mut *fits) && self.is_open(form, candidate, scrubs);
            good.then(|| (target.from, target.to, form.clone()))
        })
    }

    /// Whether one of its texts has the word outside of a secret.
    fn is_open(&self, form: &str, candidate: &Candidate, scrubs: &Cell<usize>) -> bool {
        candidate.texts.iter().any(|n| {
            let there = &self.texts[*n];
            if there.clean {
                return true;
            }
            if scrubs.get() == MAX_SCRUBS {
                return false;
            }
            scrubs.set(scrubs.get() + 1);
            has(&clean(&there.text), form)
        })
    }
}

/// What makes a candidate better than another: the smaller one is.
fn rank<'a>(((target, form), c): (&'a (usize, String), &'a Candidate)) -> impl Ord + use<'a> {
    let split = form.contains(' ');
    let docs = Reverse(c.docs);
    (c.errors, c.other_start, split, docs, form.as_str(), *target)
}

/// The start of `text`, not in the middle of a word.
pub(crate) fn head(text: &str) -> &str {
    if text.len() <= MAX_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let end = text[..end].rfind(char::is_whitespace).unwrap_or(0);
    &text[..end]
}

/// Whether `text` has the word, or the two words, `form` as written.
fn has(text: &str, form: &str) -> bool {
    let folded = Folded::new(text);
    let (first, second) = match form.split_once(' ') {
        Some((first, second)) => (Some(first), second),
        None => (None, form),
    };
    let is =
        |at: &Range<usize>, word: &str| text[folded.written(at.clone())].to_lowercase() == word;
    let mut before: Option<Range<usize>> = None;
    for at in folded.words() {
        let follows = first.is_none_or(|first| {
            before
                .as_ref()
                .is_some_and(|b| beside(&folded, b, &at) && is(b, first))
        });
        if follows && is(&at, second) {
            return true;
        }
        before = Some(at);
    }
    false
}

/// Whether only one sign that joins or parts two words is between them.
fn beside(text: &Folded, first: &Range<usize>, second: &Range<usize>) -> bool {
    matches!(&text.text()[first.end..second.start], " " | "-" | "_")
}

fn is_split(whole: &str, first: &str, second: &str) -> bool {
    first.len() >= 2
        && second.len() >= 2
        && whole.len() == first.len() + second.len()
        && whole.starts_with(first)
        && whole.ends_with(second)
}

fn is_letters(word: &str) -> bool {
    word.chars().all(char::is_alphabetic)
}

/// How many errors a word may have. `None`: it is not changed.
fn most_errors(key: &str) -> Option<usize> {
    if !is_letters(key) {
        return None;
    }
    match key.chars().count() {
        0..=2 => None,
        3 => Some(0),
        4..=7 => Some(1),
        8..=MAX_WORD_CHARS => Some(2),
        _ => None,
    }
}

/// The targets that `key`, a word of a text, is near to.
fn near_to(targets: &[Target], key: &str) -> Vec<(usize, usize)> {
    if !is_letters(key) {
        return Vec::new();
    }
    let chars: Vec<char> = key.chars().collect();
    let mut out = Vec::new();
    for (i, target) in targets.iter().enumerate() {
        if key == target.key {
            // Two words that are one: a space too much.
            out.push((i, usize::from(target.from != target.to)));
            continue;
        }
        let Some(errors) = errors(&target.chars, &chars, target.errors) else {
            continue;
        };
        // So few letters are near to too many words. A swap leaves them the same.
        if target.chars.len() == 4 {
            let mut both = [target.chars.clone(), chars.clone()];
            both.iter_mut().for_each(|letters| letters.sort_unstable());
            if both[0] != both[1] {
                continue;
            }
        }
        out.push((i, errors));
    }
    out
}

/// How many letters to change, add, take away or swap with the next one to make
/// `b` of `a`; `None` when it is more than `most`.
fn errors(a: &[char], b: &[char], most: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > most {
        return None;
    }
    let mut above: Vec<usize> = Vec::new();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut next = vec![i];
        for j in 1..=b.len() {
            let other = usize::from(a[i - 1] != b[j - 1]);
            let mut least = (row[j] + 1).min(next[j - 1] + 1).min(row[j - 1] + other);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                least = least.min(above[j - 2] + 1);
            }
            next.push(least);
        }
        above = std::mem::replace(&mut row, next);
    }
    Some(row[b.len()]).filter(|n| *n <= most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(text: &str) -> Question {
        Question::new(text, |word, around| {
            word.chars().count() > 2 && !around.contains(':')
        })
    }

    /// What is proposed for `typed` when none of its words is in `texts`.
    fn proposed(typed: &str, texts: &[&str]) -> Option<String> {
        let q = question(typed);
        let missing: Vec<usize> = q.wanted().into_iter().map(|(i, _)| i).collect();
        with(q, &missing, texts)
    }

    fn with(q: Question, missing: &[usize], texts: &[&str]) -> Option<String> {
        let mut near = Near::new(q);
        texts.iter().for_each(|t| near.read(t, false));
        near.suggest(missing, |_| true).map(|s| s.text)
    }

    #[test]
    fn a_small_error_finds_the_word_as_it_is_written() {
        for (typed, there) in [
            ("rasberry", "raspberry"),   // one less
            ("raspberrry", "raspberry"), // one more
            ("raspbarry", "raspberry"),  // another one
            ("rapsberry", "raspberry"),  // two swapped
            ("arspberry", "raspberry"),  // the first two swapped
            ("from", "form"),            // swapped in a short one
            ("citta", "città"),          // no accent
            ("piu", "più"),              // no accent in a short one
            ("perchè", "perché"),        // another accent
            ("apuntamento", "appuntamento"),
            ("kuberntse", "kubernetes"), // two errors in a long one
        ] {
            let text = format!("Notes about {there}, and more");
            assert_eq!(proposed(typed, &[&text]).as_deref(), Some(there), "{typed}");
        }
    }

    #[test]
    fn a_word_that_is_only_a_little_alike_is_not_proposed() {
        for (typed, there) in [
            ("garden", "window"),
            ("casa", "cosa"), // four letters: too many words are near
            ("abc", "abd"),
            ("server", "servitu"),
            ("v2025", "v2026"), // a number is no typing error
            ("2025", "2026"),
            ("backup", "backup7"),
        ] {
            assert_eq!(proposed(typed, &[there]), None, "{typed}");
        }
    }

    #[test]
    fn a_word_split_or_joined() {
        assert_eq!(
            proposed("the backupplan", &["the backup plan of it"]),
            None,
            "`the` is missing too, and nothing is near it"
        );
        let q = question("my backupplan");
        assert_eq!(
            with(q, &[1], &["our backup-plan"]).as_deref(),
            Some("my backup plan")
        );
        // Both words are somewhere, only not together.
        let q = question("old data base file");
        assert_eq!(
            with(q, &[], &["a database"]).as_deref(),
            Some("old database file")
        );
        let q = question("rasp berry");
        assert_eq!(with(q, &[0], &["raspberry"]).as_deref(), Some("raspberry"));
        // Not when they do not stand beside each other in the text.
        assert_eq!(proposed("backupplan", &["backup. Then plan"]), None);
        assert_eq!(proposed("data, base", &["database"]), None);
    }

    #[test]
    fn the_rest_of_the_question_stays_as_it_was_typed() {
        let q = question("“Rasberry” tag:rasberry and rasberry JAM");
        let typed = q.wanted();
        assert_eq!(typed[0].1, "rasberry");
        assert_eq!(
            with(q.clone(), &[0], &["Raspberry"]).as_deref(),
            Some("“raspberry” tag:rasberry and raspberry JAM"),
            "a filter is not a word that is looked for"
        );
    }

    #[test]
    fn one_word_that_is_near_nothing_means_no_proposal() {
        assert_eq!(proposed("rasberry xqzvwk", &["raspberry"]), None);
        assert_eq!(
            proposed("rasberry windwo", &["raspberry", "window"]).as_deref(),
            Some("raspberry window")
        );
        assert_eq!(
            proposed("rasberry windwo gardn", &["raspberry window garden"]),
            None,
            "three guesses are a guess too many"
        );
    }

    #[test]
    fn fewer_errors_come_first_and_then_the_word_of_more_documents() {
        let texts = ["raspbery", "raspberry", "raspberry"];
        assert_eq!(proposed("rasberry", &texts).as_deref(), Some("raspberry"));
        let texts = ["raspberry raspberry", "rasberri", "rasberri"];
        assert_eq!(proposed("rasberry", &texts).as_deref(), Some("rasberri"));
        let mut turned = texts;
        turned.reverse();
        assert_eq!(proposed("rasberry", &turned).as_deref(), Some("rasberri"));
    }

    #[test]
    fn a_word_of_a_secret_is_not_proposed() {
        let secret = "machine git.example.com login demo password correcthorsebattery";
        assert!(
            !clean(secret).contains("correcthorsebattery"),
            "the scrub knows this one"
        );
        assert_eq!(proposed("correcthorsebatery", &[secret]), None);
        // The same word in plain prose is no secret.
        assert_eq!(
            proposed("correcthorsebatery", &[secret, "a correcthorsebattery"]).as_deref(),
            Some("correcthorsebattery")
        );
    }

    #[test]
    fn a_word_nobody_can_search_is_passed_over() {
        let mut near = Near::new(question("abuot"));
        near.read("about", true);
        assert!(near.suggest(&[0], |word| word != "about").is_none());
    }

    #[test]
    fn a_long_text_is_read_to_a_limit_and_no_word_is_cut() {
        let text = format!("{} raspberry", "x ".repeat(MAX_TEXT_BYTES));
        assert_eq!(proposed("rasberry", &[&text]), None);
        let fill = "x ".repeat((MAX_TEXT_BYTES - 8) / 2);
        assert_eq!(proposed("raspberr", &[&format!("{fill}raspberry")]), None);
    }

    #[test]
    fn what_the_index_is_asked_is_bounded() {
        let long = "abcdefghij".repeat(3);
        let q = question(&format!("{long} b2b form"));
        let lookups = q.lookups(0);
        assert_eq!(lookups.len(), 4);
        assert!(lookups
            .iter()
            .all(|l| l.terms.split(' ').count() < 2 * MAX_WORD_CHARS));
        assert!(q.lookups(1).is_empty(), "a word with a digit");
        let short = q.lookups(2);
        assert!(short.iter().all(|l| l.letters == 0));
        assert!(short[0].terms.split(' ').any(|t| t == "from"));
        let many = question("aaa bbb ccc ddd eee fff ggg hhh iii");
        assert_eq!(many.wanted().len(), MAX_WORDS);
        assert!(many.is_cut());
        assert!(!question("aaa aaa bbb").is_cut());
        assert_eq!(question("aaa aaa bbb").wanted().len(), 2);
    }
}

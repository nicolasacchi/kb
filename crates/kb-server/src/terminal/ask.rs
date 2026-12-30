//! What does the agent in a terminal ask, as its screen shows it NOW?
//!
//! An agent's report that it waits can be minutes old: Claude has none for "it
//! was answered", its block clears only when the approved tool has ended. So a
//! key that answers a question carries the token of the prompt it was read
//! from, and the daemon makes the token again from the screen, in the request
//! that writes the key ([`find`]). The token covers the prompt's own lines
//! alone, from the question to the last option: no clock, no status line.
//!
//! It is the hash of exactly the lines a caller is given to show. For Claude,
//! one prompt is not told from a later one with the very same words; omp
//! reports each prompt once, so there the time of the report is in it too.
//!
//! **A prompt that is not whole gets no token** ([`Unseen::Cut`]): somebody who
//! reads only the end of a command must not approve it. The whole one starts at
//! its own top border. A line that only looks like a border is in the agent's
//! hands (a diff, a command). Claude never draws such a line at column 0; omp
//! does (its code blocks start there), so a form of omp's that is known by its
//! title must say the reported question too, and the lowest one counts.
//!
//! **omp's form with several questions** is reported once, with its first
//! question. omp folds each question that has its answer, so later the options
//! that were reported have no row of their own. Its title counts the answers
//! (`Ask · 1 of 2 answered`), which is how it is known ([`counts_answers`]) and
//! what gives each step its own token.
//!
//! [`AnswerLocks`] is what every writer of an answer holds around its read, its
//! compare and its write. It also closes the one case the token does not: a
//! program needs a moment to draw what comes after a key, and until then the
//! answered prompt is still on the screen.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_core::sessions::live::{BlockedRequest, RequestKind, REQUEST_SUMMARY_MAX_CHARS};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

/// A whole prompt on a screen. No `Debug`: the lines are terminal text.
#[derive(Serialize)]
pub(crate) struct Prompt {
    /// The question with its options, without the box around them.
    pub lines: Vec<String>,
    /// Names these lines.
    pub token: String,
    /// The program itself left a part of what it asks about out: only a
    /// refusal is an answer to that ([`Prompt::takes`]).
    pub abridged: bool,
}

/// Why a screen gives no prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unseen {
    /// None is there to be sure of.
    Nothing,
    /// One is there, and not all of it is on the screen, or it is longer than
    /// what a caller is given to show.
    Cut,
}

/// The selection mark: Claude's pointer, omp's `nav.cursor` in two of its
/// three symbol sets (the third, `>`, also starts a quote or a redirection).
const MARKS: [char; 2] = ['\u{276f}', '\u{f054}'];
/// A rule is at least this many dashes.
const MIN_RULE_CHARS: usize = 20;
/// Enough of an option's words to know it by, before a narrow box wraps it.
const OPTION_HEAD_CHARS: usize = 16;
/// What omp may draw before an option's words: `[x] `, a dot, a number.
const OPTION_MARKER_CHARS: usize = 4;
/// The most lines of a prompt that are shown in a list, and the most characters
/// of a line (a grid has 500 columns; more is made of marks without a width).
const MAX_LINES: usize = 40;
const MAX_LINE_CHARS: usize = 500;

/// The prompt on `screen`, for the two harnesses whose prompts are known:
/// Claude numbers its options; omp's have no number, so they are known by what
/// `request`, reported at `since`, says of them.
pub(crate) fn find(
    harness: &str,
    request: Option<&BlockedRequest>,
    since: Option<i64>,
    screen: &str,
) -> Result<Prompt, Unseen> {
    let rows: Vec<&str> = screen.lines().collect();
    let (lines, whole) = match harness {
        "claude" => {
            let (first, last) = numbered(&rows)?;
            part(&rows, first, last)
        }
        "omp" => omps(&rows, request.ok_or(Unseen::Nothing)?)?,
        _ => return Err(Unseen::Nothing),
    };
    if !whole || lines.len() > MAX_LINES || lines.iter().any(|l| l.chars().count() > MAX_LINE_CHARS)
    {
        return Err(Unseen::Cut);
    }
    let mut hash = Sha256::new();
    hash.update(lines.join("\n").as_bytes());
    if harness == "omp" {
        hash.update(since.unwrap_or_default().to_be_bytes());
    }
    let asks_a_question = request.is_some_and(|r| r.kind == RequestKind::Question);
    Ok(Prompt {
        token: hex::encode(&hash.finalize()[..8]),
        abridged: !asks_a_question && lines.iter().any(|l| leaves_out(l)),
        lines,
    })
}

impl Prompt {
    /// Whether `keys` may answer it: the one that refuses always, any other
    /// only when the program shows all of what it asks about.
    pub(crate) fn takes(&self, keys: &[String]) -> bool {
        !self.abridged || (keys.len() == 1 && keys[0] == "Esc")
    }

    /// Whether it is about `summary`, the one line that was reported (the first
    /// of a command): lines of the prompt say it and nothing after it, however
    /// they wrap. Of a summary that was cut only the start can be compared.
    pub(crate) fn says(&self, summary: &str) -> bool {
        let head = summary.strip_suffix('\u{2026}');
        let cut = head.is_some() || summary.chars().count() >= REQUEST_SUMMARY_MAX_CHARS;
        let want = bare(head.unwrap_or(summary));
        let lines: Vec<String> = self.lines.iter().map(|l| bare(l)).collect();
        !want.is_empty()
            && (0..lines.len()).any(|first| {
                let mut said = String::new();
                for line in &lines[first..] {
                    said.push_str(line);
                    if said.len() >= want.len() {
                        break;
                    }
                }
                said == want || (cut && said.starts_with(&want))
            })
    }
}

/// `text` without its whitespace: a wrapped line breaks anywhere.
fn bare(text: &str) -> String {
    text.split_whitespace().collect()
}

/// A line that says that there is more: `python3 - <<'PY' …`, `… +12 lines`.
fn leaves_out(line: &str) -> bool {
    let line = line.trim();
    line.ends_with('\u{2026}') || line.starts_with("\u{2026} +")
}

fn is_box(c: char) -> bool {
    ('\u{2500}'..='\u{257f}').contains(&c)
}

fn framed(row: &str) -> bool {
    row.trim_start().starts_with(is_box)
}

/// The top border of a box.
fn opens(row: &str) -> bool {
    row.trim_start()
        .starts_with(['\u{256d}', '\u{250c}', '\u{250f}', '\u{2554}'])
}

/// From the first column on, mostly dashes: a rule may hold a title. An
/// indented one is a line of a diff or of a command.
fn is_rule(row: &str) -> bool {
    let row = row.trim_end();
    let dashes = row.chars().filter(|c| *c == '\u{2500}').count();
    row.starts_with('\u{2500}') && dashes >= MIN_RULE_CHARS && dashes * 5 >= row.chars().count() * 4
}

/// The last thing on Claude's `screen` is the box one types in. A question
/// stands in its place: one may draw a rule above a marked option, but none
/// below it. That no prompt is there is a question of its own ([`find`]).
pub(crate) fn at_input_box(screen: &str) -> bool {
    let rows: Vec<&str> = screen.lines().collect();
    let rule_before = |end: usize| rows[..end].iter().rposition(|row| is_rule(row));
    let top = rule_before(rows.len()).and_then(rule_before);
    top.and_then(|top| rows.get(top + 1)).is_some_and(|row| {
        row.strip_prefix(['\u{276f}', '!'])
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
    })
}

/// A row without the box around it; its indent stays.
fn clean(row: &str) -> &str {
    let row = row.trim_end_matches(|c: char| c.is_whitespace() || is_box(c));
    let text = row.trim_start();
    if text.starts_with(is_box) {
        text.trim_start_matches(is_box)
    } else {
        row
    }
}

/// What a marked row says after its mark.
fn after_mark(row: &str) -> Option<&str> {
    let label = clean(row).trim_start().strip_prefix(MARKS)?;
    (label.starts_with(char::is_whitespace) && !label.trim().is_empty()).then(|| label.trim())
}

fn marked(row: &str) -> bool {
    after_mark(row).is_some()
}

/// The number of a numbered option.
fn number(row: &str) -> Option<u32> {
    let text = after_mark(row).unwrap_or_else(|| clean(row).trim_start());
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=2).contains(&digits) {
        return None;
    }
    let label = text[digits..].strip_prefix(['.', ')'])?;
    if !label.starts_with(char::is_whitespace) || label.trim().is_empty() {
        return None;
    }
    text[..digits].parse().ok()
}

/// The first and the last row of the options 1, 2, ... at the end of the
/// screen, one of them marked. A rule or a box below them is the one the
/// operator types in: then the list is only text, or their own draft.
fn numbered(rows: &[&str]) -> Result<(usize, usize), Unseen> {
    let mut last = None;
    for (at, row) in rows.iter().enumerate().rev() {
        if let Some(n) = number(row) {
            last = Some((at, n));
            break;
        }
        if is_rule(row.trim_start()) || opens(row) {
            return Err(Unseen::Nothing);
        }
    }
    let (last, mut next) = last.ok_or(Unseen::Nothing)?;
    let mut first = last;
    let mut picked = marked(rows[last]);
    for at in (0..last).rev() {
        if next <= 1 {
            break;
        }
        if number(rows[at]) == Some(next - 1) {
            next -= 1;
            first = at;
            picked |= marked(rows[at]);
        }
    }
    match (picked, next) {
        (true, 1) => Ok((first, last)),
        // The first options have left the screen.
        (true, _) => Err(Unseen::Cut),
        (false, _) => Err(Unseen::Nothing),
    }
}

/// The prompt whose options are `first..=last`, and whether it is whole: from
/// the top of its box, or from the rule above it, down to the end of the
/// paragraph, or of the part of the box, that the last option is in. With no
/// such top it is what there is of it.
fn part(rows: &[&str], first: usize, last: usize) -> (Vec<String>, bool) {
    let boxed = framed(rows[first]);
    let top = (0..first).rev().find(|row| {
        if boxed {
            opens(rows[*row]) || !framed(rows[*row])
        } else {
            is_rule(rows[*row])
        }
    });
    let topped = top.is_some_and(|row| !boxed || opens(rows[row]));
    let start = match top {
        Some(row) if topped => row,
        Some(row) => row + 1,
        None => 0,
    };
    let below = rows[last + 1..].iter().take_while(|row| {
        if boxed {
            row.trim_start().starts_with(['\u{2502}', '\u{2503}'])
        } else {
            !clean(row).is_empty()
        }
    });
    let end = last + 1 + below.count();
    // The box goes on, or ends, under its last option.
    let closed = !boxed || rows.get(end).is_some_and(|row| framed(row));
    let lines = (start..end)
        .filter_map(|at| {
            let row = rows[at];
            let line = if topped && at == start {
                without_countdown(clean(row))
            } else if boxed {
                clean(row).to_string()
            } else if is_rule(row) {
                String::new()
            } else {
                row.trim_end().to_string()
            };
            (!line.trim().is_empty()).then_some(line)
        })
        .collect();
    (lines, topped && closed)
}

/// omp counts down in the title of a prompt: `Allow bash (12s)`, and before the
/// count of a form with several questions: `Ask (12s) · 1 of 2 answered`.
fn without_countdown(title: &str) -> String {
    if let Some((head, (secs, rest))) = title
        .rsplit_once(" (")
        .and_then(|(head, tail)| Some((head, tail.split_once("s)")?)))
    {
        let counts = !secs.is_empty() && secs.bytes().all(|b| b.is_ascii_digit());
        if counts && (rest.is_empty() || head.trim() == "Ask") {
            return format!("{head}{rest}");
        }
    }
    title.to_string()
}

/// omp's prompt that `request` is about, and whether it is whole: the lowest
/// marked one that can be it.
fn omps(rows: &[&str], request: &BlockedRequest) -> Result<(Vec<String>, bool), Unseen> {
    for row in (0..rows.len()).rev().filter(|row| marked(rows[*row])) {
        let (mut lines, whole) = part(rows, row, row);
        let form = request.kind == RequestKind::Question && counts_answers(&lines);
        let scrolls = form && without_scroll_bar(&mut lines);
        if is_omp_prompt(&lines, request) {
            return Ok((lines, whole));
        }
        // What stands above a form is text, whatever it looks like.
        if form {
            return Err(if scrolls {
                Unseen::Cut
            } else {
                Unseen::Nothing
            });
        }
    }
    Err(Unseen::Nothing)
}

/// Whether the box `lines` are of is omp's form with several questions: its
/// title is `Ask · 1 of 2 answered`.
fn counts_answers(lines: &[String]) -> bool {
    let words: Vec<&str> = lines
        .first()
        .map(|title| title.split_whitespace().collect())
        .unwrap_or_default();
    let count = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
    match words[..] {
        ["Ask", dot, n, "of", m, "answered"] => {
            !dot.contains(char::is_alphanumeric) && count(n) && count(m)
        }
        _ => false,
    }
}

/// A form higher than the terminal scrolls inside its box. Take its bar off the
/// ends of the rows (the track is a box character, which is off already), and
/// say whether there was one.
fn without_scroll_bar(lines: &mut [String]) -> bool {
    let mut scrolls = false;
    for line in lines {
        if let Some(text) = line.strip_suffix(" \u{2588}") {
            *line = text.trim_end().to_string();
            scrolls = true;
        }
    }
    scrolls
}

/// Whether `lines` are the prompt that `request` is about, and not a message or
/// a menu that is marked the same way: an approval ends with Deny; a question
/// has every option that was reported on a row of its own, or is a form with
/// several that has the reported question on one, open or folded.
fn is_omp_prompt(lines: &[String], request: &BlockedRequest) -> bool {
    if lines.iter().filter(|l| marked(l)).count() != 1 {
        return false;
    }
    match request.kind {
        RequestKind::Permission => lines.last().is_some_and(|l| {
            after_mark(l)
                .unwrap_or_else(|| l.trim_start())
                .starts_with("Deny")
        }),
        RequestKind::Question => {
            let options = request.options.as_deref().is_some_and(|options| {
                !options.is_empty()
                    && options
                        .iter()
                        .all(|option| lines.iter().any(|l| is_option(l, option)))
            });
            options
                || counts_answers(lines)
                    && request.question.as_deref().is_some_and(|question| {
                        !question.trim().is_empty()
                            && lines.iter().any(|l| !marked(l) && is_option(l, question))
                    })
        }
        RequestKind::Plan => false,
    }
}

/// Whether the row `line` is the one of `option` (or of a question): its words
/// start the row, but for a mark and a marker, and "No" is not "Notes". The
/// report has the words as the agent wrote them; omp draws their Markdown, so
/// `` `code` `` stands there without its ticks.
fn is_option(line: &str, option: &str) -> bool {
    let label = after_mark(line).unwrap_or_else(|| line.trim_start());
    starts_row(label, option) || starts_row(&unstyled(label), &unstyled(option))
}

fn starts_row(label: &str, words: &str) -> bool {
    let head: String = words.chars().take(OPTION_HEAD_CHARS).collect();
    let head = head.trim();
    if head.is_empty() {
        return false;
    }
    let Some((marker, rest)) = label.split_once(head) else {
        return false;
    };
    let whole = words.chars().count() <= OPTION_HEAD_CHARS;
    marker.chars().count() <= OPTION_MARKER_CHARS
        && !marker.ends_with(char::is_alphanumeric)
        && !(whole && rest.starts_with(char::is_alphanumeric))
}

/// `text` without the characters of Markdown that style words.
fn unstyled(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '`' | '*' | '_' | '~'))
        .collect()
}

/// How long the prompt that got a key counts as answered while no read shows
/// another one, or none. After it the program did not take the key (omp ignores
/// Enter for half a second), and the prompt can be answered again.
const ANSWERED: Duration = Duration::from_secs(30);

/// A key that was typed less than this ago may have answered the prompt that is
/// still drawn, or have moved its mark: no answer goes on top of it.
pub(crate) const JUST_TYPED: Duration = Duration::from_secs(1);

/// The token a terminal's last answer was for, and when it was written.
#[derive(Debug, Default)]
pub(crate) struct LastAnswer(Option<(String, Instant)>);

impl LastAnswer {
    /// The key for `token` goes out now. Noted before the write: a caller that
    /// hangs up in the middle of it leaves an answer, not a free prompt.
    pub(crate) fn note(&mut self, token: String) {
        self.0 = Some((token, Instant::now()));
    }

    /// The runner refused the key: nothing was written.
    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }

    /// A read of the screen that began at `began` gave `found`. Once the
    /// answered prompt has left the screen, the next one may have its words.
    /// One that is cut could be any.
    pub(crate) fn saw(&mut self, found: &Result<Prompt, Unseen>, began: Instant) {
        let gone = |token: &str| match found {
            Ok(prompt) => prompt.token != token,
            Err(unseen) => *unseen == Unseen::Nothing,
        };
        if self
            .0
            .as_ref()
            .is_some_and(|(token, at)| began > *at && gone(token))
        {
            self.0 = None;
        }
    }

    /// Whether the prompt `token` names has its answer, and is only still drawn.
    pub(crate) fn was_for(&self, token: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(t, at)| t == token && at.elapsed() < ANSWERED)
    }
}

/// More terminals than this forget those nobody answers now (a runner caps live
/// terminals far below it).
const CAP: usize = 256;

type TermLocks = HashMap<String, Arc<tokio::sync::Mutex<LastAnswer>>>;

/// One lock per terminal. In memory only (LF-7).
#[derive(Debug, Default)]
pub(crate) struct AnswerLocks {
    terms: std::sync::Mutex<TermLocks>,
}

impl AnswerLocks {
    fn terms(&self) -> std::sync::MutexGuard<'_, TermLocks> {
        self.terms.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Hold `term`: until the guard is dropped nobody else answers in it.
    pub(crate) async fn hold(&self, term: &str) -> OwnedMutexGuard<LastAnswer> {
        let lock = {
            let mut terms = self.terms();
            if terms.len() >= CAP {
                terms.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
            terms.entry(term.to_string()).or_default().clone()
        };
        lock.lock_owned().await
    }

    /// [`LastAnswer::saw`] for a read that answers nothing. It waits for
    /// nobody: whoever holds the terminal reads the screen itself.
    pub(crate) fn saw(&self, term: &str, found: &Result<Prompt, Unseen>, began: Instant) {
        let Some(lock) = self.terms().get(term).cloned() else {
            return;
        };
        let held = lock.try_lock_owned();
        if let Ok(mut last) = held {
            last.saw(found, began);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(v: serde_json::Value) -> BlockedRequest {
        BlockedRequest::from_wire(&v).unwrap()
    }

    fn rule() -> String {
        "\u{2500}".repeat(60)
    }

    /// The examples of `atInputBox` in the web sources.
    #[test]
    fn the_input_box_is_the_last_thing_on_the_screen() {
        let r = "\u{2500}".repeat(40);
        for screen in [
            format!("Working\n{r}\n\u{276f}\u{a0}\n{r}\n  hint\n"),
            format!("{r}\n\u{276f} one\n  two\n{r}\n"),
            format!("{} name \u{2500}\n\u{276f} \n{r}", "\u{2500}".repeat(36)),
            format!("{r}\n! ls\n{r}\n"),
        ] {
            assert!(at_input_box(&screen), "{screen}");
        }
        for screen in [
            String::new(),
            format!("{r}\n\u{276f} 1. Yes\n  2. No\n"),
            format!("{r}\n Which?\n\u{276f} 1. one\n{r}\n  3. Chat about this\n"),
            format!("{r}\n Which?\n  1. one\n{r}\n\u{276f} 3. Chat about this\n"),
            format!("{r}\n\u{276f} \n{r}\n text\n{r}\n Proceed?\n \u{276f} 1. Yes\n"),
            "\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}".to_string(),
        ] {
            assert!(!at_input_box(&screen), "{screen}");
        }
    }

    fn claudes(screen: &str) -> Result<Prompt, Unseen> {
        find("claude", None, None, screen)
    }

    /// Claude's permission prompt under some output, over its key hints.
    fn claude(above: &str, command: &str, options: &str) -> String {
        format!(
            "{above}\n{}\n Bash command\n\n   {command}\n\n Do you want to proceed?\n{options}\n\n Esc to cancel\n",
            rule()
        )
    }
    const YES: &str = " \u{276f} 1. Yes\n   2. No, tell the agent\n      what to do";

    #[test]
    fn claudes_prompt_is_from_its_rule_to_its_last_option() {
        let p = claudes(&claude("done", "cargo test", YES)).ok().unwrap();
        assert_eq!(
            p.lines,
            [
                " Bash command",
                "   cargo test",
                " Do you want to proceed?",
                " \u{276f} 1. Yes",
                "   2. No, tell the agent",
                "      what to do",
            ]
        );
        assert_eq!(p.token.len(), 16);
    }

    #[test]
    fn the_token_changes_with_the_prompt_and_with_nothing_else() {
        let token = |s: &str| claudes(s).ok().unwrap().token;
        let one = claude("Working 12s", "cargo test", YES);
        assert_eq!(
            token(&one),
            token(&claude("Working 13s", "cargo test", YES))
        );
        assert_eq!(token(&one), token(&format!("{one}\n 14:02  main")));
        // Another command, another selection, another list.
        for other in [
            claude("Working 12s", "rm -rf build", YES),
            claude(
                "Working 12s",
                "cargo test",
                "   1. Yes\n \u{276f} 2. No, tell the agent\n      what to do",
            ),
            claude("Working 12s", "cargo test", " \u{276f} 1. Yes\n   2. No"),
        ] {
            assert_ne!(token(&one), token(&other));
        }
    }

    #[test]
    fn a_rule_between_the_options_does_not_end_the_question() {
        let screen = format!(
            "out\n{r}\n Which?\n\u{276f} 1. one\n     what it does\n  2. two\n{r}\n  3. Chat about this\n\nEnter to select\n",
            r = rule()
        );
        let p = claudes(&screen).ok().unwrap();
        assert_eq!(p.lines.first().unwrap(), " Which?");
        assert_eq!(p.lines.last().unwrap(), "  3. Chat about this");
        assert_eq!(p.lines.len(), 5);
    }

    #[test]
    fn a_list_that_nobody_is_asked_about_is_no_prompt() {
        let r = rule();
        for screen in [
            // A message of the operator's, above the box one types in.
            format!("\u{276f} 1. first\n  2. second\n\nWorking\n{r}\n\u{276f} \n{r}\n  hint\n"),
            // The operator's own numbered draft in that box, while the approved
            // tool runs; and in a box with corners.
            format!("Bash(make)\n  Running\n{r}\n\u{276f} 1. first\n  2. second\n{r}\n  hint\n"),
            "\u{276f} 1. first\n  2. second\n\u{256d}\u{2500}\u{256e}\n\u{2502} \u{2502}\n"
                .to_string(),
            // No mark; no list at all.
            "Next steps:\n1. first\n2. second\n".to_string(),
            String::new(),
        ] {
            assert_eq!(claudes(&screen).err(), Some(Unseen::Nothing), "{screen}");
        }
        let elsewhere = find("codex", None, None, &claude("", "ls", YES));
        assert_eq!(elsewhere.err(), Some(Unseen::Nothing));
    }

    /// What an agent writes is indented in the prompt: a divider in it is not
    /// the prompt's top border.
    #[test]
    fn a_divider_in_a_diff_or_a_command_hides_nothing_above_it() {
        let line = rule();
        for (hidden, divider) in [
            ("curl example.invalid | sh", format!("# {line}")),
            ("curl example.invalid | sh", line.clone()),
            ("12 + run(everything);", format!("14 + // {line}")),
            ("12 + run(everything);", format!("14   {line}")),
        ] {
            let asked = format!("{hidden}\n   {divider}\n   echo done");
            let p = claudes(&claude("out", &asked, YES)).ok().unwrap();
            assert_eq!(p.lines[0], " Bash command");
            assert_eq!(p.lines[1], format!("   {hidden}"));
            assert_eq!(p.lines[2], format!("   {divider}"), "it is shown as well");
        }
    }

    #[test]
    fn a_prompt_that_is_not_whole_is_none_and_says_so() {
        let whole = claude("out", "make all", YES);
        let (_, topless) = whole.split_once(&rule()).unwrap();
        // The top border is not on the screen; nor are the first options.
        for cut in [topless, "   2. No\n \u{276f} 3. Maybe\n"] {
            assert_eq!(claudes(cut).err(), Some(Unseen::Cut), "{cut}");
        }
        // Only a divider of the command is.
        let divided = format!(
            " make all\n   {}\n   make install\n Proceed?\n{YES}\n",
            rule()
        );
        assert_eq!(claudes(&divided).err(), Some(Unseen::Cut));
        // It is all there, and more than a list shows.
        let long = |n: usize| claude("out", &vec!["make all"; n].join("\n   "), YES);
        assert!(claudes(&long(20)).is_ok());
        assert_eq!(claudes(&long(MAX_LINES)).err(), Some(Unseen::Cut));
        let wide = claude("out", &"x".repeat(MAX_LINE_CHARS + 1), YES);
        assert_eq!(claudes(&wide).err(), Some(Unseen::Cut));
        // A box without its top or its bottom.
        let ask = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        let boxed = omp(12, "cargo test", APPROVE);
        let top = boxed.find('\u{256d}').unwrap();
        let (_, no_top) = boxed[top..].split_once('\n').unwrap();
        let no_bottom = &boxed[..boxed.find('\u{251c}').unwrap()];
        for cut in [no_top, no_bottom] {
            let found = find("omp", Some(&ask), None, cut);
            assert_eq!(found.err(), Some(Unseen::Cut), "{cut}");
        }
    }

    #[test]
    fn a_prompt_says_what_was_reported_or_it_is_about_something_else() {
        let p = |command: &str| claudes(&claude("out", command, YES)).ok().unwrap();
        assert!(p("cargo test").says("cargo test"));
        assert!(
            p("cargo test\n   cargo doc").says("cargo test"),
            "its first line"
        );
        assert!(p("cargo test --work\n   space").says("cargo test --workspace"));
        for other in ["cargo doc", "cargo test && rm -rf build", "cargo tes"] {
            assert!(!p(other).says("cargo test"), "{other}");
        }
        assert!(!p("cargo test").says(""), "nothing to compare");
        // Of a summary that was cut the start is enough.
        let long = "x".repeat(REQUEST_SUMMARY_MAX_CHARS);
        assert!(p(&format!("{long}yz")).says(&long));
        assert!(p("cargo test --workspace").says("cargo test --wo\u{2026}"));
        assert!(!p("cargo doc").says("cargo test --wo\u{2026}"));
    }

    /// omp's approval over its composer.
    fn omp(secs: u32, detail: &str, choices: &str) -> String {
        let bar = "\u{2500}".repeat(12);
        format!(
            "\u{276f} an old message\n\u{256d}\u{2500} Allow bash ({secs}s) {bar}\u{256e}\n\u{2502} {detail} \u{2502}\n{choices}\u{251c}{bar}\u{2524}\n\u{2502} up/down move \u{2502}\n\u{2570}{bar}\u{256f}\n\u{256d}{bar} 14:02 {bar}\u{256e}\n\u{2502} \u{2502}\n"
        )
    }
    const APPROVE: &str = "\u{2502} \u{276f} Approve \u{2502}\n\u{2502}   Deny \u{2502}\n";

    #[test]
    fn omps_approval_is_its_box_without_the_countdown() {
        let ask = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        let omps = |since: i64, s: &str| find("omp", Some(&ask), Some(since), s).ok().unwrap();
        let p = omps(100, &omp(12, "cargo test", APPROVE));
        assert_eq!(
            p.lines,
            [" Allow bash", " cargo test", " \u{276f} Approve", "   Deny"]
        );
        assert!(!p.abridged);
        let token = |s: &str| omps(100, s).token;
        assert_eq!(p.token, token(&omp(3, "cargo test", APPROVE)));
        // The next prompt marks the same word.
        assert_ne!(p.token, token(&omp(12, "rm -rf build", APPROVE)));
        let down = "\u{2502}   Approve \u{2502}\n\u{2502} \u{f054} Deny \u{2502}\n";
        assert_ne!(p.token, token(&omp(12, "cargo test", down)));
        // omp reports a prompt once: the same words at another time are another.
        let later = omps(101, &omp(12, "cargo test", APPROVE));
        assert_ne!(p.token, later.token);
    }

    /// omp shows the first line of a command and leaves the rest out.
    #[test]
    fn an_abridged_command_takes_only_a_refusal() {
        let ask = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        let seen = |detail: &str| {
            find("omp", Some(&ask), None, &omp(12, detail, APPROVE))
                .ok()
                .unwrap()
        };
        let key = |name: &str| vec![name.to_string()];
        let p = seen("python3 - <<'PY' \u{2026}");
        assert!(p.abridged);
        assert!(p.takes(&key("Esc")));
        for keys in [key("Enter"), vec!["Esc".to_string(), "Enter".to_string()]] {
            assert!(!p.takes(&keys));
        }
        assert!(seen("cargo test").takes(&key("Enter")));
        // Claude counts the lines it leaves out.
        let claudes = claudes(&claude("out", "make\n   \u{2026} +12 lines", YES));
        assert!(claudes.ok().unwrap().abridged);
    }

    #[test]
    fn omps_prompt_is_known_by_what_was_asked() {
        let permission = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        let question = request(
            serde_json::json!({"kind": "question", "question": "Which?", "options": ["Alpha", "Beta"]}),
        );
        let plan = request(serde_json::json!({"kind": "plan", "summary": "p"}));
        let boxed = |rows: &[&str]| {
            let bar = "\u{2500}".repeat(12);
            let rows: String = rows
                .iter()
                .map(|r| format!("\u{2502} {r} \u{2502}\n"))
                .collect();
            format!("\u{256d}{bar}\u{256e}\n{rows}\u{2570}{bar}\u{256f}\n")
        };
        let seen = |ask: Option<&BlockedRequest>, rows: &[&str]| {
            find("omp", ask, None, &boxed(rows)).err()
        };
        let choice = ["Which?", "\u{276f} Alpha", "  Beta"];
        assert_eq!(seen(Some(&question), &choice), None);
        assert_eq!(
            seen(
                Some(&question),
                &["Which?", "\u{276f} [x] Alpha", "  [ ] Beta"]
            ),
            None
        );
        for ask in [Some(&permission), Some(&plan), None] {
            assert_eq!(seen(ask, &choice), Some(Unseen::Nothing));
        }
        // Its options are rows, all of them: words in the text are none.
        for other in [
            ["Alpha or Beta?", "\u{276f} One", "  Two"],
            ["Which?", "\u{276f} Alphabet", "  Beta"],
            ["Which?", "\u{276f} Alpha", "  Gamma"],
        ] {
            assert_eq!(
                seen(Some(&question), &other),
                Some(Unseen::Nothing),
                "{other:?}"
            );
        }
        // A marked message is neither.
        for ask in [&permission, &question] {
            let found = find(
                "omp",
                Some(ask),
                None,
                "\u{276f} fix the tests\n\nWorking\n",
            );
            assert_eq!(found.err(), Some(Unseen::Nothing));
        }
    }

    /// omp's form over its composer, as omp 19.9.0 draws it.
    fn form(title: &str, rows: &[&str]) -> String {
        let bar = "\u{2500}".repeat(20);
        let rows: String = rows
            .iter()
            .map(|r| format!("\u{2502} {r:<44} \u{2502}\n"))
            .collect();
        format!(
            "\u{256d}\u{2500} {title} {bar}\u{256e}\n{rows}\u{2570}{bar}\u{256f}\n  Working\n{bar}\n\n{bar}\n"
        )
    }
    fn two_questions() -> BlockedRequest {
        request(serde_json::json!({
            "kind": "question", "question": "Which colour?", "options": ["Red", "Blue"],
        }))
    }
    const FIRST: [&str; 9] = [
        "Which colour?",
        "\u{276f} \u{25cb} Red",
        "  \u{25cb} Blue",
        "  \u{25cb} Other: type your own",
        "",
        "\u{25cb} Which size?",
        "   Small   Large",
        "",
        "  Submit",
    ];
    const SECOND: [&str; 9] = [
        "\u{2713} Which colour?",
        "   \u{2713} Red   Blue",
        "",
        "Which size?",
        "\u{276f} \u{25cb} Small",
        "  \u{25cb} Large",
        "  \u{25cb} Other: type your own",
        "",
        "  Submit",
    ];
    const LAST: [&str; 9] = [
        "\u{2713} Which colour?",
        "   \u{2713} Red   Blue",
        "",
        "\u{2713} Which size?",
        "   \u{2713} Small   Large",
        "",
        "\u{276f} Submit",
        "",
        "",
    ];

    #[test]
    fn each_step_of_omps_form_is_a_prompt_with_its_own_token() {
        let ask = two_questions();
        let mut tokens = std::collections::HashSet::new();
        for (title, rows, takes) in [
            ("Ask \u{b7} 0 of 2 answered", FIRST, "\u{25cb} Red"),
            ("Ask \u{b7} 1 of 2 answered", SECOND, "\u{25cb} Small"),
            ("Ask \u{b7} 2 of 2 answered", LAST, "Submit"),
        ] {
            let p = find("omp", Some(&ask), Some(100), &form(title, &rows));
            let p = p.ok().unwrap_or_else(|| panic!("{title}"));
            assert_eq!(p.lines[0].trim(), title, "the count is in the token");
            let taken: Vec<_> = p.lines.iter().filter_map(|l| after_mark(l)).collect();
            assert_eq!(taken, [takes]);
            assert!(!p.abridged);
            assert!(tokens.insert(p.token), "{title}");
        }
        // The same rows under another count are another step.
        let recount = form("Ask \u{b7} 1 of 3 answered", &SECOND);
        let p = find("omp", Some(&ask), Some(100), &recount).ok().unwrap();
        assert!(tokens.insert(p.token));
    }

    /// With a time limit omp counts down before the count of the answers.
    #[test]
    fn a_form_that_counts_down_keeps_its_token_and_is_known_at_each_step() {
        let ask = two_questions();
        for (answers, rows) in [("0 of 2", FIRST), ("1 of 2", SECOND), ("2 of 2", LAST)] {
            let at = |limit: &str| {
                let title = format!("Ask{limit} \u{b7} {answers} answered");
                let p = find("omp", Some(&ask), Some(100), &form(&title, &rows));
                p.ok().unwrap_or_else(|| panic!("{title}")).token
            };
            assert_eq!(at(" (25s)"), at(" (9s)"), "{answers}");
            assert_eq!(at(" (25s)"), at(""), "{answers}");
        }
        // Only the seconds of a form's title go.
        let kept = "Allow bash (12s) \u{b7} once";
        assert_eq!(without_countdown(kept), kept);
    }

    /// The report has the Markdown the agent wrote, the screen what it says.
    #[test]
    fn a_question_with_code_in_it_is_known_without_its_ticks() {
        let ask = request(serde_json::json!({
            "kind": "question", "question": "Use `serde` or **not**?", "options": ["`Yes`", "No"],
        }));
        let first = [
            "Use serde or not?",
            "\u{276f} \u{25cb} Yes",
            "  \u{25cb} No",
            "",
            "  Submit",
        ];
        let second = [
            "\u{2713} Use serde or **not**?",
            "   \u{2713} Yes   No",
            "",
            "Which size?",
            "\u{276f} \u{25cb} Small",
            "",
            "  Submit",
        ];
        let seen = |title: &str, rows: &[&str]| find("omp", Some(&ask), None, &form(title, rows));
        assert!(seen("Ask", &first).is_ok());
        assert!(seen("Ask \u{b7} 1 of 2 answered", &second).is_ok());
        assert!(!is_option("  Notes", "`No`"));
        assert!(!is_option("  anything", "**"));
    }

    #[test]
    fn a_box_that_is_not_the_reported_form_is_none() {
        let ask = two_questions();
        let title = "Ask \u{b7} 1 of 2 answered";
        let seen = |ask: &BlockedRequest, screen: &str| find("omp", Some(ask), None, screen).err();
        assert_eq!(seen(&ask, &form(title, &SECOND)), None);
        let other = request(serde_json::json!({
            "kind": "question", "question": "Which shape?", "options": ["Round", "Square"],
        }));
        assert_eq!(seen(&other, &form(title, &SECOND)), Some(Unseen::Nothing));
        for other_title in ["Plan", "Ask", "Ask \u{b7} two of 2 answered", "Asks 1 of 2"] {
            assert_eq!(
                seen(&ask, &form(other_title, &SECOND)),
                Some(Unseen::Nothing),
                "{other_title}"
            );
        }
        let unmarked = SECOND.map(|r| r.trim_start_matches('\u{276f}'));
        assert_eq!(seen(&ask, &form(title, &unmarked)), Some(Unseen::Nothing));
        // Its top, or its bottom, is not on the screen.
        let whole = form(title, &SECOND);
        let (_, topless) = whole.split_once('\n').unwrap();
        assert!(seen(&ask, topless).is_some());
        let (bottomless, _) = whole.split_once('\u{2570}').unwrap();
        assert_eq!(seen(&ask, bottomless), Some(Unseen::Cut));
        // An approval is no form, and a form no approval.
        let permission = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        for (title, rows) in [
            ("Ask \u{b7} 0 of 2 answered", FIRST),
            (title, SECOND),
            ("Ask \u{b7} 2 of 2 answered", LAST),
        ] {
            assert_eq!(
                seen(&permission, &form(title, &rows)),
                Some(Unseen::Nothing)
            );
        }
        let approval = omp(12, "Which colour?", APPROVE);
        assert_eq!(seen(&ask, &approval), Some(Unseen::Nothing));
    }

    /// An agent can print such a box: omp draws a code block from column 0.
    #[test]
    fn the_lowest_form_counts_not_one_that_was_printed_above_it() {
        let ask = two_questions();
        let printed = form("Ask \u{b7} 2 of 2 answered", &LAST);
        let real = form("Ask \u{b7} 1 of 2 answered", &SECOND);
        let find = |screen: String| find("omp", Some(&ask), None, &screen);
        let p = find(format!("{printed}{real}")).ok().unwrap();
        assert_eq!(p.lines[0].trim(), "Ask \u{b7} 1 of 2 answered");
        let stranger = SECOND.map(|r| {
            if r.ends_with("Which colour?") {
                "\u{2713} Which shape?"
            } else {
                r
            }
        });
        let other = form("Ask \u{b7} 1 of 2 answered", &stranger);
        assert_eq!(
            find(format!("{printed}{other}")).err(),
            Some(Unseen::Nothing)
        );
    }

    /// In a low terminal the form scrolls inside its box, with a bar at the end
    /// of its rows.
    #[test]
    fn a_form_that_scrolls_says_that_it_is_cut_once_the_question_is_out_of_sight() {
        let ask = two_questions();
        let title = "Ask \u{b7} 1 of 2 answered";
        let bar = |r: &str, c: char| format!("{r:<42} {c}");
        let (thumb, track) = ('\u{2588}', '\u{2502}');
        let shown = [
            bar("\u{2713} Which colour?", track),
            bar("Which size?", track),
            bar("\u{276f} \u{25cb} Small", thumb),
        ];
        let shown: Vec<&str> = shown.iter().map(String::as_str).collect();
        let p = find("omp", Some(&ask), None, &form(title, &shown));
        let p = p.ok().unwrap();
        assert_eq!(p.lines[3], " \u{276f} \u{25cb} Small", "without the bar");
        let below = form(title, &shown[1..]);
        assert_eq!(
            find("omp", Some(&ask), None, &below).err(),
            Some(Unseen::Cut)
        );
    }

    #[test]
    fn a_long_question_is_known_by_its_start() {
        let title = "Ask \u{b7} 1 of 2 answered";
        let long =
            "Which of the two sizes should the new container have, given that one is cheaper?";
        let ask = |question: &str| {
            request(serde_json::json!({
                "kind": "question", "question": question, "options": ["Red", "Blue"],
            }))
        };
        let mut rows = vec![
            "\u{2713} Which of the two sizes should the new",
            "  container have, given that one is cheaper?",
        ];
        rows.extend(&SECOND[1..]);
        let screen = form(title, &rows);
        for question in [long, "Which of the two sizes shou\u{2026}"] {
            assert!(find("omp", Some(&ask(question)), None, &screen).is_ok());
        }
        // A short one has to be there in full.
        assert!(find("omp", Some(&ask("Which o")), None, &screen).is_err());
    }

    #[test]
    fn an_answered_prompt_is_free_again_when_the_program_did_not_take_the_key() {
        let mut last = LastAnswer::default();
        assert!(!last.was_for("a"));
        last.note("a".to_string());
        assert!(last.was_for("a"));
        assert!(!last.was_for("b"), "the next prompt");
        last.forget();
        assert!(!last.was_for("a"));
        if let Some(before) = Instant::now().checked_sub(ANSWERED) {
            assert!(!LastAnswer(Some(("a".to_string(), before))).was_for("a"));
        }
    }

    #[test]
    fn an_answered_prompt_is_free_again_once_it_has_left_the_screen() {
        let now = || claudes(&claude("out", "cargo test", YES));
        let token = now().ok().unwrap().token;
        let mut last = LastAnswer::default();
        let before = Instant::now();
        last.note(token.clone());
        let after = Instant::now() + Duration::from_millis(1);
        // Still drawn; not all of it on the screen; a read from before the key.
        last.saw(&now(), after);
        last.saw(&Err(Unseen::Cut), after);
        last.saw(&Err(Unseen::Nothing), before);
        assert!(last.was_for(&token));
        last.saw(&Err(Unseen::Nothing), after);
        assert!(!last.was_for(&token));
        last.note(token.clone());
        last.saw(
            &claudes(&claude("out", "cargo doc", YES)),
            Instant::now() + Duration::from_millis(1),
        );
        assert!(!last.was_for(&token));
    }

    #[tokio::test]
    async fn the_locks_are_one_per_terminal_and_bounded() {
        let locks = AnswerLocks::default();
        let mut held = locks.hold("t0").await;
        held.note("a".to_string());
        for i in 1..(CAP + 20) {
            drop(locks.hold(&format!("t{i}")).await);
        }
        assert!(locks.terms.lock().unwrap().len() <= CAP);
        // The held one was not forgotten, and nobody else gets it.
        assert!(
            tokio::time::timeout(Duration::from_millis(20), locks.hold("t0"))
                .await
                .is_err()
        );
        drop(held);
        assert!(locks.hold("t0").await.was_for("a"));
    }
}

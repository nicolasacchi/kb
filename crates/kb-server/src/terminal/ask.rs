//! What does the agent in a terminal ask, as its screen shows it NOW?
//!
//! An agent's report that it waits can be minutes old: Claude has none for "it
//! was answered", its block clears only when the approved tool has ended. So a
//! key that answers a question carries the token of the prompt it was read
//! from, and the daemon makes the token again from the screen, in the request
//! that writes the key ([`find`]). The token covers the prompt's own lines
//! alone, from the question to the last option: no clock, no status line.
//!
//! It is the hash of exactly the lines a caller is given to show. One prompt is
//! not told from a later one with the very same words.
//!
//! [`AnswerLocks`] is what every writer of an answer holds around its read, its
//! compare and its write. It also closes the one case the token does not: a
//! program needs a moment to draw what comes after a key, and until then the
//! answered prompt is still on the screen.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kb_core::sessions::live::{BlockedRequest, RequestKind};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

/// A prompt on a screen. No `Debug`: the lines are terminal text.
#[derive(Serialize)]
pub(crate) struct Prompt {
    /// The question with its options, without the box around them.
    pub lines: Vec<String>,
    /// Names these lines.
    pub token: String,
}

/// The selection mark: Claude's pointer, omp's `nav.cursor` in two of its
/// three symbol sets (the third, `>`, also starts a quote or a redirection).
const MARKS: [char; 2] = ['\u{276f}', '\u{f054}'];
/// A rule is at least this many dashes.
const MIN_RULE_CHARS: usize = 20;
/// Enough of an option's words to know it by, before a narrow box wraps it.
const OPTION_HEAD_CHARS: usize = 16;

/// The prompt on `screen`, for the two harnesses whose prompts are known:
/// Claude numbers its options; omp's have no number, so they are known by what
/// `request` says of them. `None` when there is none to be sure of.
pub(crate) fn find(
    harness: &str,
    request: Option<&BlockedRequest>,
    screen: &str,
) -> Option<Prompt> {
    let rows: Vec<&str> = screen.lines().collect();
    let lines = match harness {
        "claude" => {
            let (first, last) = numbered(&rows)?;
            part(&rows, first, last)
        }
        "omp" => {
            let request = request?;
            (0..rows.len())
                .rev()
                .filter(|row| marked(rows[*row]))
                .map(|row| part(&rows, row, row))
                .find(|lines| is_omp_prompt(lines, request))?
        }
        _ => return None,
    };
    let token = hex::encode(&Sha256::digest(lines.join("\n").as_bytes())[..8]);
    Some(Prompt { lines, token })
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

/// Mostly dashes: a rule may hold a title.
fn is_rule(row: &str) -> bool {
    let row = row.trim();
    let dashes = row.chars().filter(|c| *c == '\u{2500}').count();
    dashes >= MIN_RULE_CHARS && dashes * 5 >= row.chars().count() * 4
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
/// screen, one of them marked. Two rules below them are the box one types in:
/// then the list is only text.
fn numbered(rows: &[&str]) -> Option<(usize, usize)> {
    let mut rules = 0;
    let mut last = None;
    for (at, row) in rows.iter().enumerate().rev() {
        if is_rule(row) {
            rules += 1;
            if rules > 1 {
                return None;
            }
        } else if let Some(n) = number(row) {
            last = Some((at, n));
            break;
        }
    }
    let (last, mut next) = last?;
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
    (next == 1 && picked).then_some((first, last))
}

/// The prompt whose options are `first..=last`: from the top of its box, or
/// from the rule above it, or else the whole screen above (too much is safe,
/// too little would make two questions look alike); down to the end of the
/// paragraph, or of the part of the box, that the last option is in.
fn part(rows: &[&str], first: usize, last: usize) -> Vec<String> {
    let boxed = framed(rows[first]);
    let start = (0..first)
        .rev()
        .find(|row| {
            if boxed {
                opens(rows[*row]) || !framed(rows[*row])
            } else {
                is_rule(rows[*row])
            }
        })
        .unwrap_or(0);
    let below = rows[last + 1..].iter().take_while(|row| {
        if boxed {
            row.trim_start().starts_with(['\u{2502}', '\u{2503}'])
        } else {
            !clean(row).is_empty()
        }
    });
    let end = last + 1 + below.count();
    rows[start..end]
        .iter()
        .copied()
        .filter(|row| !boxed || framed(row))
        .map(|row| {
            if opens(row) {
                without_countdown(clean(row))
            } else {
                clean(row)
            }
        })
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// omp counts down in the title of a prompt: `Allow bash (12s)`.
fn without_countdown(title: &str) -> &str {
    match title.rsplit_once(" (") {
        Some((head, tail))
            if tail.strip_suffix("s)").is_some_and(|secs| {
                !secs.is_empty() && secs.bytes().all(|b| b.is_ascii_digit())
            }) =>
        {
            head
        }
        _ => title,
    }
}

/// Whether `lines` are the prompt that `request` is about, and not a message or
/// a menu that is marked the same way: an approval ends with Deny, a question
/// has its own options.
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
        RequestKind::Question => request.options.iter().flatten().any(|option| {
            let head: String = option.chars().take(OPTION_HEAD_CHARS).collect();
            !head.is_empty() && lines.iter().any(|l| l.contains(&head))
        }),
        RequestKind::Plan => false,
    }
}

/// How long the prompt that got a key may stay on the screen. After it the
/// program did not take the key (omp ignores Enter for half a second), and the
/// prompt can be answered again.
const REDRAW: Duration = Duration::from_secs(5);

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

    /// Whether the prompt `token` names has its answer, and is only still drawn.
    pub(crate) fn was_for(&self, token: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(t, at)| t == token && at.elapsed() < REDRAW)
    }
}

/// More terminals than this forget those nobody answers now (a runner caps live
/// terminals far below it).
const CAP: usize = 256;

/// One lock per terminal. In memory only (LF-7).
#[derive(Debug, Default)]
pub(crate) struct AnswerLocks {
    terms: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<LastAnswer>>>>,
}

impl AnswerLocks {
    /// Hold `term`: until the guard is dropped nobody else answers in it.
    pub(crate) async fn hold(&self, term: &str) -> OwnedMutexGuard<LastAnswer> {
        let lock = {
            let mut terms = self.terms.lock().unwrap_or_else(|p| p.into_inner());
            if terms.len() >= CAP {
                terms.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
            terms.entry(term.to_string()).or_default().clone()
        };
        lock.lock_owned().await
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
        let p = find("claude", None, &claude("done", "cargo test", YES)).unwrap();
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
        let token = |s: &str| find("claude", None, s).unwrap().token;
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
        let p = find("claude", None, &screen).unwrap();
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
            // No mark; the first option scrolled away; no list at all.
            "Next steps:\n1. first\n2. second\n".to_string(),
            "   2. No\n \u{276f} 3. Maybe\n".to_string(),
            String::new(),
        ] {
            assert!(find("claude", None, &screen).is_none(), "{screen}");
        }
        assert!(find("codex", None, &claude("", "ls", YES)).is_none());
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
        let p = find("omp", Some(&ask), &omp(12, "cargo test", APPROVE)).unwrap();
        assert_eq!(
            p.lines,
            [" Allow bash", " cargo test", " \u{276f} Approve", "   Deny"]
        );
        let token = |s: &str| find("omp", Some(&ask), s).unwrap().token;
        assert_eq!(p.token, token(&omp(3, "cargo test", APPROVE)));
        // The next prompt marks the same word.
        assert_ne!(p.token, token(&omp(12, "rm -rf build", APPROVE)));
        let down = "\u{2502}   Approve \u{2502}\n\u{2502} \u{f054} Deny \u{2502}\n";
        assert_ne!(p.token, token(&omp(12, "cargo test", down)));
    }

    #[test]
    fn omps_prompt_is_known_by_what_was_asked() {
        let permission = request(serde_json::json!({"kind": "permission", "tool": "bash"}));
        let question = request(
            serde_json::json!({"kind": "question", "question": "Which?", "options": ["Alpha", "Beta"]}),
        );
        let plan = request(serde_json::json!({"kind": "plan", "summary": "p"}));
        let choice = " Which?\n \u{276f} Alpha\n   Beta\n";
        assert!(find("omp", Some(&question), choice).is_some());
        assert!(find("omp", Some(&permission), choice).is_none());
        assert!(find("omp", Some(&plan), choice).is_none());
        assert!(find("omp", None, choice).is_none());
        // A marked message is neither.
        for ask in [&permission, &question] {
            assert!(find("omp", Some(ask), "\u{276f} fix the tests\n\nWorking\n").is_none());
        }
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
        if let Some(before) = Instant::now().checked_sub(REDRAW) {
            assert!(!LastAnswer(Some(("a".to_string(), before))).was_for("a"));
        }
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

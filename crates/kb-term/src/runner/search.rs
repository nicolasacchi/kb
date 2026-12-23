//! The `search` op (SEARCH): one text, looked for in every terminal.
//!
//! **What is searched.** The last [`LINES_MAX`] lines of the screen with its
//! scroll-back, as `capture-pane` prints them: plain text, without colours
//! or other sequences, and a wrapped line in one piece, so neither can split
//! a match. A program on the alternate screen hides the normal one: what it
//! shows are the newest lines, and the hidden screen and its scroll-back
//! come before them. Every holder that answers is searched, a terminal whose
//! program has ended included: its screen is still there to be read. A
//! capture changes nothing in the pane and enters no mode.
//!
//! **The text** is plain, not a pattern, and compared without regard to
//! case. It and the hits are the operator's screen text: never logged.
//!
//! **Bounds.** One tmux process per terminal, `AT_ONCE` at a time, and
//! `TIME_LIMIT` for the whole search. What was not done by then is ended
//! and counted in `skipped`, as is a holder that does not answer.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;
use tokio::time::{timeout_at, Instant};

use crate::runner::discovery;
use crate::runner::meta::is_hidden;
use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::{RealTmux, Tmux};
use crate::runner::{Runner, RunnerError};
use crate::wire::{SearchData, SearchHit, SearchTerm};

/// Shortest text searched for, in characters without the blanks around it.
pub const TEXT_MIN_CHARS: usize = 2;
/// Longest text searched for, in characters.
pub const TEXT_MAX_CHARS: usize = 200;
/// Most lines searched per terminal, counted from its last line with text.
/// `CAPTURE` spells the same number.
pub const LINES_MAX: usize = 5000;
/// Most hits returned per terminal.
pub const HITS_MAX: usize = 5;
/// Longest line returned, in characters.
pub const HIT_MAX_CHARS: usize = 240;
/// Terminals searched at the same time.
const AT_ONCE: usize = 4;
/// Longest time one search takes.
const TIME_LIMIT: Duration = Duration::from_secs(2);
/// Longest time one terminal takes, less than the whole: holders that hang
/// must not keep all the places until the end.
const CAPTURE_LIMIT: Duration = Duration::from_millis(800);

/// The one tmux command line that prints what is searched, oldest line
/// first. On the alternate screen that is three captures: the history, the
/// hidden normal screen (`-a`), and after [`ALTERNATE_MARK`] the alternate
/// one. A pane with no history skips the first, because `-E -1` would then
/// print a line of the screen.
const CAPTURE: [&str; 14] = [
    "if-shell",
    "-F",
    "-t",
    "kb",
    "#{&&:#{alternate_on},#{history_size}}",
    "capture-pane -p -J -S -5000 -E -1 -t kb",
    ";",
    "if-shell",
    "-F",
    "-t",
    "kb",
    "#{alternate_on}",
    "capture-pane -p -J -a -t kb ; display-message -p kb-term:alternate-screen ; capture-pane -p -J -t kb",
    "capture-pane -p -J -S -5000 -t kb",
];

/// The line [`CAPTURE`] prints between the hidden screen and the alternate
/// one, so that the empty rows at the foot of the first are not taken for
/// lines between the two.
const ALTERNATE_MARK: &str = "\nkb-term:alternate-screen\n";

/// Search `text` in every terminal of this runner.
pub async fn search<S: Supervisor>(
    runner: &Runner<S>,
    text: &str,
) -> Result<SearchData, RunnerError> {
    search_within(runner, text, TIME_LIMIT).await
}

async fn search_within<S: Supervisor>(
    runner: &Runner<S>,
    text: &str,
    limit: Duration,
) -> Result<SearchData, RunnerError> {
    let needle: Arc<str> = needle_of(text)?.into();
    let deadline = Instant::now() + limit;
    let ids = discovery::session_ids(runner);
    let total = ids.len();
    let mut waiting = ids.into_iter();
    // Dropped at the end of this function, which ends what still runs.
    let mut running: JoinSet<Option<SearchTerm>> = JoinSet::new();
    let mut terms = Vec::new();
    let mut searched = 0;
    loop {
        while running.len() < AT_ONCE && Instant::now() < deadline {
            let Some(id) = waiting.next() else { break };
            let sock = runner.holder_socket(&id);
            running.spawn(search_one(runner.tmux.clone(), sock, id, needle.clone()));
        }
        match timeout_at(deadline, running.join_next()).await {
            Ok(Some(Ok(Some(term)))) => {
                searched += 1;
                if !term.hits.is_empty() {
                    terms.push(term);
                }
            }
            // This one did not answer.
            Ok(Some(_)) => {}
            // All are done, or the time is up.
            Ok(None) | Err(_) => break,
        }
    }
    terms.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(SearchData {
        terms,
        searched: searched as u32,
        skipped: (total - searched) as u32,
    })
}

/// The hits of one terminal, or `None` when its holder does not answer.
async fn search_one(
    tmux: RealTmux,
    sock: PathBuf,
    id: String,
    needle: Arc<str>,
) -> Option<SearchTerm> {
    let out = tmux.run(&sock, &CAPTURE, Some(CAPTURE_LIMIT)).await.ok()?;
    if !out.ok {
        return None;
    }
    // Reading thousands of lines is not work for an async worker.
    let (hits, more) = tokio::task::spawn_blocking(move || find(&out.stdout, &needle))
        .await
        .ok()?;
    Some(SearchTerm { id, hits, more })
}

/// The text as it is compared, or the refusal of one that is too short, too
/// long or not one line. The refusal never repeats the text.
fn needle_of(text: &str) -> Result<String, RunnerError> {
    let needle = fold(text.chars().filter(|c| !is_hidden(*c)));
    if text.chars().count() > TEXT_MAX_CHARS
        || text.chars().any(char::is_control)
        || needle.trim().chars().count() < TEXT_MIN_CHARS
    {
        return Err(RunnerError::BadText(format!(
            "the text to search must be {TEXT_MIN_CHARS} to {TEXT_MAX_CHARS} characters on one line"
        )));
    }
    Ok(needle)
}

/// Lower case, character by character: the same whatever stands around it.
fn fold(chars: impl Iterator<Item = char>) -> String {
    chars.flat_map(char::to_lowercase).collect()
}

/// The newest lines of a capture that hold `needle`, and whether there are
/// more than were kept.
fn find(capture: &str, needle: &str) -> (Vec<SearchHit>, bool) {
    let (hidden, shown) = capture.rsplit_once(ALTERNATE_MARK).unwrap_or(("", capture));
    // The empty rows under the last output of a screen are no lines of it.
    let lines: Vec<&str> = [hidden, shown]
        .into_iter()
        .flat_map(|screen| screen.trim_end().lines())
        .collect();
    let mut hits = Vec::new();
    for (from_end, line) in lines.iter().rev().take(LINES_MAX).enumerate() {
        let Some(text) = hit(line, needle) else {
            continue;
        };
        if hits.len() == HITS_MAX {
            return (hits, true);
        }
        hits.push(SearchHit {
            text,
            from_end: from_end as u32,
        });
    }
    (hits, false)
}

/// `line` as a hit shows it, when it holds `needle`: control, zero-width and
/// text-direction characters are left out of the comparison and of the
/// result, a tab is one blank.
fn hit(line: &str, needle: &str) -> Option<String> {
    let chars: Vec<char> = line
        .trim_end()
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !is_hidden(*c))
        .collect();
    let at = fold(chars.iter().copied()).find(needle)?;
    if chars.len() <= HIT_MAX_CHARS {
        return Some(chars.into_iter().collect());
    }
    // `at` counts bytes of the folded line: the characters that end before
    // it or on it stand in front of the match.
    let mut folded = 0;
    let start = chars
        .iter()
        .take_while(|c| {
            folded += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            folded <= at
        })
        .count();
    let lead = HIT_MAX_CHARS.saturating_sub(needle.chars().count()) / 2;
    let from = start.saturating_sub(lead).min(chars.len() - HIT_MAX_CHARS);
    let mut cut = chars[from..from + HIT_MAX_CHARS].to_vec();
    if from > 0 {
        cut[0] = '…';
    }
    if from + HIT_MAX_CHARS < chars.len() {
        cut[HIT_MAX_CHARS - 1] = '…';
    }
    Some(cut.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::supervisor::fake::FakeSupervisor;
    use std::os::unix::fs::PermissionsExt;

    /// Holders whose capture is the text of a file. One without a file does
    /// not answer; one called `hang...` never finishes.
    struct Screens {
        runner: Runner<FakeSupervisor>,
        dir: tempfile::TempDir,
    }

    impl Screens {
        fn new(screens: &[(&str, Option<&str>)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().display().to_string();
            let script = dir.path().join("tmux.sh");
            let body = "#!/bin/sh\n\
                printf '%s\\n' \"$*\" >> '__DIR__/calls.log'\n\
                id=$(basename \"$2\" .sock)\n\
                case \"$id\" in hang*) exec sleep 60 ;; esac\n\
                exec cat \"__DIR__/$id.txt\"\n";
            std::fs::write(&script, body.replace("__DIR__", &root)).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let sessions = dir.path().join("run").join("s");
            std::fs::create_dir_all(&sessions).unwrap();
            for (id, screen) in screens {
                std::fs::write(sessions.join(format!("{id}.sock")), b"").unwrap();
                if let Some(screen) = screen {
                    std::fs::write(dir.path().join(format!("{id}.txt")), screen).unwrap();
                }
            }
            let cfg = crate::runner::config::RunnerConfig::test_config(
                dir.path().join("run"),
                script.to_string_lossy().into_owned(),
                PathBuf::from("/dev/null"),
            );
            Screens {
                runner: Runner::with_supervisor(cfg, FakeSupervisor::new()),
                dir,
            }
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(ToString::to_string)
                .collect()
        }
    }

    fn texts(hits: &[SearchHit]) -> Vec<(&str, u32)> {
        hits.iter().map(|h| (h.text.as_str(), h.from_end)).collect()
    }

    #[test]
    fn the_capture_asks_for_the_line_limit() {
        for command in [CAPTURE[5], CAPTURE[13]] {
            assert!(command.contains(&format!("-S -{LINES_MAX} ")), "{command}");
        }
        assert!(CAPTURE[12].contains(&format!(" {} ", ALTERNATE_MARK.trim())));
    }

    #[test]
    fn the_alternate_screen_is_the_newest_and_no_empty_row_lies_between() {
        let capture = format!("x first\n\nx hidden\n\n\n\n{ALTERNATE_MARK}\nx shown\n\n\n");
        let (hits, _) = find(&capture, "x ");
        assert_eq!(
            texts(&hits),
            [("x shown", 0), ("x hidden", 2), ("x first", 4)]
        );
        // One of the two can be empty.
        let (hits, _) = find(&format!("\n\n{ALTERNATE_MARK}x shown\n"), "x ");
        assert_eq!(texts(&hits), [("x shown", 0)]);
        let (hits, _) = find(&format!("x hidden\n\n{ALTERNATE_MARK}\n\n"), "x ");
        assert_eq!(texts(&hits), [("x hidden", 0)]);
    }

    #[test]
    fn a_text_is_refused_when_short_long_or_not_one_line() {
        let longest = "é".repeat(TEXT_MAX_CHARS);
        for ok in ["ab", " a b ", "ERROR: x", "日本", longest.as_str()] {
            assert!(needle_of(ok).is_ok(), "{ok:?}");
        }
        let long = "é".repeat(TEXT_MAX_CHARS + 1);
        for bad in [
            "",
            "a",
            " a ",
            "    ",
            "a\nb",
            "a\tb",
            "a\u{1b}[0mb",
            "ab\u{0}",
            "a\u{200b}\u{202e}",
            long.as_str(),
        ] {
            let err = needle_of(bad).expect_err(bad);
            assert_eq!(err.code(), "bad-text", "{bad:?}");
            assert_eq!(
                err.message(),
                "the text to search must be 2 to 200 characters on one line"
            );
        }
    }

    #[test]
    fn hits_are_newest_first_and_counted_from_the_last_line_with_text() {
        let capture = "Error: one\nok\nerror two  \nplain\n\n\n";
        let (hits, more) = find(capture, &needle_of("eRRoR").unwrap());
        assert_eq!(texts(&hits), [("error two", 1), ("Error: one", 3)]);
        assert!(!more);
        assert_eq!(find("\n\n", "error"), (Vec::new(), false));
    }

    #[test]
    fn the_text_is_no_pattern() {
        let needle = needle_of("a.*[b]").unwrap();
        let (hits, _) = find("axxb\nsays a.*[b] here\n", &needle);
        assert_eq!(texts(&hits), [("says a.*[b] here", 0)]);
    }

    #[test]
    fn at_most_five_hits_and_the_rest_is_said() {
        let capture: String = (1..=6).map(|n| format!("hit {n}\n")).collect();
        let (hits, more) = find(&capture, "hit");
        assert_eq!(
            texts(&hits),
            [
                ("hit 6", 0),
                ("hit 5", 1),
                ("hit 4", 2),
                ("hit 3", 3),
                ("hit 2", 4)
            ]
        );
        assert!(more);
        let (hits, more) = find("hit 1\nhit 2\nhit 3\nhit 4\nhit 5\n", "hit");
        assert_eq!((hits.len(), more), (5, false));
    }

    #[test]
    fn only_the_last_lines_are_searched() {
        let tail = "x\n".repeat(LINES_MAX - 1);
        let (hits, _) = find(&format!("needle\n{tail}"), "needle");
        assert_eq!(texts(&hits), [("needle", (LINES_MAX - 1) as u32)]);
        let (hits, _) = find(&format!("needle\nx\n{tail}"), "needle");
        assert!(hits.is_empty());
    }

    #[test]
    fn hidden_characters_do_not_split_a_match_and_are_not_returned() {
        let line = "con\u{200b}nec\u{202e}tion\tre\u{7}fused";
        assert_eq!(
            hit(line, "connection refused").as_deref(),
            Some("connection refused")
        );
        assert_eq!(
            hit("端末エラー発生", "エラー").as_deref(),
            Some("端末エラー発生")
        );
    }

    #[test]
    fn a_long_line_is_cut_around_the_match() {
        let count = |s: &str| s.chars().count();
        // Characters whose lower case is longer than they are stand in
        // front: the place is found in characters, not in bytes.
        let line = format!("{}needle{}", "İ".repeat(400), "é".repeat(400));
        let cut = hit(&line, "needle").unwrap();
        assert_eq!(count(&cut), HIT_MAX_CHARS);
        assert!(cut.starts_with("…İ") && cut.ends_with("é…"), "{cut}");
        let at = cut.chars().position(|c| c == 'n').unwrap();
        assert_eq!(at, (HIT_MAX_CHARS - 6) / 2);

        let start = hit(&format!("needle{}", "a".repeat(400)), "needle").unwrap();
        assert!(start.starts_with("needlea") && start.ends_with("a…"));
        let end = hit(&format!("{}needle", "a".repeat(400)), "needle").unwrap();
        assert!(end.starts_with("…a") && end.ends_with("aneedle"));
        assert_eq!((count(&start), count(&end)), (HIT_MAX_CHARS, HIT_MAX_CHARS));

        let whole = "a".repeat(HIT_MAX_CHARS);
        assert_eq!(hit(&whole, "aa"), Some(whole));
        // The longest text is whole in its hit.
        let longest = "b".repeat(TEXT_MAX_CHARS);
        let line = format!("{}{longest}{}", "a".repeat(300), "a".repeat(300));
        assert!(hit(&line, &longest).unwrap().contains(&longest));
    }

    #[tokio::test]
    async fn every_terminal_is_one_capture_and_a_silent_one_is_counted() {
        let host = Screens::new(&[
            ("bbbb2222", Some("nothing here\n")),
            ("aaaa1111", Some("the Needle\n$ \n")),
            ("cccc3333", None),
        ]);
        let data = search_within(&host.runner, "needle", Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(
            data,
            SearchData {
                terms: vec![SearchTerm {
                    id: "aaaa1111".to_string(),
                    hits: vec![SearchHit {
                        text: "the Needle".to_string(),
                        from_end: 1
                    }],
                    more: false,
                }],
                searched: 2,
                skipped: 1,
            }
        );
        let calls = host.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(
            calls.iter().all(|c| !c.contains("needle")),
            "the text is compared here, never handed to tmux: {calls:?}"
        );
    }

    #[tokio::test]
    async fn the_time_limit_ends_a_search_and_says_what_was_left_out() {
        let ids = ["hang0001", "hang0002", "hang0003", "hang0004", "hang0005"];
        let host = Screens::new(&ids.map(|id| (id, None::<&str>)));
        let data = search_within(&host.runner, "needle", Duration::from_millis(300))
            .await
            .unwrap();
        assert_eq!(
            data,
            SearchData {
                terms: Vec::new(),
                searched: 0,
                skipped: 5,
            }
        );
        assert!(host.calls().len() <= AT_ONCE, "{:?}", host.calls());
    }

    #[tokio::test]
    async fn holders_that_hang_do_not_keep_the_others_from_being_searched() {
        let hanging = ["hang0001", "hang0002", "hang0003", "hang0004"].map(|id| (id, None));
        let screens: Vec<_> = hanging
            .into_iter()
            .chain([("zzzz9999", Some("the needle\n"))])
            .collect();
        let host = Screens::new(&screens);
        let data = search_within(&host.runner, "needle", Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!((data.terms.len(), data.searched, data.skipped), (1, 1, 4));
    }

    #[tokio::test]
    async fn a_refused_text_starts_nothing() {
        let host = Screens::new(&[("aaaa1111", Some("a\n"))]);
        let err = search(&host.runner, "a").await.unwrap_err();
        assert_eq!(err.code(), "bad-text");
        assert!(host.calls().is_empty());
    }
}

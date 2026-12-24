//! What the operator writes on a terminal: a label and a pin.
//!
//! Both are user options of the terminal's own holder (`@kb_label`,
//! `@kb_pinned`), like every other fact the runner records: they live as
//! long as the terminal does and every reader sees the same ones. An unset
//! option means "not set".
//!
//! A label is free text. It is cleaned before it is stored, handed to tmux
//! as ONE argument, and read back as the value of a format variable, which
//! tmux prints without expanding again: `#{...}` and `#(...)` in a label
//! stay text on both ways.

use crate::runner::supervisor::Supervisor;
use crate::runner::tmux::Tmux;
use crate::runner::{Runner, RunnerError};
use crate::wire::MetaData;

/// The label option key (unset = no label).
pub const LABEL_OPTION: &str = "@kb_label";
/// The pin option key (`1` = pinned, unset = not pinned).
pub const PINNED_OPTION: &str = "@kb_pinned";
/// Longest label, in characters.
pub const LABEL_MAX_CHARS: usize = 40;
/// Longest terminal title the listing carries, in characters.
pub const TITLE_MAX_CHARS: usize = 120;

/// The `display-message -p` format both values are read back with. The
/// label is last: it is the one that is free text.
const META_FORMAT: &str = "#{@kb_pinned}\t#{@kb_label}";

/// A label as it is stored and listed, or `None` when nothing is left.
pub(crate) fn clean_label(raw: &str) -> Option<String> {
    clean_text(raw, LABEL_MAX_CHARS)
}

/// A program's terminal title as it is listed, or `None` when it says
/// nothing: it is empty, or it is the machine's `host` name, which tmux
/// gives every pane until a program sets a title.
pub(crate) fn clean_title(raw: &str, host: &str) -> Option<String> {
    clean_text(raw, TITLE_MAX_CHARS).filter(|title| title != host)
}

/// Control, zero-width and text-direction characters removed, blanks
/// trimmed, cut at `max` characters. The web app cleans a label the same
/// way (`cleanLabel` in `termPrefs.ts`).
fn clean_text(raw: &str, max: usize) -> Option<String> {
    let mut text: String = raw
        .chars()
        .filter(|c| !is_hidden(*c))
        .skip_while(|c| is_blank(*c))
        .take(max)
        .collect();
    let end = text.trim_end_matches(is_blank).len();
    text.truncate(end);
    (!text.is_empty()).then_some(text)
}

fn is_blank(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// `value` as one tmux argument. tmux ends a command at an argument whose
/// last character is `;`, and reads a last `\;` as the character itself.
pub(crate) fn as_argument(mut value: String) -> String {
    if value.ends_with(';') {
        value.insert(value.len() - 1, '\\');
    }
    value
}

/// Append the command that sets `option`, or unsets it for `None`.
fn push_write<'a>(argv: &mut Vec<&'a str>, option: &'a str, value: Option<&'a str>) {
    match value {
        Some(value) => argv.extend(["set-option", "-g", option, value, ";"]),
        None => argv.extend(["set-option", "-gu", option, ";"]),
    }
}

/// Write the given values and read both back, in one tmux process. A `None`
/// is left as it is; a label with nothing left after cleaning clears it.
pub async fn set_meta<S: Supervisor>(
    runner: &Runner<S>,
    id: &str,
    label: Option<&str>,
    pinned: Option<bool>,
) -> Result<MetaData, RunnerError> {
    let missing = || RunnerError::NotFound(format!("no session {id}"));
    let sock = runner.holder_socket(id);
    if !sock.exists() {
        return Err(missing());
    }
    let label = label.map(|raw| clean_label(raw).map(as_argument));
    let mut argv = Vec::with_capacity(13);
    if let Some(label) = &label {
        push_write(&mut argv, LABEL_OPTION, label.as_deref());
    }
    if let Some(pinned) = pinned {
        push_write(&mut argv, PINNED_OPTION, pinned.then_some("1"));
    }
    argv.extend(["display-message", "-p", META_FORMAT]);
    let out = runner.tmux.run(&sock, &argv, None).await?;
    if !out.ok {
        return Err(missing());
    }
    let (pin, label) = out
        .stdout
        .split_once('\t')
        .ok_or_else(|| RunnerError::TmuxFailed("unreadable label and pin".to_string()))?;
    Ok(MetaData {
        label: clean_label(label),
        pinned: pin == "1",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::discovery::fake_host::{FakeHost, IDS};

    #[test]
    fn a_label_is_cleaned_like_the_web_app_does_it() {
        for (raw, want) in [
            ("release", Some("release")),
            ("  two words \n", Some("two words")),
            ("a\tb\nc\u{0}\u{7f}\u{85}d", Some("abcd")),
            ("\u{202e}gpj\u{2066}.exe\u{200b}", Some("gpj.exe")),
            ("\u{61c}rtl", Some("rtl")),
            ("\u{feff} mark \u{feff}", Some("mark")),
            ("日本 🎉", Some("日本 🎉")),
            ("", None),
            (" \t\u{200d}\n ", None),
        ] {
            assert_eq!(clean_label(raw).as_deref(), want, "{raw:?}");
        }
    }

    #[test]
    fn text_is_cut_by_characters_and_never_ends_in_a_blank() {
        let long = "é".repeat(LABEL_MAX_CHARS + 5);
        assert_eq!(clean_label(&long), Some("é".repeat(LABEL_MAX_CHARS)));
        let blank_at_the_cut = format!("{} tail", "x".repeat(LABEL_MAX_CHARS - 1));
        assert_eq!(
            clean_label(&blank_at_the_cut),
            Some("x".repeat(LABEL_MAX_CHARS - 1))
        );
        // Leading blanks and hidden characters do not use up the length.
        let padded = format!("  \u{200b}{}", "y".repeat(LABEL_MAX_CHARS));
        assert_eq!(clean_label(&padded), Some("y".repeat(LABEL_MAX_CHARS)));
        let title = "t".repeat(TITLE_MAX_CHARS + 1);
        assert_eq!(
            clean_title(&title, "host-1"),
            Some("t".repeat(TITLE_MAX_CHARS))
        );
    }

    #[test]
    fn the_host_name_is_no_title() {
        assert_eq!(clean_title("host-1", "host-1"), None);
        assert_eq!(clean_title(" host-1 ", "host-1"), None);
        assert_eq!(
            clean_title("me@host-1", "host-1").as_deref(),
            Some("me@host-1")
        );
        assert_eq!(clean_title("", "host-1"), None);
    }

    #[test]
    fn a_last_semicolon_is_escaped_for_tmux_and_no_other() {
        for (value, want) in [
            ("a;", "a\\;"),
            ("a\\;", "a\\\\;"),
            (";", "\\;"),
            ("a;b", "a;b"),
            ("a", "a"),
        ] {
            assert_eq!(as_argument(value.to_string()), want);
        }
    }

    /// One process per write, whatever it changes, and the answer is what
    /// the holder says afterwards.
    #[tokio::test]
    async fn a_write_is_one_process_and_answers_what_the_holder_has() {
        let host = FakeHost::new(&[(LABEL_OPTION, "#{pane_pid} #(id)"), (PINNED_OPTION, "1")]);
        let written = "display-message -p #{@kb_pinned}\t#{@kb_label}";
        for (label, pinned, want) in [
            (
                Some(" #{pane_pid} #(id)\n"),
                Some(true),
                format!(
                    "set-option -g @kb_label #{{pane_pid}} #(id) ; \
                     set-option -g @kb_pinned 1 ; {written}"
                ),
            ),
            (
                Some("done;"),
                None,
                format!("set-option -g @kb_label done\\; ; {written}"),
            ),
            (
                Some(" \u{202e} "),
                None,
                format!("set-option -gu @kb_label ; {written}"),
            ),
            (
                None,
                Some(false),
                format!("set-option -gu @kb_pinned ; {written}"),
            ),
        ] {
            let before = host.calls().len();
            let data = set_meta(&host.runner, IDS[1], label, pinned).await.unwrap();
            assert_eq!(data.label.as_deref(), Some("#{pane_pid} #(id)"));
            assert!(data.pinned);
            let calls = host.calls().split_off(before);
            assert_eq!(calls.len(), 1, "{calls:?}");
            assert!(
                calls[0].ends_with(&format!("{}.sock {want}", IDS[1])),
                "{calls:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_unset_label_and_pin_read_as_not_set() {
        let host = FakeHost::new(&[]);
        let data = set_meta(&host.runner, IDS[0], Some(""), Some(false))
            .await
            .unwrap();
        assert_eq!(
            data,
            MetaData {
                label: None,
                pinned: false
            }
        );
    }

    /// No holder socket costs no process; a holder that does not answer is
    /// the same refusal.
    #[tokio::test]
    async fn an_absent_or_silent_terminal_is_not_found() {
        let host = FakeHost::new(&[]);
        let absent = set_meta(&host.runner, "dddd4444", Some("x"), None).await;
        assert_eq!(absent.unwrap_err().code(), "not-found");
        assert!(host.calls().is_empty());
        host.stop_answering();
        let silent = set_meta(&host.runner, IDS[0], Some("x"), None).await;
        assert_eq!(silent.unwrap_err().code(), "not-found");
    }
}

//! After a search that found nothing or almost nothing: which of its words is
//! the one that is nowhere, and how the question would read with the nearest
//! word that is there.
//!
//! The daemon answers both. The other words are printed with the command that
//! looks for them, and are not searched here. A daemon that does not know the
//! question, or is late, means one line less.
//!
//! The words are in no error and no log line: they can be private.

use std::time::Duration;

use kb_core::find_words::Asked;
use kb_core::invisible::one_line;
use reqwest::Client;
use serde_json::{json, Map, Value};

use super::search_groups::{clean, list, quoted, shorter, text_of};

/// The daemon says what it knows after 2.5 s.
const WAIT: Duration = Duration::from_secs(4);
/// With more hits than this the words are not asked about.
pub(super) const FEW: usize = 2;

/// Where the search was done.
pub(super) enum Searched<'a> {
    /// These kinds; empty means all four. `corpora`: every corpus, by the search
    /// that names no kind.
    Kinds(Vec<&'static str>),
    Corpus(&'a str),
}

pub(super) fn body(text: &str, searched: &Searched<'_>) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("text".into(), json!(text));
    match searched {
        Searched::Kinds(kinds) if kinds.is_empty() => {}
        Searched::Kinds(kinds) => {
            body.insert("kinds".into(), json!(kinds));
        }
        Searched::Corpus(kb) => {
            body.insert("kb".into(), json!(kb));
        }
    }
    body
}

/// What the daemon says about the words of a question.
#[derive(Default)]
pub(super) struct AboutWords {
    missing: Vec<String>,
    /// The question with other words, and which ones: typed, and there instead.
    near: Option<(String, Vec<(String, String)>)>,
    each_found: bool,
    partial: bool,
}

/// `None`: nothing is known.
pub(super) async fn ask(
    client: &Client,
    base: &str,
    text: &str,
    searched: &Searched<'_>,
) -> Option<AboutWords> {
    let url = format!("{}/api/search/words", base.trim_end_matches('/'));
    let request = client.post(url).timeout(WAIT).json(&body(text, searched));
    let answer = request.send().await.ok()?.error_for_status().ok()?;
    Some(AboutWords::of(&answer.json().await.ok()?))
}

impl AboutWords {
    pub(super) fn of(answer: &Value) -> Self {
        let near = &answer["near"];
        let changed = list(near, "changed").iter().filter_map(|c| {
            let (asked, there) = (text_of(c, "asked")?, text_of(c, "there")?);
            Some((clean(asked), clean(there)))
        });
        let changed: Vec<_> = changed.collect();
        Self {
            missing: list(answer, "missing")
                .iter()
                .filter_map(Value::as_str)
                .map(clean)
                .collect(),
            near: text_of(near, "text")
                .filter(|_| !changed.is_empty())
                .map(|text| (one_line(text), changed)),
            each_found: answer["each_found"].as_bool() == Some(true),
            partial: answer["partial"].as_bool() == Some(true),
        }
    }

    /// The one line to print about `text`. `nothing`: no hit at all. `whole`: no choice made
    /// the search narrower. `again`: the command that searches other words.
    pub(super) fn line(
        &self,
        text: &str,
        nothing: bool,
        whole: bool,
        again: impl Fn(&str) -> String,
    ) -> Option<String> {
        // With a hit on the table only a word that is nowhere is worth a line.
        if !nothing && self.missing.is_empty() {
            return None;
        }
        let missing = joined(self.missing.iter());
        let one = self.missing.len() == 1;
        // Of a question of one word it was said that nothing has it.
        let some = Asked::new(text).is_some_and(|a| a.words().len() > self.missing.len());
        if let Some((text, changed)) = &self.near {
            let said = match missing.is_empty() {
                true => String::new(),
                false if one => format!("{missing} finds nothing. "),
                false => format!("{missing} find nothing. "),
            };
            let there = joined(changed.iter().map(|(_, there)| there));
            return Some(format!(
                "{said}Did you mean {there}? Not searched; to search it: {}",
                again(text)
            ));
        }
        if !self.missing.is_empty() {
            let line = match one {
                true => format!("{missing} is the word that finds nothing."),
                false => format!("{missing} are the words that find nothing."),
            };
            return some.then_some(line);
        }
        (self.each_found && whole)
            .then(|| "Each word is there by itself, but not all of them together.".to_string())
    }

    pub(super) fn json(&self, again: impl Fn(&str) -> String) -> Value {
        let near = self.near.as_ref().map(|(text, changed)| {
            let changed = changed.iter();
            json!({
                "text": text,
                "changed": changed
                    .map(|(asked, there)| json!({"asked": asked, "there": there}))
                    .collect::<Vec<_>>(),
                // It was not searched. This does it.
                "command": again(text),
            })
        });
        json!({
            "missing": self.missing,
            "near": near,
            "each_found": self.each_found,
            "partial": self.partial,
        })
    }
}

/// `"a"`, `"a" and "b"`, `"a", "b" and "c"`.
fn joined<'a>(words: impl Iterator<Item = &'a String>) -> String {
    let mut words: Vec<String> = words.map(|w| format!("\"{}\"", shorter(w, 60))).collect();
    let last = words.pop().unwrap_or_default();
    match words.is_empty() {
        true => last,
        false => format!("{} and {last}", words.join(", ")),
    }
}

/// `kb search 'text'` with `flags` after it, or before it when the text could be
/// taken for a flag.
pub(super) fn command(text: &str, flags: &str) -> String {
    let words = quoted(&one_line(text));
    match text.starts_with('-') {
        true => format!("kb search{flags} -- {words}"),
        false => format!("kb search {words}{flags}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(answer: Value, nothing: bool, whole: bool) -> Option<String> {
        let again = |text: &str| command(text, " --kind boards");
        AboutWords::of(&answer).line("four words were typed", nothing, whole, again)
    }

    #[test]
    fn one_line_and_never_more_than_is_known() {
        let near = |missing: Value| {
            json!({"missing": missing, "each_found": false, "partial": false, "near": {
                "text": "raspberry tart",
                "changed": [{"asked": "rasberry", "there": "raspberry"}]}})
        };
        let command = "Not searched; to search it: kb search 'raspberry tart' --kind boards";
        assert_eq!(
            line(near(json!(["rasberry"])), true, true),
            Some(format!(
                "\"rasberry\" finds nothing. Did you mean \"raspberry\"? {command}"
            ))
        );
        // Not everything answered, so no word is called missing.
        assert_eq!(
            line(near(json!([])), true, true),
            Some(format!("Did you mean \"raspberry\"? {command}"))
        );
        assert_eq!(line(near(json!([])), false, true), None);

        let named = |words: Value| json!({"missing": words, "near": null, "each_found": false});
        assert_eq!(
            line(named(json!(["zzyzxq"])), false, true).as_deref(),
            Some("\"zzyzxq\" is the word that finds nothing.")
        );
        let one_word = AboutWords::of(&named(json!(["zzyzxq"])));
        assert_eq!(one_word.line("zzyzxq", true, true, str::to_string), None);
        assert_eq!(
            line(named(json!(["a1", "b2", "c3"])), true, true).as_deref(),
            Some("\"a1\", \"b2\" and \"c3\" are the words that find nothing.")
        );

        let apart = json!({"missing": [], "near": null, "each_found": true});
        assert_eq!(
            line(apart.clone(), true, true).as_deref(),
            Some("Each word is there by itself, but not all of them together.")
        );
        // A choice can be the reason just as well.
        assert_eq!(line(apart.clone(), true, false), None);
        assert_eq!(line(apart, false, true), None);
        assert_eq!(line(json!({}), true, true), None);
    }

    #[test]
    fn what_is_proposed_stays_one_word_for_the_shell() {
        assert_eq!(
            command("it's; rm x", " --limit 5"),
            "kb search 'it'\\''s; rm x' --limit 5"
        );
        assert_eq!(command("-x", " --limit 5"), "kb search --limit 5 -- '-x'");
    }

    #[test]
    fn the_request_is_the_one_of_the_shared_file() {
        let shared: Value =
            serde_json::from_str(include_str!("../../../../tests/fixtures/search-asks.json"))
                .unwrap();
        let mut whole = 0;
        for ask in list(&shared, "words") {
            let all = ["documents", "conversations", "memories", "boards"];
            let searched = list(&ask["searched"], "kinds");
            let mut kinds = Vec::new();
            kinds.extend(all.into_iter().filter(|k| searched.iter().any(|s| s == k)));
            if kinds.len() == all.len() {
                kinds.clear();
                whole += 1;
            }
            let text = text_of(&ask["searched"], "text").unwrap();
            let sent = Value::Object(body(text, &Searched::Kinds(kinds)));
            assert_eq!(sent, ask["body"]);
        }
        assert_eq!(whole, 1);
        let one = body("paint", &Searched::Corpus("notes"));
        assert_eq!(Value::Object(one), json!({"text": "paint", "kb": "notes"}));
    }
}

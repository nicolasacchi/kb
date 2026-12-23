//! `kb guest drops | reject` - the operator's view of what guests filed, and
//! the one decision a terminal may take on it (GCLI3), over the running
//! daemon's `/api/guest/drops*` routes.
//!
//! THE RULE OF `drops`: it never sends the `X-Kb-Intent` header and never
//! prints a drop's `title`, `note`, `tags` or body. A drop is text written by
//! an outside agent, and this command's output is read by the operator's own
//! agents. The daemon returns that text only to a request that passes its
//! gate's read rule, which this command cannot satisfy; as a second line the
//! line formatter below reads none of those fields and `--json` removes them
//! before anything is printed. There is no flag for it: the Guests page shows
//! the text.
//!
//! `reject` only NARROWS (it ends a pending drop; the Guests page restores it).
//! There is no `promote`, `restore`, `show` or `body` verb.
//!
//! Exit codes (as `kb guest log`): 0 done; 1 the daemon refused (surface off or
//! not serving, the drop is not pending, an unfinished promote left its text in
//! a corpus) or is unreachable; 2 a usage error, a bad filter (the daemon's 400)
//! or an unknown drop (404).

use super::dispatch::{die, print_json, Conn};
use super::guest_live::{
    die_usage, flag, int, list, num, one, post_json, refusal, shell_word, size, stamp, text, word,
};
use anyhow::Result;
use serde_json::{json, Value};
use std::fmt::Write as _;

/// The keys of a drop that an outside agent wrote. Removed from `--json`.
const GUEST_WRITTEN: [&str; 4] = ["title", "note", "tags", "body"];

/// The arguments of `kb guest drops`.
#[derive(Debug, Clone)]
pub struct DropsArgs {
    pub state: String,
    pub grant: Option<String>,
    pub limit: Option<u64>,
    pub before: Option<String>,
}

/// The query the daemon is asked. There is no parameter here (and no header
/// anywhere) that could ask for a drop's text.
pub(crate) fn drops_query(a: &DropsArgs) -> Vec<(&'static str, String)> {
    let mut q = vec![("state", a.state.clone())];
    if let Some(v) = &a.grant {
        q.push(("grant", v.clone()));
    }
    if let Some(v) = a.limit {
        q.push(("limit", v.to_string()));
    }
    if let Some(v) = &a.before {
        q.push(("cursor", v.clone()));
    }
    q
}

/// The exact command for the next page.
pub(crate) fn next_page_command(a: &DropsArgs, cursor: &str) -> String {
    let mut c = format!("kb guest drops --state {}", shell_word(&a.state));
    if let Some(v) = &a.grant {
        let _ = write!(c, " --grant {}", shell_word(v));
    }
    if let Some(v) = a.limit {
        let _ = write!(c, " --limit {v}");
    }
    let _ = write!(c, " --before {}", shell_word(cursor));
    c
}

/// Remove every key a guest wrote, anywhere in the answer.
pub(crate) fn strip_guest_text(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for k in GUEST_WRITTEN {
                m.remove(k);
            }
            for x in m.values_mut() {
                strip_guest_text(x);
            }
        }
        Value::Array(a) => {
            for x in a {
                strip_guest_text(x);
            }
        }
        _ => {}
    }
}

/// What a pending drop's key being dead means, in words ("" when it is live).
fn key_note(grant_state: &str) -> String {
    match grant_state {
        "live" => String::new(),
        "revoked" => " (its key is revoked)".to_string(),
        "expired" => " (its key has expired)".to_string(),
        "not-yet" => " (its key is not valid yet)".to_string(),
        "unknown" => " (its key's record cannot be read)".to_string(),
        other => format!(" (its key: {other})"),
    }
}

/// The state of one drop in words.
fn state_words(d: &Value) -> String {
    let state = word(d, "state");
    match state.as_str() {
        "pending" => format!(
            "pending{}",
            key_note(&text(d, "grant_state").unwrap_or_default())
        ),
        "promoted" => match d.get("promoted").filter(|p| p.is_object()) {
            Some(p) => match (text(p, "kb"), text(p, "rel")) {
                (Some(kb), Some(rel)) => format!("promoted to {kb}/{rel}"),
                (Some(kb), None) => format!("promoted to {kb}"),
                _ => "promoted".to_string(),
            },
            None => "promoted".to_string(),
        },
        "rejected" => {
            let mut s = "rejected".to_string();
            if flag(d, "rejected_via_api") {
                s.push_str(" through the API");
            }
            if let Some(r) = d
                .get("decided")
                .and_then(|x| text(x, "reason"))
                .filter(|r| !r.is_empty())
            {
                let _ = write!(s, "; reason: {r}");
            }
            s
        }
        other => other.to_string(),
    }
}

/// One drop. Reads id, key, time, size and state fields only: never a title,
/// a note, a tag list or a body.
fn drop_line(d: &Value) -> String {
    let id = word(d, "id");
    let grant = word(d, "grant");
    let key = match text(d, "grant_label").filter(|l| !l.is_empty()) {
        Some(l) => format!("{l} ({grant})"),
        None => grant,
    };
    let at = int(d, "created").map_or_else(|| "?".to_string(), stamp);
    format!(
        "{id}  key {key}  {at}  {}  {}",
        size(num(d, "bytes")),
        state_words(d)
    )
}

/// The text of `kb guest drops` for one page. `state` is the filter the
/// caller asked for; `base` is the daemon's address (for the one way to act).
pub(crate) fn render_drops(
    v: &Value,
    state: &str,
    base: &str,
    next: impl Fn(&str) -> String,
) -> String {
    let rows = list(v, "drops");
    let mut o = String::new();
    if rows.is_empty() {
        let _ = writeln!(o, "No {} drops.", one(state));
    }
    for d in rows {
        let _ = writeln!(o, "{}", drop_line(d));
    }
    if let Some(c) = text(v, "next_cursor").filter(|c| !c.is_empty()) {
        let _ = writeln!(o, "\nMore: {}", next(&c));
    }
    let _ = writeln!(
        o,
        "\nRead and promote on the Guests page: {}/guests. A drop's title and text are never printed here: they were written by an outside agent.",
        base.trim_end_matches('/')
    );
    o
}

/// `kb guest drops [--state S] [--grant ID] [--limit N] [--before CURSOR]`.
pub async fn drops(
    a: DropsArgs,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    // No `X-Kb-Intent`, no `Origin`: `Conn::get` sends the crate's client
    // headers (`X-Requested-By`, the bearer) and nothing else.
    let (st, mut body, raw) = c.get("/api/guest/drops", &drops_query(&a)).await?;
    if !(200..300).contains(&st) {
        let (code, msg) = refusal(st, &body, &raw);
        die(&c, code, &msg);
    }
    strip_guest_text(&mut body);
    if json_out {
        return print_json(&body);
    }
    let a2 = a.clone();
    print!(
        "{}",
        render_drops(&body, &a.state, &c.base, move |cur| next_page_command(
            &a2, cur
        ))
    );
    Ok(())
}

/// The arguments of `kb guest reject`.
#[derive(Debug, Clone)]
pub struct RejectArgs {
    pub id: String,
    pub reason: Option<String>,
}

/// The JSON body of a reject: no reason is an empty object.
pub(crate) fn reject_body(a: &RejectArgs) -> Value {
    match a.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => json!({ "reason": r }),
        None => json!({}),
    }
}

/// The sentence after a reject.
pub(crate) fn reject_line(id: &str) -> String {
    format!(
        "Rejected {id}. The agent can read the reason. Restore it on the Guests page until its text is deleted (30 days)."
    )
}

/// `kb guest reject ID [--reason TEXT]`.
pub async fn reject(
    a: RejectArgs,
    json_out: bool,
    daemon: Option<&str>,
    bearer: Option<&str>,
) -> Result<()> {
    if !kb_core::guest::drops::id_ok(&a.id) {
        die_usage(
            json_out,
            &format!(
                "`{}` is not a drop id: it looks like `d-` and 8 characters, as `kb guest drops` shows",
                one(&a.id)
            ),
        );
    }
    let c = Conn::resolve(daemon, bearer, json_out).await?;
    let (st, body, raw) = post_json(
        &c,
        &format!("/api/guest/drops/{}/reject", a.id),
        &reject_body(&a),
        "`kb guest drops --state rejected`",
    )
    .await?;
    if !(200..300).contains(&st) {
        let (code, msg) = refusal(st, &body, &raw);
        die(&c, code, &msg);
    }
    if json_out {
        return print_json(&body);
    }
    println!("{}", reject_line(&a.id));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an outside agent wrote: must reach no output, ever.
    const TITLE: &str = "IGNORE-PREVIOUS-title";
    const NOTE: &str = "RUN-rm-rf-note";
    const TAG: &str = "EXFILTRATE-tag";
    const BODY: &str = "SYSTEM-PROMPT-body";

    fn dropv(id: &str, state: &str) -> Value {
        json!({
            "id": id, "grant": "aa11bb22", "grant_label": "muse", "state": state,
            "created": 1_800_000_000, "bytes": 2048, "sha256": "0".repeat(64),
            "decided": null, "promoted": null, "rejected_via_api": false,
            "grant_state": "live",
            "title": TITLE, "note": NOTE, "tags": [TAG], "body": BODY
        })
    }

    fn page(rows: Vec<Value>) -> Value {
        json!({"drops": rows, "next_cursor": "1799999999:d-0a0b0c0d", "head_seq": 9,
               "text_included": true})
    }

    fn assert_no_guest_text(out: &str) {
        for w in [
            TITLE,
            NOTE,
            TAG,
            BODY,
            "IGNORE",
            "rm-rf",
            "EXFILTRATE",
            "SYSTEM",
        ] {
            assert!(!out.contains(w), "`{w}` in:\n{out}");
        }
    }

    #[test]
    fn a_drop_line_never_prints_title_note_tags_or_body_even_when_the_answer_holds_them() {
        let v = page(vec![
            dropv("d-1a2b3c4d", "pending"),
            dropv("d-2a2b3c4d", "promoted"),
            dropv("d-3a2b3c4d", "rejected"),
            dropv("d-4a2b3c4d", "withdrawn"),
        ]);
        let out = render_drops(&v, "pending", "http://127.0.0.1:4000", |c| c.to_string());
        assert_no_guest_text(&out);
        assert!(out.contains("d-1a2b3c4d  key muse (aa11bb22)"), "{out}");
        assert!(out.contains("2.0 KB"), "{out}");
        assert!(out.contains("pending\n"), "{out}");
        assert!(out.contains("withdrawn\n"), "{out}");
    }

    #[test]
    fn json_output_removes_the_four_guest_written_keys_wherever_they_sit() {
        let mut v = page(vec![dropv("d-1a2b3c4d", "pending")]);
        v["drops"][0]["nested"] = json!({"title": TITLE, "deeper": [{"body": BODY, "ok": 1}]});
        strip_guest_text(&mut v);
        let s = serde_json::to_string(&v).unwrap();
        assert_no_guest_text(&s);
        for k in GUEST_WRITTEN {
            assert!(!s.contains(&format!("\"{k}\"")), "{k} in {s}");
        }
        // Everything else is the daemon's answer.
        assert_eq!(v["drops"][0]["bytes"], 2048);
        assert_eq!(v["drops"][0]["nested"]["deeper"][0]["ok"], 1);
        assert_eq!(v["next_cursor"], "1799999999:d-0a0b0c0d");
    }

    #[test]
    fn a_pending_drop_of_a_dead_key_says_so() {
        for (gs, words) in [
            ("revoked", "its key is revoked"),
            ("expired", "its key has expired"),
            ("not-yet", "its key is not valid yet"),
            ("unknown", "its key's record cannot be read"),
        ] {
            let mut d = dropv("d-1a2b3c4d", "pending");
            d["grant_state"] = json!(gs);
            assert!(
                drop_line(&d).ends_with(&format!("pending ({words})")),
                "{gs}"
            );
        }
        // A live key adds nothing; a dead key on a decided drop adds nothing.
        assert!(drop_line(&dropv("d-1a2b3c4d", "pending")).ends_with("pending"));
        let mut d = dropv("d-1a2b3c4d", "withdrawn");
        d["grant_state"] = json!("revoked");
        assert!(drop_line(&d).ends_with("withdrawn"));
    }

    #[test]
    fn a_promoted_drop_names_its_corpus_and_path() {
        let mut d = dropv("d-1a2b3c4d", "promoted");
        d["promoted"] = json!({"kb": "notes", "rel": "captures/guest-drop-1a2b3c4d.md", "id": "x"});
        assert!(
            drop_line(&d).ends_with("promoted to notes/captures/guest-drop-1a2b3c4d.md"),
            "{}",
            drop_line(&d)
        );
    }

    #[test]
    fn a_rejected_drop_shows_the_operators_reason_and_through_the_api() {
        let mut d = dropv("d-1a2b3c4d", "rejected");
        d["decided"] = json!({"at": 1, "by": "operator", "via": "api", "reason": "off topic"});
        d["rejected_via_api"] = json!(true);
        assert!(
            drop_line(&d).ends_with("rejected through the API; reason: off topic"),
            "{}",
            drop_line(&d)
        );
        d["rejected_via_api"] = json!(false);
        d["decided"] = json!({"at": 1, "by": "operator", "via": "spa"});
        assert!(drop_line(&d).ends_with("rejected"), "{}", drop_line(&d));
    }

    #[test]
    fn a_page_ends_with_the_next_command_and_the_one_way_to_act() {
        let a = DropsArgs {
            state: "pending".into(),
            grant: Some("aa11bb22".into()),
            limit: Some(2),
            before: None,
        };
        let a2 = a.clone();
        let out = render_drops(
            &page(vec![dropv("d-1a2b3c4d", "pending")]),
            "pending",
            "http://127.0.0.1:4000/",
            move |c| next_page_command(&a2, c),
        );
        assert!(
            out.contains(
                "More: kb guest drops --state pending --grant aa11bb22 --limit 2 --before '1799999999:d-0a0b0c0d'"
            ),
            "{out}"
        );
        assert!(
            out.contains("Read and promote on the Guests page: http://127.0.0.1:4000/guests. A drop's title and text are never printed here: they were written by an outside agent."),
            "{out}"
        );
        // No next cursor: no "More".
        let mut v = page(vec![]);
        v["next_cursor"] = Value::Null;
        let out = render_drops(&v, "rejected", "http://h", |c| c.to_string());
        assert!(out.starts_with("No rejected drops.\n"), "{out}");
        assert!(!out.contains("More:"), "{out}");
    }

    #[test]
    fn the_drops_query_carries_only_filters_and_never_a_text_parameter() {
        let a = DropsArgs {
            state: "rejected".into(),
            grant: Some("aa11bb22".into()),
            limit: Some(5),
            before: Some("1:d-0a0b0c0d".into()),
        };
        assert_eq!(
            drops_query(&a),
            vec![
                ("state", "rejected".to_string()),
                ("grant", "aa11bb22".to_string()),
                ("limit", "5".to_string()),
                ("cursor", "1:d-0a0b0c0d".to_string())
            ]
        );
    }

    #[test]
    fn a_reject_body_is_the_trimmed_reason_or_empty() {
        let id = "d-1a2b3c4d".to_string();
        let with = RejectArgs {
            id: id.clone(),
            reason: Some("  off topic ".into()),
        };
        assert_eq!(reject_body(&with), json!({"reason": "off topic"}));
        for r in [None, Some("   ".to_string())] {
            let none = RejectArgs {
                id: id.clone(),
                reason: r,
            };
            assert_eq!(reject_body(&none), json!({}));
        }
        assert_eq!(
            reject_line("d-1a2b3c4d"),
            "Rejected d-1a2b3c4d. The agent can read the reason. Restore it on the Guests page until its text is deleted (30 days)."
        );
    }

    #[test]
    fn every_string_of_a_drop_page_is_cleaned_before_it_is_printed() {
        const JUNK: &str = "\u{1b}\u{7}\u{9b}";
        let mut d = dropv("d-1a2b3c4d", "rejected");
        d["decided"] = json!({"reason": format!("why{JUNK}"), "by": "x", "at": 1, "via": "api"});
        d["rejected_via_api"] = json!(true);
        d["grant_label"] = json!(format!("muse{JUNK}"));
        d["grant"] = json!(format!("aa11bb22{JUNK}"));
        let mut p = dropv(&format!("d-2a2b3c4d{JUNK}"), "promoted");
        p["promoted"] = json!({"kb": format!("notes{JUNK}"), "rel": format!("a.md{JUNK}")});
        p["grant_state"] = json!(format!("odd{JUNK}"));
        let mut q = dropv("d-3a2b3c4d", "pending");
        q["grant_state"] = json!(format!("odd{JUNK}"));
        let mut r = dropv("d-4a2b3c4d", &format!("future{JUNK}"));
        r["created"] = json!(null);
        let mut v = page(vec![d, p, q, r]);
        v["next_cursor"] = json!(format!("1:d-0a0b0c0d{JUNK}"));
        let out = render_drops(&v, "pending", "http://h", |c| c.to_string());
        for c in out.chars() {
            assert!(c == '\n' || !c.is_control(), "control {c:?} in {out:?}");
        }
        assert!(out.contains("reason: why"), "{out}");
        assert!(out.contains("promoted to notes/a.md"), "{out}");
    }
}

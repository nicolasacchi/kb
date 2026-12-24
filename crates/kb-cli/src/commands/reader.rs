//! `kb reader issue | list | set | revoke` - manage reader link tokens.
//!
//! OFFLINE by design, like `kb lint`: it reads `kb.toml` and edits the token
//! directory (`[reader] tokens_dir`, default `<state>/reader-tokens`) on this
//! host. There is no HTTP write endpoint for tokens: nothing a browser or an
//! API caller can reach can mint or revoke one. The daemon re-reads the
//! directory within a few seconds (a rename-replaced record is noticed even
//! when it is a bind-mounted directory shared with a container).
//!
//! The cleartext token is printed ONCE by `issue` and never stored: only its
//! SHA-256 is written. `list` never shows a secret. Exit 0 on success, 2 on
//! any usage or run error.

use super::{load_config_or_default, resolve_config_path};
use anyhow::{anyhow, bail, Result};
use kb_core::config::{KbConfig, ReaderSection};
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, GrantChange, TokenRecord};
use serde_json::json;
use std::path::PathBuf;

pub struct IssueArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub label: &'a str,
    pub kbs: &'a [String],
    pub expires: Option<&'a str>,
    pub tokens_dir: Option<&'a PathBuf>,
    pub json: bool,
    /// Grant the right to read and add comments.
    pub comments: bool,
    /// The user whose reading state the link shows and changes.
    pub reads_as: Option<&'a str>,
}

pub struct ListArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub tokens_dir: Option<&'a PathBuf>,
    pub json: bool,
}

pub struct SetArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub id: &'a str,
    /// `None` leaves the grant as it is.
    pub comments: Option<bool>,
    /// A username, or `off`; `None` leaves the grant as it is.
    pub reads_as: Option<&'a str>,
    pub tokens_dir: Option<&'a PathBuf>,
}

pub struct RevokeArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub id: &'a str,
    pub tokens_dir: Option<&'a PathBuf>,
}

fn fail(msg: &str) -> ! {
    eprintln!("kb reader: {msg}");
    std::process::exit(2);
}

/// Where the daemon records last-use (its state directory, not the token
/// directory). `None` when the state path cannot be derived; last-use is
/// informational, so `list` then shows "-".
pub(super) fn state_dir(cfg: &KbConfig) -> Option<PathBuf> {
    KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))
        .ok()
        .map(|p| p.state)
}

fn tokens_dir(cfg: &KbConfig, over: Option<&PathBuf>) -> Result<PathBuf> {
    if let Some(p) = over {
        return Ok(p.clone());
    }
    let configured = cfg.reader.tokens_dir.trim();
    if !configured.is_empty() {
        return Ok(PathBuf::from(configured));
    }
    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    Ok(paths.state.join("reader-tokens"))
}

/// `90d`, `12w`, or a bare number of days.
pub fn parse_expiry_days(s: &str) -> Result<u32> {
    let t = s.trim().to_ascii_lowercase();
    let (num, mult) = if let Some(n) = t.strip_suffix('d') {
        (n, 1u32)
    } else if let Some(n) = t.strip_suffix('w') {
        (n, 7u32)
    } else {
        (t.as_str(), 1u32)
    };
    let n: u32 = num
        .trim()
        .parse()
        .map_err(|_| anyhow!("`{s}` is not a duration like 90d, 12w or 90"))?;
    n.checked_mul(mult)
        .filter(|d| *d > 0)
        .ok_or_else(|| anyhow!("`{s}` is not a positive duration"))
}

fn load(config: Option<&PathBuf>) -> Result<KbConfig> {
    let path = resolve_config_path(config)?;
    load_config_or_default(&path)
}

pub fn issue(a: IssueArgs<'_>) -> Result<()> {
    if let Err(e) = issue_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn issue_inner(a: IssueArgs<'_>) -> Result<()> {
    let cfg = load(a.config)?;
    let r: &ReaderSection = &cfg.reader;
    let label = a.label.trim();
    if label.is_empty() || label.chars().any(char::is_control) || label.chars().count() > 64 {
        bail!("--label must be 1-64 printable characters (e.g. `ereader`)");
    }
    if a.kbs.is_empty() {
        bail!("--kb is required: name the corpora this token may read (e.g. --kb docs,notes)");
    }
    let mut kbs: Vec<String> = Vec::new();
    for kb in a.kbs.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
        if !cfg.kb.keys().any(|k| k.as_str() == kb) {
            bail!("`{kb}` is not a configured [kb.*] corpus");
        }
        if let Some(why) = cfg.reader_refusal(kb) {
            bail!("`{kb}` cannot be exposed by the reader: {why}");
        }
        if !r.corpora.iter().any(|c| c == kb) {
            bail!("`{kb}` is not in `[reader] corpora`, so this token could never read it; add it there first");
        }
        if !kbs.iter().any(|k| k == kb) {
            kbs.push(kb.to_string());
        }
    }
    // The grant has an effect only where the operator's config allows it.
    let comment_kbs: Vec<String> = kbs
        .iter()
        .filter(|k| r.comment_corpora.iter().any(|c| c == *k))
        .cloned()
        .collect();
    if a.comments && comment_kbs.is_empty() {
        bail!(no_effect(&kbs));
    }
    let reading_kbs = match a.reads_as {
        Some(user) => reading_corpora(&cfg, user, &kbs)?,
        None => Vec::new(),
    };
    let days = match a.expires {
        Some(s) => parse_expiry_days(s)?,
        None => r.default_expiry_days(),
    };
    if days > r.max_expiry_days() {
        bail!(
            "--expires {days}d is above the maximum of {}d (`[reader] max_expiry_days`, hard limit {})",
            r.max_expiry_days(),
            kb_core::config::READER_MAX_EXPIRY_DAYS
        );
    }
    let now = chrono::Utc::now().timestamp();
    let expires = now + i64::from(days) * 86_400;
    let dir = tokens_dir(&cfg, a.tokens_dir)?;
    // The guest token store is the other family's: one of its records in a
    // reader directory makes the daemon deny every reader link.
    {
        let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
        if kb_server::guest_runtime::same_dir(
            &dir,
            &kb_server::guest_runtime::guest_tokens_dir(&cfg, &paths),
        ) {
            bail!(
                "{} is the guest token directory; a reader link never shares a directory with guest keys (use a separate `[reader] tokens_dir`)",
                dir.display()
            );
        }
    }
    let (token, mut rec) =
        reader_tokens::issue(&reader_tokens::READER, label, kbs, now, expires, false)?;
    rec.comments = a.comments;
    rec.reads_as = a.reads_as.map(str::to_string);
    reader_tokens::write_record(&dir, &rec)?;

    let host = if r.hostname.trim().is_empty() {
        "<reader-host>"
    } else {
        r.hostname.trim()
    };
    let url = format!("https://{host}/r/{token}/");
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": rec.id,
                "label": rec.label,
                "kbs": rec.kbs,
                "comments": rec.comments,
                "reads_as": rec.reads_as,
                "expires": rec.expires,
                "token": token,
                "url": url,
            }))?
        );
    } else {
        println!(
            "Issued reader token {} ({}), valid {days} days.",
            rec.id, rec.label
        );
        println!("Corpora: {}", rec.kbs.join(", "));
        if rec.comments {
            println!(
                "Comments: can read and add comments in {}",
                comment_kbs.join(", ")
            );
        }
        if let Some(user) = &rec.reads_as {
            println!(
                "Reads as: {user}, shows and changes what {user} has read in {}",
                reading_kbs.join(", ")
            );
        }
        println!();
        println!("{url}");
        println!();
        println!("This link is shown ONCE and is not stored; only its hash is. Anyone holding");
        if rec.comments || rec.reads_as.is_some() {
            println!(
                "it can read the corpora above, and use the grants listed with them, until it"
            );
            println!("expires or is revoked (`kb reader");
        } else {
            println!("it can read the corpora above until it expires or is revoked (`kb reader");
        }
        println!(
            "revoke {}`). Open it over https only: a plain-http request would send the",
            rec.id
        );
        println!("token in cleartext and into the proxy's access log.");
        if !r.enabled {
            eprintln!(
                "note: `[reader] enabled` is false in this config, so the link will not work yet."
            );
        }
    }
    Ok(())
}

fn no_effect(kbs: &[String]) -> String {
    format!(
        "--comments would have no effect: none of {} is in `[reader] comment_corpora`",
        kbs.join(", ")
    )
}

/// The corpora of `kbs` in which reading as `user` has an effect. An error when
/// there are none, or when the operator has not listed the user.
fn reading_corpora(cfg: &KbConfig, user: &str, kbs: &[String]) -> Result<Vec<String>> {
    if !cfg.reader.reading_users.iter().any(|u| u == user) {
        bail!(
            "`{user}` is not in `[reader] reading_users`, so a link could never read as them; \
             add the name there first"
        );
    }
    let on: Vec<String> = kbs
        .iter()
        .filter(|k| {
            cfg.kb
                .iter()
                .any(|(name, s)| name.as_str() == k.as_str() && s.reading_progress_enabled())
        })
        .cloned()
        .collect();
    if on.is_empty() {
        bail!(
            "--reads-as would have no effect: none of {} records reading (`reading_progress`)",
            kbs.join(", ")
        );
    }
    Ok(on)
}

pub(super) fn state_of(rec: &TokenRecord, now: i64) -> &'static str {
    if rec.revoked {
        "revoked"
    } else if now >= rec.expires {
        "expired"
    } else {
        "live"
    }
}

pub(super) fn date(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "?".into())
}

pub fn list(a: ListArgs<'_>) -> Result<()> {
    if let Err(e) = list_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn list_inner(a: ListArgs<'_>) -> Result<()> {
    let cfg = load(a.config)?;
    let dir = tokens_dir(&cfg, a.tokens_dir)?;
    let mut recs = reader_tokens::read_all(&reader_tokens::READER, &dir)?;
    recs.sort_by(|x, y| y.created.cmp(&x.created).then_with(|| x.id.cmp(&y.id)));
    let now = chrono::Utc::now().timestamp();
    let last_used = state_dir(&cfg)
        .map(|d| reader_tokens::read_last_used(&reader_tokens::READER, &d))
        .unwrap_or_default();
    if a.json {
        let rows: Vec<_> = recs
            .iter()
            .map(|r| {
                json!({
                    "id": r.id,
                    "label": r.label,
                    "state": state_of(r, now),
                    "kbs": r.kbs,
                    "comments": r.comments,
                    "reads_as": r.reads_as,
                    "created": r.created,
                    "expires": r.expires,
                    "revoked_at": r.revoked_at,
                    "last_used": last_used.get(&r.id),
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if recs.is_empty() {
        println!("No reader tokens in {}.", dir.display());
        return Ok(());
    }
    println!(
        "{:<10} {:<16} {:<8} {:<11} {:<11} {:<9} {:<12} CORPORA",
        "ID", "LABEL", "STATE", "EXPIRES", "LAST USED", "COMMENTS", "READS AS"
    );
    for r in &recs {
        println!(
            "{:<10} {:<16} {:<8} {:<11} {:<11} {:<9} {:<12} {}",
            r.id,
            r.label.chars().take(16).collect::<String>(),
            state_of(r, now),
            date(r.expires),
            last_used
                .get(&r.id)
                .map_or_else(|| "-".to_string(), |t| date(*t)),
            if r.comments { "write" } else { "-" },
            r.reads_as.as_deref().unwrap_or("-"),
            r.kbs.join(",")
        );
    }
    println!();
    println!("LAST USED is written by the running daemon (at most once a minute) into its state");
    println!("directory; \"-\" means no request since that file was last reset.");
    Ok(())
}

pub fn set(a: SetArgs<'_>) -> Result<()> {
    if let Err(e) = set_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn set_inner(a: SetArgs<'_>) -> Result<()> {
    let cfg = load(a.config)?;
    let dir = tokens_dir(&cfg, a.tokens_dir)?;
    let id = a.id.trim();
    if id.is_empty() {
        bail!("give the token id shown by `kb reader list`");
    }
    let now = chrono::Utc::now().timestamp();
    let change = GrantChange {
        comments: a.comments,
        reads_as: a.reads_as.map(|u| (u != "off").then(|| u.to_string())),
    };
    let new_user = change.reads_as.as_ref().and_then(|u| u.as_deref());
    if a.comments == Some(true) || new_user.is_some() {
        // Look the record up first so the config checks name ITS corpora.
        let rec = reader_tokens::read_all(&reader_tokens::READER, &dir)?
            .into_iter()
            .filter(|r| r.id.starts_with(id))
            .collect::<Vec<_>>();
        if let [one] = rec.as_slice() {
            if a.comments == Some(true)
                && !one
                    .kbs
                    .iter()
                    .any(|k| cfg.reader.comment_corpora.iter().any(|c| c == k))
            {
                bail!(no_effect(&one.kbs));
            }
            if let Some(user) = new_user {
                reading_corpora(&cfg, user, &one.kbs)?;
            }
        }
    }
    let (rec, changed) = reader_tokens::set_grants(&reader_tokens::READER, &dir, id, &change, now)?;
    let already = if changed { "" } else { "already " };
    let mut state = Vec::new();
    if let Some(on) = a.comments {
        state.push(format!(
            "comments {already}{}",
            if on { "on" } else { "off" }
        ));
    }
    if a.reads_as.is_some() {
        let user = rec.reads_as.as_deref().unwrap_or("nobody");
        state.push(format!("{already}reads as {user}"));
    }
    let state = state.join(", ");
    if changed {
        println!(
            "Reader token {} ({}): {state}. The daemon applies it within about {} seconds.",
            rec.id,
            rec.label,
            reader_tokens::RECHECK.as_secs()
        );
    } else {
        println!("Reader token {} ({}): {state}.", rec.id, rec.label);
    }
    Ok(())
}

pub fn revoke(a: RevokeArgs<'_>) -> Result<()> {
    if let Err(e) = revoke_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn revoke_inner(a: RevokeArgs<'_>) -> Result<()> {
    let cfg = load(a.config)?;
    let dir = tokens_dir(&cfg, a.tokens_dir)?;
    let id = a.id.trim();
    if id.is_empty() {
        bail!("give the token id shown by `kb reader list`");
    }
    let rec = reader_tokens::revoke(
        &reader_tokens::READER,
        &dir,
        id,
        chrono::Utc::now().timestamp(),
    )?;
    println!(
        "Revoked reader token {} ({}). The daemon stops honouring it within about {} seconds.",
        rec.id,
        rec.label,
        reader_tokens::RECHECK.as_secs()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_parses_days_weeks_and_bare_numbers() {
        assert_eq!(parse_expiry_days("90d").unwrap(), 90);
        assert_eq!(parse_expiry_days("12w").unwrap(), 84);
        assert_eq!(parse_expiry_days("30").unwrap(), 30);
        assert_eq!(parse_expiry_days(" 7D ").unwrap(), 7);
        for bad in ["", "d", "0d", "-3d", "1.5d", "abc", "99999999999d"] {
            assert!(parse_expiry_days(bad).is_err(), "{bad}");
        }
    }
}

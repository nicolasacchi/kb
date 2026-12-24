//! `kb guest issue | list | revoke | connector` - manage guest tokens.
//!
//! OFFLINE by design, like `kb reader`: it reads `kb.toml` and edits the guest
//! token directory (`[guest] tokens_dir`, default `<state>/guest-tokens`, the
//! same resolution the daemon uses). No daemon route is called; the daemon
//! re-reads the directory within a few seconds.
//!
//! The cleartext token is printed ONCE by `issue`, apart from a setup block
//! that holds no secret, and is never stored: only its SHA-256 is written.
//! `list` and `connector` never show a secret. Exit 0 on success, 2 on any
//! usage or run error.
//!
//! The guest exposure floor has no waiver: `kb guest issue` asks
//! `KbConfig::guest_refusal`, which nothing in `[reader]` can loosen.

use super::reader::{date, parse_expiry_days, state_dir};
use super::{load_config_or_default, resolve_config_path};
use anyhow::{anyhow, bail, Result};
use kb_core::config::KbConfig;
use kb_core::paths::KbPaths;
use kb_core::reader_tokens::{self, GUEST};
use kb_server::guest_runtime::{
    guest_tokens_dir, hard_guest_problems, reader_tokens_dir, same_dir,
};
use kb_server::middleware::normalize_host_label;
use serde_json::json;
use std::path::PathBuf;

/// The line that separates the secret-free setup block from the token.
pub const KEY_WARNING: &str = "KEY (shown once, not stored): put it in the agent platform's secret field. Never paste it into a chat or a prompt. Anyone holding it can read the corpora above until it expires or is revoked.";

pub struct IssueArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub label: &'a str,
    pub kbs: &'a [String],
    pub drop: bool,
    pub sessions: bool,
    pub expires: Option<&'a str>,
    pub tokens_dir: Option<&'a PathBuf>,
    pub json: bool,
}

pub struct ListArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub tokens_dir: Option<&'a PathBuf>,
    pub json: bool,
}

pub struct RevokeArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub id: &'a str,
    pub tokens_dir: Option<&'a PathBuf>,
}

pub struct ConnectorArgs<'a> {
    pub config: Option<&'a PathBuf>,
    pub url: Option<&'a str>,
}

fn fail(msg: &str) -> ! {
    eprintln!("kb guest: {msg}");
    std::process::exit(2);
}

fn load(config: Option<&PathBuf>) -> Result<KbConfig> {
    let path = resolve_config_path(config)?;
    load_config_or_default(&path)
}

/// The directory the daemon reads (`guest_runtime::guest_tokens_dir`):
/// `[guest] tokens_dir`, else `<state>/guest-tokens`.
fn tokens_dir(cfg: &KbConfig, over: Option<&PathBuf>) -> Result<PathBuf> {
    if let Some(p) = over {
        return Ok(p.clone());
    }
    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    Ok(guest_tokens_dir(cfg, &paths))
}

/// A guest key is never written into (or read from) the reader's directory:
/// the daemon denies every reader link once that directory holds one record
/// of the other family. Compared as the daemon compares (`same_dir`).
fn refuse_reader_dir(cfg: &KbConfig, dir: &std::path::Path) -> Result<()> {
    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    if same_dir(dir, &reader_tokens_dir(cfg, &paths.state)) {
        bail!(
            "{} is the reader's token directory; a guest key never shares a directory with reader links (use a separate `[guest] tokens_dir`)",
            dir.display()
        );
    }
    Ok(())
}

/// The guest Host as the daemon normalises it, or `None` when the daemon
/// would not mount `[guest]` for that hostname (checked as if enabled).
fn usable_host(cfg: &KbConfig) -> Option<String> {
    let mut c = cfg.clone();
    c.guest.enabled = true;
    if hard_guest_problems(&c)
        .iter()
        .any(|p| p.starts_with("/guest/hostname"))
    {
        return None;
    }
    normalize_host_label(&cfg.guest.hostname)
}

/// What the daemon does with a record: `live` only when it would honour it.
fn state_of(rec: &reader_tokens::TokenRecord, now: i64) -> &'static str {
    if rec.revoked {
        "revoked"
    } else if now >= rec.expires {
        "expired"
    } else if !rec.is_live_in(&GUEST, now) {
        "not-yet-valid"
    } else {
        "live"
    }
}

pub fn issue(a: IssueArgs<'_>) -> Result<()> {
    if let Err(e) = issue_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn issue_inner(a: IssueArgs<'_>) -> Result<()> {
    let cfg = load(a.config)?;
    let g = &cfg.guest;
    let label = a.label.trim();
    if label.is_empty() || label.chars().any(char::is_control) || label.chars().count() > 64 {
        bail!("--label must be 1-64 printable characters (e.g. `muse`)");
    }
    if a.kbs.is_empty() {
        bail!("--kb is required: name the corpora this token may read (e.g. --kb docs,notes)");
    }
    let mut kbs: Vec<String> = Vec::new();
    for kb in a.kbs.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
        if !cfg.kb.keys().any(|k| k.as_str() == kb) {
            bail!("`{kb}` is not a configured [kb.*] corpus");
        }
        if let Some(why) = cfg.guest_refusal(kb) {
            bail!("`{kb}` cannot be exposed to guests: {why}");
        }
        if !g.corpora.iter().any(|c| c == kb) {
            bail!("`{kb}` is not in `[guest] corpora`, so this token could never read it; add it there first");
        }
        if !kbs.iter().any(|k| k == kb) {
            kbs.push(kb.to_string());
        }
    }
    if kbs.is_empty() {
        bail!("--kb is required: name the corpora this token may read (e.g. --kb docs,notes)");
    }
    if a.drop && !g.drops {
        bail!("--drop would have no effect: `[guest] drops` is false; set it to true first");
    }
    if a.sessions && g.session_roots_clean().is_empty() {
        bail!("--sessions would have no effect: `[guest] session_roots` lists no project; add one first");
    }
    let days = match a.expires {
        Some(s) => parse_expiry_days(s)?,
        None => g.default_expiry_days(),
    };
    if days > g.max_expiry_days() {
        bail!(
            "--expires {days}d is above the maximum of {}d (`[guest] max_expiry_days`, hard limit {})",
            g.max_expiry_days(),
            kb_core::config::GUEST_MAX_EXPIRY_DAYS
        );
    }
    let now = chrono::Utc::now().timestamp();
    let expires = now + i64::from(days) * 86_400;
    let dir = tokens_dir(&cfg, a.tokens_dir)?;
    refuse_reader_dir(&cfg, &dir)?;
    // A foreign or damaged record here would make the daemon deny every key.
    reader_tokens::read_all(&GUEST, &dir).map_err(|e| {
        anyhow!(
            "{} holds a record the daemon would refuse, so a new key would be dead on arrival: {e}",
            dir.display()
        )
    })?;
    let (token, rec) =
        reader_tokens::issue_with_sessions(&GUEST, label, kbs, now, expires, a.drop, a.sessions)?;
    reader_tokens::write_record(&dir, &rec)?;

    let host = usable_host(&cfg).unwrap_or_else(|| "<guest-host>".to_string());
    let base_url = format!("https://{host}/g/v1/");
    let revoke_cmd = match a.tokens_dir {
        Some(d) => format!("kb guest revoke {} --tokens-dir {}", rec.id, d.display()),
        None => format!("kb guest revoke {}", rec.id),
    };
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "id": rec.id,
                "label": rec.label,
                "kbs": rec.kbs,
                "drop": rec.drop,
                "sessions": rec.sessions,
                "expires": rec.expires,
                "base_url": base_url,
                "token": token,
            }))?
        );
    } else {
        println!("Guest grant {} ({}), valid {days} days.", rec.id, rec.label);
        println!("Base URL: {base_url}");
        println!("Corpora: {}", rec.kbs.join(", "));
        println!("Drops: {}", if rec.drop { "yes" } else { "no" });
        if rec.sessions {
            println!(
                "Sessions: {} (read the conversation)",
                g.session_projects().join(", ")
            );
        } else {
            println!("Sessions: no");
        }
        println!("Expires: {}", date(rec.expires));
        println!(
            "Daily limits: {} documents, {} bytes read; {} requests a minute",
            g.docs_per_day, g.bytes_per_day, g.rate_per_minute
        );
        if rec.drop {
            println!(
                "Drops: at most {} a day, {} pending, {} bytes each",
                g.drops_per_day, g.max_pending_drops, g.max_drop_bytes
            );
        }
        println!("Send the key as `Authorization: Bearer <key>`.");
        println!("Revoke: {revoke_cmd}");
        println!();
        println!("{KEY_WARNING}");
        println!("{token}");
    }
    if !g.enabled {
        eprintln!("note: `[guest] enabled` is false in this config, so the key will not work yet.");
    }
    if g.hostname.trim().is_empty() {
        eprintln!("note: `[guest] hostname` is empty, so the base URL shows <guest-host>.");
    } else if usable_host(&cfg).is_none() {
        eprintln!("note: `[guest] hostname` is unusable, so the base URL shows <guest-host>.");
    }
    if dir.is_relative() {
        let abs = std::env::current_dir().map_or_else(|_| dir.clone(), |c| c.join(&dir));
        eprintln!(
            "note: the token directory is relative; this run used {}. The daemon resolves it against its own working directory, so use an absolute path.",
            abs.display()
        );
    }
    // The daemon's own list of hard problems, checked as if `[guest]` were on.
    let mut on = cfg.clone();
    on.guest.enabled = true;
    let problems = hard_guest_problems(&on);
    if !problems.is_empty() {
        eprintln!("note: the guest surface will not start until these `[guest]` problems are fixed, so this key gets 404 on every call:");
        for p in problems {
            eprintln!("  - {p}");
        }
    }
    Ok(())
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
    // A missing directory is an empty list; one that cannot be read is an error.
    let mut recs = reader_tokens::read_all(&GUEST, &dir)?;
    recs.sort_by(|x, y| y.created.cmp(&x.created).then_with(|| x.id.cmp(&y.id)));
    let now = chrono::Utc::now().timestamp();
    let last_used = state_dir(&cfg)
        .map(|d| reader_tokens::read_last_used(&GUEST, &d))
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
                    "drop": r.drop,
                    "sessions": r.sessions,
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
        println!("No guest tokens in {}.", dir.display());
        return Ok(());
    }
    println!(
        "{:<10} {:<16} {:<8} {:<11} {:<11} {:<5} {:<8} CORPORA",
        "ID", "LABEL", "STATE", "EXPIRES", "LAST USED", "DROP", "SESSIONS"
    );
    for r in &recs {
        println!(
            "{:<10} {:<16} {:<8} {:<11} {:<11} {:<5} {:<8} {}",
            r.id,
            r.label.chars().take(16).collect::<String>(),
            state_of(r, now),
            date(r.expires),
            last_used
                .get(&r.id)
                .map_or_else(|| "-".to_string(), |t| date(*t)),
            if r.drop { "yes" } else { "-" },
            if r.sessions { "yes" } else { "-" },
            r.kbs.join(",")
        );
    }
    println!();
    println!("LAST USED is written by the running daemon (at most once a minute) into its state");
    println!("directory; \"-\" means no request since that file was last reset.");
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
        bail!("give the token id shown by `kb guest list`");
    }
    let rec = reader_tokens::revoke(&GUEST, &dir, id, chrono::Utc::now().timestamp())?;
    println!(
        "Revoked guest token {} ({}). The daemon stops honouring it within about {} seconds, and calls already waiting are stopped too.",
        rec.id,
        rec.label,
        reader_tokens::RECHECK.as_secs()
    );
    println!("What the guest already read has left this machine; revoking cannot take it back.");
    Ok(())
}

pub fn connector(a: ConnectorArgs<'_>) -> Result<()> {
    if let Err(e) = connector_inner(a) {
        fail(&format!("{e:#}"));
    }
    Ok(())
}

fn connector_inner(a: ConnectorArgs<'_>) -> Result<()> {
    let base = match a.url.map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => u.to_string(),
        None => {
            let cfg = load(a.config)?;
            if cfg.guest.hostname.trim().is_empty() {
                bail!("no base URL: pass --url https://<host> or set `[guest] hostname`");
            }
            let Some(host) = usable_host(&cfg) else {
                bail!(
                    "`[guest] hostname` = `{}` is unusable (a bare host label like guest.example.com); fix it or pass --url https://<host>",
                    cfg.guest.hostname.trim()
                );
            };
            format!("https://{host}")
        }
    };
    let from_flag = a.url.map(str::trim).is_some_and(|u| !u.is_empty());
    let text = kb_core::guest::render::connector_markdown(&base).map_err(|e| {
        if from_flag {
            anyhow!("--url `{base}`: {e}")
        } else {
            anyhow!("`[guest] hostname` gives the base URL `{base}`: {e}")
        }
    })?;
    print!("{text}");
    Ok(())
}

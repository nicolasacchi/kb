//! `kb sessions export` / `kb sessions rehydrate` — Session Portability (SP1).
//!
//! Round-trips a captured Claude Code session out of a kb sessions corpus into
//! a portable `<sid>.kbsession.zip` (`kb-session-bundle/1`), and back onto a
//! DIFFERENT machine so `claude -r <id>` resumes it. Both verbs are
//! filesystem-only + offline (no daemon, no sqlite): the raw JSONL lives in the
//! capture `<pre>` on disk, and the manifest is derived deterministically from
//! [`kb_core::sessions::parse_session_activity`].
//!
//! Symmetric with `kb import claude-history`: `import` reads
//! `~/.claude/projects` and writes captures into `KB_SESSIONS_DIR`; `export`
//! reads captures from `KB_SESSIONS_DIR` (the durable kb copy) and writes a
//! bundle; `rehydrate` writes the transcript back under `~/.claude/projects`.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};

use kb_core::session_bundle::{
    assemble_bundle, claude_project_slug, earliest_event_ts, first_transcript_field,
    BundleManifest, BundleOrigin, MANIFEST_ENTRY, TRANSCRIPT_ENTRY,
};
use kb_core::session_scrub::{ScrubOptions, ScrubReport};
use kb_core::sessions::recover_jsonl_from_capture;
use kb_core::sessions::HARNESS_DEFAULT;
use kb_core::timeparse::parse_compact_utc;

use super::import::{expand_tilde, legacy_lossy_sid, meta_session, sanitize_sid};
use super::sessions::append_chain_body;
use super::sessions_capture::{embedded_session_id, head_session_id};

/// The harness-aware resume hint. The table lives in one place:
/// [`kb_core::sessions::resume_command`] (AH3).
pub(crate) fn resume_hint(harness: &str, session_id: &str, cwd: Option<&str>) -> String {
    kb_core::sessions::resume_command(harness, session_id, cwd)
}

/// Detect the harness a transcript came from: the SAME rung-1 rule
/// `parse_session_activity`/`sessions::view::ViewCarry` use (first
/// `adapter-meta` line's `harness` field), falling back honestly to
/// [`HARNESS_DEFAULT`]. `first_transcript_field` already scans every line for
/// a top-level `harness` key — only an adapter-meta line ever carries one.
pub(crate) fn detect_harness(jsonl: &str) -> String {
    first_transcript_field(jsonl, "harness").unwrap_or_else(|| HARNESS_DEFAULT.to_string())
}

// --- export ------------------------------------------------------------------

/// `kb sessions export <id> [--from DIR] [--out FILE] [--scrub …]` — bundle the
/// newest capture of `session_id` into a portable `.kbsession.zip`. `scrub`
/// opts in to the SP2 redaction layers (cross-account); `yes` skips the
/// interactive consent gate (required for non-interactive/`--json` scrubbing).
pub async fn export(
    session_id: &str,
    from: Option<PathBuf>,
    out: Option<PathBuf>,
    scrub: ScrubOptions,
    yes: bool,
    json: bool,
) -> Result<()> {
    let from_dir = resolve_from(from)?;
    let hit = find_newest_capture(&from_dir, session_id)?.ok_or_else(|| {
        anyhow!(
            "no capture for session {session_id} under {} — is it the right \
             sessions corpus (--from / KB_SESSIONS_DIR)?",
            from_dir.display()
        )
    })?;

    let html = std::fs::read_to_string(&hit.path)
        .with_context(|| format!("read capture {}", hit.path.display()))?;
    let jsonl = recover_jsonl_from_capture(&html)
        .ok_or_else(|| anyhow!("capture {} has no <pre> transcript", hit.path.display()))?;

    // Canonical id + start + cc-version via the SHARED kb-core derivation (the
    // daemon route uses the same helpers, so bundles stay byte-compatible). The
    // transcript's own `sessionId` (ground truth) wins over the caller's arg
    // (invariant #11 — the full id must survive for `claude -r` + the link).
    let canonical_id =
        first_transcript_field(&jsonl, "sessionId").unwrap_or_else(|| session_id.to_string());
    let cc_version = first_transcript_field(&jsonl, "version");
    // W4/R13/O4 — the harness this transcript came from (rung-1 adapter-meta
    // read), so the printed resume hint below is honest.
    let harness = detect_harness(&jsonl);
    let cwd_for_hint = first_transcript_field(&jsonl, "cwd");
    // True session start = earliest event ts; the filename stamp (Stop time,
    // ≈ the END) is only the fallback when no event carries a ts.
    let started_at = earliest_event_ts(&jsonl).unwrap_or(hit.started_at);
    // Git provenance from a cwd the session ran in (best-effort — `None` when
    // the repo is gone on this box). SP2 stamps the manifest so rehydrate warns.
    let (git_remote, git_head_sha) = collect_git(cwd_for_hint.as_deref()).await;

    let origin = BundleOrigin {
        kb: None,
        source_relative: Some(hit.filename.clone()),
        exporter_version: Some(env!("CARGO_PKG_VERSION").to_string()),
    };
    // Shared assembly (kb-core) — the SAME path the daemon export route uses, so
    // a CLI bundle and a `kb sessions pull` bundle are byte-compatible. Pure +
    // deterministic: it parses, shapes the manifest, and scrubs.
    let assembled = assemble_bundle(
        &jsonl,
        canonical_id.clone(),
        Some(started_at),
        cc_version,
        origin,
        git_remote,
        git_head_sha,
        &scrub,
    );
    // Consent gate (cross-account): preview + confirm before writing anything.
    if assembled.report.total > 0 {
        if !json {
            print_scrub_preview(&assembled.report, &scrub);
        }
        if !confirm_scrub(yes, json)? {
            bail!("aborted — bundle not written");
        }
    }
    let manifest = assembled.manifest;
    let zip_bytes = build_bundle_zip(&assembled.manifest_json, &assembled.transcript)?;
    let out_path = out
        .map(expand_tilde)
        .unwrap_or_else(|| PathBuf::from(format!("{}.kbsession.zip", sanitize_sid(&canonical_id))));
    kb_core::fsx::write_private(&out_path, &zip_bytes)
        .with_context(|| format!("write bundle {}", out_path.display()))?;

    let resume_command = resume_hint(&harness, &canonical_id, cwd_for_hint.as_deref());
    if json {
        let summary = serde_json::json!({
            "session_id": canonical_id,
            "bundle": out_path.display().to_string(),
            "bytes": zip_bytes.len(),
            "source": hit.path.display().to_string(),
            "cwd": manifest.cwd.clone(),
            "harness": harness,
            "scrubbed": manifest.scrubbed,
            "redactions_applied": manifest.redactions_applied,
            "resume_command": resume_command,
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!("Exported session {canonical_id}");
        println!(
            "  bundle:  {} ({} bytes)",
            out_path.display(),
            zip_bytes.len()
        );
        if let Some(cwd) = &manifest.cwd {
            println!("  cwd:     {cwd}");
        }
        if harness != "claude" {
            println!("  harness: {harness}");
        }
        if manifest.scrubbed {
            println!("  scrubbed: {} redaction(s)", manifest.redactions_applied);
        }
        println!("  source:  {}", hit.path.display());
        println!();
        if harness == "claude" {
            println!("On the target machine (from the project's working dir):");
            println!("  kb sessions rehydrate {}", out_path.display());
        } else {
            println!(
                "This is a {harness} capture — `kb sessions rehydrate` places it under \
                 ~/.claude/projects, which only `claude -r` reads. Resume it directly instead:"
            );
            println!("  {resume_command}");
        }
    }
    Ok(())
}

/// Git provenance for the session's modal cwd, if it's a repo on this box:
/// `(origin remote url, HEAD sha)`. Best-effort — any miss → `None`.
async fn collect_git(cwd: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(cwd) = cwd.filter(|c| !c.is_empty()) else {
        return (None, None);
    };
    let Some(root) = kb_core::vcs::find_git_root(Path::new(cwd)) else {
        return (None, None);
    };
    let remote = kb_core::vcs::git_remote_url(&root, "origin").await;
    let head = kb_core::vcs::git_head(&root).await.map(|(_, sha)| sha);
    (remote, head)
}

/// Print a redaction preview to stderr (kept off stdout so `--json` stays clean
/// and the preview shows even when piping the bundle path).
fn print_scrub_preview(report: &ScrubReport, scrub: &ScrubOptions) {
    let mut layers = Vec::new();
    if scrub.secrets {
        layers.push("secrets");
    }
    if scrub.paths {
        layers.push("paths");
    }
    if scrub.entropy {
        layers.push("entropy");
    }
    eprintln!(
        "Redaction preview — {} redaction(s) across layers [{}]:",
        report.total,
        layers.join(", ")
    );
    for (kind, n) in &report.by_kind {
        eprintln!("  {n:>4}  {kind}");
    }
}

/// The cross-account consent gate. `yes` bypasses it; otherwise an interactive
/// TTY is prompted. Non-interactive or `--json` runs MUST pass `--yes` (they
/// can't prompt, and silently writing secrets would be worse).
fn confirm_scrub(yes: bool, json: bool) -> Result<bool> {
    use std::io::{IsTerminal, Write};
    if yes {
        return Ok(true);
    }
    if json || !std::io::stdin().is_terminal() {
        bail!(
            "a redacted (--scrub) bundle needs confirmation, but this run can't \
             prompt (non-interactive / --json) — review the preview above, then \
             re-run with --yes"
        );
    }
    eprint!("Write this redacted bundle? [y/N] ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes"))
}

/// Resolve the sessions corpus dir to read captures from: `--from` wins, else
/// `KB_SESSIONS_DIR` (the same env `kb-capture.sh` + `kb import --into` use).
pub(crate) fn resolve_from(from: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = from {
        return Ok(expand_tilde(p));
    }
    match std::env::var_os("KB_SESSIONS_DIR") {
        Some(v) if !v.is_empty() => Ok(expand_tilde(PathBuf::from(v))),
        _ => bail!(
            "no sessions corpus: pass --from <DIR> or set KB_SESSIONS_DIR (the \
             dir kb-capture.sh / `kb import claude-history` write captures into)"
        ),
    }
}

/// One capture file, known from its name alone.
#[derive(Debug, Clone)]
pub(crate) struct CaptureHit {
    pub(crate) path: PathBuf,
    pub(crate) filename: String,
    /// The session key in the name ([`sanitize_sid`] of the id, or one of the
    /// older forms).
    key: String,
    /// The 16-char `YYYYMMDDTHHMMSSZ` filename stamp (chronological string key).
    ts: String,
    /// `ts` as unix seconds (the manifest's `started_at`).
    pub(crate) started_at: i64,
}

/// A session's transcript as kb captured it, every part joined.
pub(crate) struct CaptureTranscript {
    pub(crate) jsonl: String,
    /// The harness, as something other than the transcript names it.
    pub(crate) known_harness: Option<String>,
    /// Where it came from, for the reader.
    pub(crate) source: String,
    pub(crate) notes: Vec<String>,
}

/// How many files a search by content may look into. Every capture kb writes
/// has the session id in its name, so this only serves a file somebody
/// renamed; without a bound it would read the whole corpus.
const CONTENT_SCAN_MAX: usize = 200;

/// Highest part number a chain is searched for.
const CHAIN_PARTS_MAX: u32 = 999;

/// The session a part id belongs to: `<id>-p07` is part 7 of `<id>`. Any
/// other id is its own.
pub(crate) fn whole_session_id(id: &str) -> &str {
    match id.rsplit_once("-p") {
        Some((whole, n))
            if !whole.is_empty() && n.len() >= 2 && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            whole
        }
        _ => id,
    }
}

/// The parts of a long session joined into one transcript, exactly as `kb
/// sessions recover --chain` joins them, holding one part at a time.
#[derive(Default)]
pub(crate) struct JoinedTranscript {
    text: String,
    parts: usize,
}

impl JoinedTranscript {
    pub(crate) fn push(&mut self, body: String) {
        if self.parts == 0 {
            self.text = body;
        } else {
            if !self.text.is_empty() && !self.text.ends_with('\n') {
                self.text.push('\n');
            }
            append_chain_body(&mut self.text, &body, true);
        }
        self.parts += 1;
    }

    pub(crate) fn into_text(self) -> String {
        self.text
    }
}

/// The id a capture's transcript carries. The head of the file nearly always
/// tells; the whole file is read only when it does not.
fn embedded_id(path: &Path) -> Option<String> {
    head_session_id(path).or_else(|| embedded_session_id(&std::fs::read_to_string(path).ok()?))
}

/// Is `path` a capture of `session_id`? The transcript decides; the
/// `kb-session` tag only speaks for one that carries no id.
fn holds_session(path: &Path, session_id: &str) -> bool {
    match embedded_id(path) {
        Some(found) => found == session_id,
        None => std::fs::read_to_string(path)
            .is_ok_and(|html| meta_session(&html).is_some_and(|m| m == session_id)),
    }
}

/// The first of `files` (newest first) named after `session_id`. Only files
/// whose name fits are opened, to rule out another session's: before the hashed
/// keys two ids could share one name.
fn newest_named<'a>(
    mut files: impl Iterator<Item = &'a CaptureHit>,
    session_id: &str,
) -> Option<&'a CaptureHit> {
    let key = sanitize_sid(session_id);
    // Older names: the id with every odd character made a dash, and the same
    // cut at 24 characters by an early capture hook.
    let lossy = legacy_lossy_sid(session_id);
    let cut: String = lossy.chars().take(24).collect();
    files.find(|f| {
        // One more early hook left a dash behind the id.
        let named = |want: &str| f.key == want || f.key.strip_suffix('-') == Some(want);
        if named(&key) {
            embedded_id(&f.path).is_none_or(|id| id == session_id)
        } else {
            (named(&lossy) || named(&cut)) && holds_session(&f.path, session_id)
        }
    })
}

/// The transcript of one capture file and the harness its envelope names.
fn read_capture_file(path: &Path) -> Result<(String, Option<String>)> {
    let html = std::fs::read_to_string(path)
        .map_err(|e| anyhow!("the capture {} cannot be read: {e}", path.display()))?;
    let jsonl = recover_jsonl_from_capture(&html)
        .ok_or_else(|| anyhow!("the capture {} holds no transcript", path.display()))?;
    Ok((jsonl, kb_core::sessions::meta_harness(&html)))
}

/// Does the transcript open with the header of a continuation part of `whole`?
fn is_part_of(jsonl: &str, whole: &str) -> bool {
    jsonl
        .lines()
        .next()
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .is_some_and(|v| v["type"] == "adapter-meta" && v["segmentOf"].as_str() == Some(whole))
}

/// The capture files under one sessions dir, newest first. Listing them opens
/// none.
pub(crate) struct CaptureCorpus {
    files: Vec<CaptureHit>,
}

impl CaptureCorpus {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        if !dir.is_dir() {
            bail!("sessions dir {} does not exist", dir.display());
        }
        let mut files: Vec<CaptureHit> = walkdir::WalkDir::new(dir)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter_map(|e| {
                let filename = e.file_name().to_str()?.to_string();
                let (ts, key) = parse_capture_filename(&filename)?;
                Some(CaptureHit {
                    path: e.into_path(),
                    filename,
                    key,
                    started_at: parse_compact_utc(&ts).unwrap_or(0),
                    ts,
                })
            })
            .collect();
        files.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| a.path.cmp(&b.path)));
        Ok(Self { files })
    }

    fn newest_by_name(&self, session_id: &str) -> Option<&CaptureHit> {
        newest_named(self.files.iter(), session_id)
    }

    fn newest_by_content(&self, session_id: &str) -> Option<&CaptureHit> {
        self.files
            .iter()
            .take(CONTENT_SCAN_MAX)
            .find(|f| holds_session(&f.path, session_id))
    }

    /// The whole session `session_id` belongs to (its own id, or the id of one
    /// of its parts), or `None` when the corpus has no capture of it.
    pub(crate) fn read_session(&self, session_id: &str) -> Result<Option<CaptureTranscript>> {
        let whole = whole_session_id(session_id);
        if whole != session_id {
            if let Some(hit) = self.newest_by_name(session_id) {
                let (jsonl, known_harness) = read_capture_file(&hit.path)?;
                if !is_part_of(&jsonl, whole) {
                    // A session whose own id happens to end like a part's.
                    return Ok(Some(CaptureTranscript {
                        jsonl,
                        known_harness,
                        source: hit.path.to_string_lossy().into_owned(),
                        notes: Vec::new(),
                    }));
                }
            }
        }

        let mut joined = JoinedTranscript::default();
        let mut known_harness: Option<String> = None;
        let mut source: Option<&CaptureHit> = None;
        let mut have: Vec<u32> = Vec::new();
        if let Some(first) = self.newest_by_name(whole) {
            let (jsonl, tag) = read_capture_file(&first.path)?;
            joined.push(jsonl);
            known_harness = tag;
            source = Some(first);
            have.push(1);
        }
        // Every key of a part starts like the key of the whole, so the search
        // for each number only has to look at these.
        let stem: String = legacy_lossy_sid(whole).chars().take(48).collect();
        let near: Vec<&CaptureHit> = self
            .files
            .iter()
            .filter(|f| f.key.len() > stem.len() && f.key.starts_with(&stem))
            .collect();
        if !near.is_empty() {
            for k in 2..=CHAIN_PARTS_MAX {
                let part = format!("{whole}-p{k:02}");
                let key = sanitize_sid(&part);
                let named = near.iter().copied().filter(|f| f.key == key);
                let Some(hit) = newest_named(named, &part) else {
                    continue;
                };
                let (jsonl, tag) = read_capture_file(&hit.path)?;
                if !is_part_of(&jsonl, whole) {
                    continue;
                }
                joined.push(jsonl);
                known_harness = known_harness.or(tag);
                source = Some(hit);
                have.push(k);
            }
        }
        if source.is_none() {
            if let Some(hit) = self.newest_by_content(whole) {
                let (jsonl, tag) = read_capture_file(&hit.path)?;
                joined.push(jsonl);
                known_harness = tag;
                source = Some(hit);
                have.push(1);
            }
        }
        let Some(source) = source else {
            return Ok(None);
        };
        let missing: Vec<String> = (1..have.last().copied().unwrap_or(1))
            .filter(|k| !have.contains(k))
            .map(|k| k.to_string())
            .collect();
        let notes = if missing.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "kb has no capture of part {} of this session",
                missing.join(", ")
            )]
        };
        Ok(Some(CaptureTranscript {
            jsonl: joined.into_text(),
            known_harness,
            source: source.path.to_string_lossy().into_owned(),
            notes,
        }))
    }
}

/// The NEWEST capture of `session_id` in `dir` (invariant #11: a session
/// accrues one capture per Stop; the latest is the transcript superset). The
/// file name decides, and only when no name fits are the newest
/// [`CONTENT_SCAN_MAX`] files looked into. "Newest" = the greatest filename
/// timestamp.
pub(crate) fn find_newest_capture(dir: &Path, session_id: &str) -> Result<Option<CaptureHit>> {
    let corpus = CaptureCorpus::open(dir)?;
    Ok(corpus
        .newest_by_name(session_id)
        .or_else(|| corpus.newest_by_content(session_id))
        .cloned())
}

/// `session-<YYYYMMDDTHHMMSSZ>-<sid>.html` → `(ts, sid)`. Mirrors
/// `import::filename_sid` but keeps the timestamp for newest-selection.
fn parse_capture_filename(fname: &str) -> Option<(String, String)> {
    let stem = fname.strip_suffix(".html")?;
    let rest = stem.strip_prefix("session-")?;
    let (ts, sid) = rest.split_once('-')?;
    if ts.len() == 16 && ts.ends_with('Z') && !sid.is_empty() {
        Some((ts.to_string(), sid.to_string()))
    } else {
        None
    }
}

// --- rehydrate ---------------------------------------------------------------

/// `kb sessions rehydrate <bundle> [--cwd DIR]` — place the bundle's transcript
/// under `~/.claude/projects/<slug>/` so `claude -r <id>` finds it.
pub async fn rehydrate(
    bundle: &Path,
    cwd: Option<PathBuf>,
    dry_run: bool,
    force: bool,
    json: bool,
) -> Result<()> {
    let bundle = expand_tilde(bundle.to_path_buf());
    let bytes =
        std::fs::read(&bundle).with_context(|| format!("read bundle {}", bundle.display()))?;
    let (manifest, jsonl) = read_bundle_zip(&bytes)?;
    let session_id = manifest.session_id.clone();
    // W4/R13/O4 — the harness this bundle's transcript came from (the
    // manifest itself carries no harness field — SP1 predates it — so this
    // reads the SAME rung-1 adapter-meta line the transcript itself carries).
    let jsonl_text = String::from_utf8_lossy(&jsonl);
    let harness = detect_harness(&jsonl_text);

    // Target working dir: absolute + symlink-resolved when it exists, so the
    // derived slug matches what `claude` computes from `process.cwd()`.
    let target = match cwd {
        Some(p) => expand_tilde(p),
        None => std::env::current_dir().context("resolve current working directory")?,
    };
    let target_abs = target.canonicalize().unwrap_or(target);
    let target_str = target_abs
        .to_str()
        .ok_or_else(|| anyhow!("target cwd is not valid UTF-8: {}", target_abs.display()))?;

    let base = claude_projects_base()?;
    let outcome = place_transcript(&base, target_str, &session_id, &jsonl, force, dry_run)?;
    let dest = outcome.dest().to_path_buf();
    let resume_cmd = resume_hint(&harness, &session_id, Some(target_str));

    // Warn-only git-state check (invariant #10 — git state is DETECTED, never
    // ground truth; a different clone legitimately differs, so we never block).
    // Skip on dry-run (nothing was placed).
    let git_warnings = if matches!(outcome, PlaceOutcome::DryRun(_)) {
        Vec::new()
    } else {
        git_state_warnings(&manifest, &target_abs).await
    };

    if json {
        let summary = serde_json::json!({
            "session_id": session_id,
            "action": outcome.action_str(),
            "dest": dest.display().to_string(),
            "target_cwd": target_abs.display().to_string(),
            "slug": claude_project_slug(target_str),
            "harness": harness,
            "scrubbed": manifest.scrubbed,
            "git_warnings": git_warnings,
            "resume_command": resume_cmd,
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }

    match &outcome {
        PlaceOutcome::DryRun(_) => {
            println!("[dry-run] would place transcript at {}", dest.display());
            println!(
                "  then resume with `{resume_cmd}` from {}",
                target_abs.display()
            );
        }
        PlaceOutcome::SkippedExisting(_) => {
            println!(
                "Already present: {} — pass --force to overwrite.",
                dest.display()
            );
            for w in &git_warnings {
                println!("  ⚠ {w}");
            }
            println!("  resume: cd {} && {resume_cmd}", target_abs.display());
        }
        PlaceOutcome::Written(_) => {
            println!("Rehydrated session {session_id}");
            println!("  transcript: {}", dest.display());
            if harness != "claude" {
                println!(
                    "  note: this is a {harness} capture placed under ~/.claude/projects for \
                     reference — `claude -r` won't understand it; use the resume command below."
                );
            }
            if let Some(branch) = &manifest.git_branch {
                println!("  origin branch: {branch}");
            }
            if manifest.scrubbed {
                println!(
                    "  note: this bundle was redacted ({} redactions) — resumed \
                     context may reference masked values.",
                    manifest.redactions_applied
                );
            }
            for w in &git_warnings {
                println!("  ⚠ {w}");
            }
            println!();
            println!("Resume it:");
            println!("  cd {} && {resume_cmd}", target_abs.display());
        }
    }
    Ok(())
}

/// Advisory git-state diffs between the bundle's origin repo and the target cwd
/// (empty when the target isn't a repo, or matches, or git is unavailable).
/// NEVER an error — a mismatch is surfaced, resume proceeds regardless.
async fn git_state_warnings(manifest: &BundleManifest, target_cwd: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Some(root) = kb_core::vcs::find_git_root(target_cwd) else {
        return out;
    };
    if let Some(exp) = &manifest.git_remote {
        if let Some(actual) = kb_core::vcs::git_remote_url(&root, "origin").await {
            if &actual != exp {
                out.push(format!("origin differs — bundle {exp} · here {actual}"));
            }
        }
    }
    if let Some((branch, sha)) = kb_core::vcs::git_head(&root).await {
        if let Some(exp_branch) = &manifest.git_branch {
            if &branch != exp_branch {
                out.push(format!(
                    "branch differs — bundle {exp_branch} · here {branch}"
                ));
            }
        }
        if let Some(exp_sha) = &manifest.git_head_sha {
            // Short-prefix tolerant (either side may be abbreviated).
            if !sha.starts_with(exp_sha) && !exp_sha.starts_with(&sha) {
                out.push(format!(
                    "HEAD differs — bundle {}… · here {}… (resumed context may be stale)",
                    short_sha(exp_sha),
                    short_sha(&sha)
                ));
            }
        }
    }
    out
}

fn short_sha(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

// --- pull (direct daemon transport) ------------------------------------------

/// `kb sessions pull <id> --from <remote>` — download a session bundle from a
/// REMOTE kb daemon over its authenticated API, then (optionally) rehydrate it
/// here. The remote forces the scrub floor on a non-loopback bind (invariant
/// #4), so a public daemon never streams unredacted transcripts.
#[allow(clippy::too_many_arguments)]
pub async fn pull(
    session_id: &str,
    from: &str,
    out: Option<PathBuf>,
    rehydrate_after: bool,
    cwd: Option<PathBuf>,
    force: bool,
    bearer: Option<&str>,
    json: bool,
) -> Result<()> {
    let base = from.trim_end_matches('/');
    let client = crate::http::client_with_timeout_and_bearer(300, bearer)?;
    let url = format!(
        "{base}/api/sessions/{}/export",
        crate::http::encode_path_segment(session_id)
    );
    let bytes = fetch_bundle_bytes(&client, &url).await?;

    let out_path = out
        .map(expand_tilde)
        .unwrap_or_else(|| PathBuf::from(format!("{}.kbsession.zip", sanitize_sid(session_id))));
    kb_core::fsx::write_private(&out_path, &bytes)
        .with_context(|| format!("write bundle {}", out_path.display()))?;

    if rehydrate_after {
        // Hand the freshly-downloaded bundle to the same placement path as a
        // local `kb sessions rehydrate`.
        return rehydrate(&out_path, cwd, false, force, json).await;
    }

    if json {
        let summary = serde_json::json!({
            "session_id": session_id,
            "from": base,
            "bundle": out_path.display().to_string(),
            "bytes": bytes.len(),
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!("Pulled session {session_id} from {base}");
        println!("  bundle: {} ({} bytes)", out_path.display(), bytes.len());
        println!();
        println!("Rehydrate it here (from the project's working dir):");
        println!("  kb sessions rehydrate {}", out_path.display());
    }
    Ok(())
}

/// GET a bundle's raw bytes, surfacing the remote's problem+json `detail` on a
/// non-2xx (mirrors `commands::download::fetch_bytes`).
async fn fetch_bundle_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("detail").and_then(|d| d.as_str()).map(str::to_string))
            .unwrap_or_else(|| body.chars().take(300).collect());
        bail!("remote daemon returned {status}: {detail}");
    }
    Ok(resp.bytes().await?.to_vec())
}

/// The base dir Claude Code stores transcripts under: `$CLAUDE_CONFIG_DIR/
/// projects` (when set) else `~/.claude/projects`.
pub(crate) fn claude_projects_base() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d).join("projects"));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("HOME not set; cannot locate ~/.claude/projects"))?;
    Ok(PathBuf::from(home).join(".claude").join("projects"))
}

/// Outcome of a placement, carrying the resolved destination path.
enum PlaceOutcome {
    Written(PathBuf),
    SkippedExisting(PathBuf),
    DryRun(PathBuf),
}

impl PlaceOutcome {
    fn dest(&self) -> &Path {
        match self {
            PlaceOutcome::Written(p)
            | PlaceOutcome::SkippedExisting(p)
            | PlaceOutcome::DryRun(p) => p,
        }
    }
    fn action_str(&self) -> &'static str {
        match self {
            PlaceOutcome::Written(_) => "written",
            PlaceOutcome::SkippedExisting(_) => "skipped-existing",
            PlaceOutcome::DryRun(_) => "dry-run",
        }
    }
}

/// Pure-ish placement: compute `<base>/<slug(cwd)>/<sid>.jsonl` and write the
/// transcript there. Idempotent (skips an existing file unless `force`);
/// `dry_run` reports the destination without touching the filesystem. `base`
/// is injected so this is unit-testable without env.
fn place_transcript(
    projects_base: &Path,
    target_cwd_abs: &str,
    session_id: &str,
    jsonl: &[u8],
    force: bool,
    dry_run: bool,
) -> Result<PlaceOutcome> {
    let slug = claude_project_slug(target_cwd_abs);
    let dest = projects_base.join(slug).join(format!("{session_id}.jsonl"));
    if dry_run {
        return Ok(PlaceOutcome::DryRun(dest));
    }
    if dest.exists() && !force {
        return Ok(PlaceOutcome::SkippedExisting(dest));
    }
    kb_core::fsx::write_atomic_private(&dest, jsonl)
        .with_context(|| format!("write {}", dest.display()))?;
    Ok(PlaceOutcome::Written(dest))
}

// --- zip IO ------------------------------------------------------------------

/// Assemble a `.kbsession.zip` in memory: `manifest.json` + `session.jsonl`.
/// `manifest_json` is passed pre-serialised so the caller can redact it (SP2
/// scrub) before it's zipped. Deflate-compressed, mirroring the share route.
fn build_bundle_zip(manifest_json: &str, jsonl: &str) -> Result<Vec<u8>> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let mut buf = Vec::new();
    {
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file(MANIFEST_ENTRY, opts)?;
        zw.write_all(manifest_json.as_bytes())?;
        zw.start_file(TRANSCRIPT_ENTRY, opts)?;
        zw.write_all(jsonl.as_bytes())?;
        zw.finish()?;
    }
    Ok(buf)
}

/// Largest `manifest.json` a bundle may unpack to.
const BUNDLE_MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
/// Largest `session.jsonl` a bundle may unpack to (it is held in memory).
const BUNDLE_MAX_TRANSCRIPT_BYTES: u64 = 1024 * 1024 * 1024;

/// Read a whole bundle entry, refusing one that unpacks past `cap`. The size
/// the archive declares is not trusted: only the bytes that arrive count.
fn read_entry(entry: impl std::io::Read, name: &str, cap: u64) -> Result<Vec<u8>> {
    use std::io::Read as _;
    let mut out = Vec::new();
    entry.take(cap + 1).read_to_end(&mut out)?;
    if out.len() as u64 > cap {
        bail!("bundle entry {name} unpacks to more than {cap} bytes; refusing it");
    }
    Ok(out)
}

/// Read a `.kbsession.zip` back into `(manifest, raw transcript bytes)`.
///
/// The bundle is somebody else's file and its session id becomes a file name,
/// so an id that is not a plain token refuses the whole bundle.
fn read_bundle_zip(bytes: &[u8]) -> Result<(BundleManifest, Vec<u8>)> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("bundle is not a valid zip")?;
    let manifest: BundleManifest = {
        let f = archive
            .by_name(MANIFEST_ENTRY)
            .with_context(|| format!("bundle missing {MANIFEST_ENTRY}"))?;
        let raw = read_entry(f, MANIFEST_ENTRY, BUNDLE_MAX_MANIFEST_BYTES)?;
        serde_json::from_slice(&raw)
            .with_context(|| format!("bundle {MANIFEST_ENTRY} is malformed"))?
    };
    if !kb_core::sessions::resume::is_plain_token(&manifest.session_id) {
        bail!(
            "bundle names the session id {:?}, which is not a plain id; nothing was written",
            manifest.session_id
        );
    }
    let jsonl = {
        let f = archive
            .by_name(TRANSCRIPT_ENTRY)
            .with_context(|| format!("bundle missing {TRANSCRIPT_ENTRY}"))?;
        read_entry(f, TRANSCRIPT_ENTRY, BUNDLE_MAX_TRANSCRIPT_BYTES)?
    };
    Ok((manifest, jsonl))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kb_core::session_scrub::scrub_transcript;
    use kb_core::sessions::{parse_session_activity, SessionActivity};

    /// OK1 — pins `resume_hint`'s full match table, including the new
    /// `omp` arm (`omp -r <sid>`, verified against `oh-my-pi/docs/
    /// cli-reference.md`'s `--resume [id]`/`-r`/`--session [id]` launch
    /// flag — no `--cwd` needed, unlike grok, since `--resume` searches
    /// globally when the current-cwd bucket doesn't have the session).
    #[test]
    fn resume_hint_covers_every_known_harness_plus_an_honest_fallback() {
        assert_eq!(resume_hint("claude", "sid1", None), "claude -r sid1");
        assert_eq!(resume_hint("codex", "sid1", None), "codex resume sid1");
        assert_eq!(resume_hint("grok", "sid1", None), "grok -r sid1");
        assert_eq!(
            resume_hint("grok", "sid1", Some("/w/x")),
            "grok -r sid1 --cwd /w/x"
        );
        assert_eq!(resume_hint("omp", "sid1", None), "omp -r sid1");
        // `omp` ignores `cwd` (global resume fallback, unlike grok).
        assert_eq!(resume_hint("omp", "sid1", Some("/w/x")), "omp -r sid1");
        assert_eq!(
            resume_hint("opencode", "sid1", None),
            "opencode --session sid1"
        );
        let fallback = resume_hint("aider", "sid1", None);
        assert!(fallback.contains("aider"), "got: {fallback}");
        assert!(
            fallback.contains("not resumable"),
            "unknown-resume-command harnesses get an honest fallback, got: {fallback}"
        );
    }

    /// Minimal capture envelope with the hook's 3-char escape (`&` first).
    fn capture_html(sid: &str, jsonl: &str) -> String {
        let esc = jsonl
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            "<!DOCTYPE html><html><head><meta name=\"kb-session\" content=\"{sid}\"></head>\
             <body><pre>{esc}</pre></body></html>"
        )
    }

    fn sample_manifest(sid: &str) -> BundleManifest {
        let act = SessionActivity {
            session_id: Some(sid.to_string()),
            cwd: Some("/home/u/proj".into()),
            ..Default::default()
        };
        BundleManifest::from_activity(
            sid.to_string(),
            Some(1),
            None,
            BundleOrigin::default(),
            &act,
        )
    }

    #[test]
    fn bundle_zip_round_trips_manifest_and_transcript() {
        let manifest = sample_manifest("abc-123");
        // Transcript with the tricky chars the escape must survive.
        let jsonl = "{\"sessionId\":\"abc-123\"}\n{\"x\":\"a & b < c > d\"}\n";
        let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
        let bytes = build_bundle_zip(&manifest_json, jsonl).unwrap();
        let (m2, j2) = read_bundle_zip(&bytes).unwrap();
        assert_eq!(m2, manifest);
        assert_eq!(String::from_utf8(j2).unwrap(), jsonl);
    }

    #[test]
    fn scrubbed_manifest_json_still_deserializes() {
        // A secret in the prompt + a username in cwd — after scrubbing the
        // serialized manifest, it must stay valid JSON `read_bundle_zip` parses.
        let act = SessionActivity {
            session_id: Some("s".into()),
            first_user_prompt: Some("use api_key: sk-abcdefghijklmnopqrstuvwx now".into()),
            cwd: Some("/home/user/proj".into()),
            ..Default::default()
        };
        let manifest =
            BundleManifest::from_activity("s".into(), Some(1), None, BundleOrigin::default(), &act);
        let json = serde_json::to_string_pretty(&manifest).unwrap();
        let opts = ScrubOptions {
            secrets: true,
            paths: true,
            entropy: false,
        };
        let scrubbed = scrub_transcript(&json, &opts).0;
        let zip = build_bundle_zip(&scrubbed, "{\"sessionId\":\"s\"}\n").unwrap();
        let (m2, _) = read_bundle_zip(&zip).unwrap();
        assert!(!m2.first_user_prompt.unwrap().contains("sk-abcdef"));
        assert!(m2.cwd.unwrap().contains("[user]"));
    }

    #[test]
    fn read_bundle_zip_rejects_missing_entries() {
        // A zip with only the manifest → error naming the missing transcript.
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            zw.start_file(MANIFEST_ENTRY, SimpleFileOptions::default())
                .unwrap();
            let json = serde_json::to_string(&sample_manifest("x")).unwrap();
            zw.write_all(json.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        let err = read_bundle_zip(&buf).unwrap_err().to_string();
        assert!(err.contains(TRANSCRIPT_ENTRY), "got: {err}");
    }

    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// A bundle whose manifest names `sid`.
    fn bundle_naming(sid: &str) -> Vec<u8> {
        let manifest = serde_json::to_string(&sample_manifest(sid)).unwrap();
        build_bundle_zip(&manifest, "{\"type\":\"user\"}\n").unwrap()
    }

    #[tokio::test]
    async fn rehydrate_refuses_a_bundle_whose_session_id_is_not_a_plain_id() {
        let tmp = tempfile::tempdir().unwrap();
        for sid in ["../../x", "/tmp/x", "", "..", "a/b", "-r"] {
            let bundle = tmp.path().join("b.kbsession.zip");
            std::fs::write(&bundle, bundle_naming(sid)).unwrap();
            let err = rehydrate(&bundle, Some(tmp.path().to_path_buf()), false, true, true)
                .await
                .unwrap_err()
                .to_string();
            assert!(err.contains(&format!("{sid:?}")), "{err}");
            assert_eq!(
                std::fs::read_dir(tmp.path()).unwrap().count(),
                1,
                "only the bundle itself: {sid:?}"
            );
        }
    }

    #[test]
    fn a_bundle_entry_past_its_cap_is_refused() {
        assert_eq!(read_entry(&b"1234"[..], "e", 4).unwrap(), b"1234");
        let err = read_entry(&b"12345"[..], "e", 4).unwrap_err().to_string();
        assert!(err.contains("more than 4 bytes"), "{err}");
    }

    #[test]
    fn a_placed_transcript_is_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let out = place_transcript(tmp.path(), "/w", "abc-123", b"{}\n", false, false).unwrap();
        assert_eq!(mode_of(out.dest()), 0o600);
    }

    #[tokio::test]
    async fn an_exported_bundle_is_owner_only_and_rehydrates_elsewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let sid = "11111111-2222-3333-4444-555555555555";
        let jsonl = format!("{{\"sessionId\":\"{sid}\"}}\n");
        std::fs::write(
            tmp.path()
                .join(format!("session-20260101T101010Z-{sid}.html")),
            capture_html(sid, &jsonl),
        )
        .unwrap();
        let out = tmp.path().join("out.kbsession.zip");
        export(
            sid,
            Some(tmp.path().to_path_buf()),
            Some(out.clone()),
            ScrubOptions {
                secrets: false,
                paths: false,
                entropy: false,
            },
            true,
            true,
        )
        .await
        .unwrap();
        assert_eq!(mode_of(&out), 0o600);
        let (manifest, body) = read_bundle_zip(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(manifest.session_id, sid);
        assert_eq!(body, jsonl.as_bytes());
    }

    #[test]
    fn find_newest_capture_recovers_byte_identical_and_picks_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let sid = "11111111-2222-3333-4444-555555555555";
        let jsonl_old = format!("{{\"sessionId\":\"{sid}\",\"v\":1}}\n");
        // The newer capture is the superset — and carries the tricky chars.
        let jsonl_new = format!(
            "{{\"sessionId\":\"{sid}\",\"cwd\":\"/home/u/p\"}}\n{{\"t\":\"a < b && c > d\"}}\n"
        );
        std::fs::write(
            dir.join(format!("session-20260101T101010Z-{sid}.html")),
            capture_html(sid, &jsonl_old),
        )
        .unwrap();
        std::fs::write(
            dir.join(format!("session-20260202T090000Z-{sid}.html")),
            capture_html(sid, &jsonl_new),
        )
        .unwrap();

        let hit = find_newest_capture(dir, sid).unwrap().expect("a capture");
        assert!(
            hit.filename.contains("20260202T090000Z"),
            "picks the newest by filename ts, got {}",
            hit.filename
        );
        let html = std::fs::read_to_string(&hit.path).unwrap();
        let recovered = recover_jsonl_from_capture(&html).unwrap();
        assert_eq!(recovered, jsonl_new, "byte-identical recovery");
    }

    #[test]
    fn find_newest_capture_matches_truncated_filename_via_embedded_id() {
        // Legacy: filename sid truncated, but the JSONL carries the full id.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let full = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let trunc = "aaaaaaaa-bbbb-cccc-dddd-e"; // 24-char legacy truncation
        let jsonl = format!("{{\"sessionId\":\"{full}\"}}\n");
        std::fs::write(
            dir.join(format!("session-20260101T101010Z-{trunc}.html")),
            capture_html(trunc, &jsonl),
        )
        .unwrap();
        let hit = find_newest_capture(dir, full).unwrap();
        assert!(hit.is_some(), "matched via embedded sessionId");
    }

    /// One record of session `sid`, for a transcript made of whole lines.
    fn line(sid: &str, text: &str) -> String {
        format!("{{\"sessionId\":\"{sid}\",\"t\":\"{text}\"}}\n")
    }

    /// The header line of continuation part `k` of `whole`.
    fn part_header(whole: &str, k: u32) -> String {
        format!(
            "{{\"sessionId\":\"{whole}-p{k:02}\",\"type\":\"adapter-meta\",\"segmentOf\":\"{whole}\",\"segmentIdx\":{k}}}\n"
        )
    }

    fn put(dir: &Path, stamp: &str, key: &str, sid: &str, jsonl: &str) {
        std::fs::write(
            dir.join(format!("session-{stamp}-{key}.html")),
            capture_html(sid, jsonl),
        )
        .unwrap();
    }

    #[test]
    fn a_name_that_fits_is_enough_and_no_other_file_is_consulted() {
        let tmp = tempfile::tempdir().unwrap();
        let sid = "11111111-2222-3333-4444-555555555555";
        put(tmp.path(), "20260101T101010Z", sid, sid, &line(sid, "own"));
        // Newer, and by its content the same session: a search that looked
        // into files whose name says otherwise would pick it.
        put(
            tmp.path(),
            "20260909T101010Z",
            "someone-else",
            sid,
            &line(sid, "other"),
        );
        let hit = find_newest_capture(tmp.path(), sid).unwrap().unwrap();
        assert!(hit.filename.ends_with(&format!("{sid}.html")));
        // Only without such a name does the content decide.
        std::fs::remove_file(&hit.path).unwrap();
        let hit = find_newest_capture(tmp.path(), sid).unwrap().unwrap();
        assert!(hit.filename.ends_with("someone-else.html"));
    }

    #[test]
    fn a_search_by_content_is_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let sid = "11111111-2222-3333-4444-555555555555";
        put(
            tmp.path(),
            "20250101T000000Z",
            "renamed",
            sid,
            &line(sid, "x"),
        );
        for i in 0..CONTENT_SCAN_MAX {
            let other = format!("other-{i}");
            put(
                tmp.path(),
                "20260101T000000Z",
                &other,
                &other,
                &line(&other, "x"),
            );
        }
        assert!(find_newest_capture(tmp.path(), sid).unwrap().is_none());
        std::fs::remove_file(tmp.path().join("session-20260101T000000Z-other-0.html")).unwrap();
        assert!(find_newest_capture(tmp.path(), sid).unwrap().is_some());
    }

    #[test]
    fn any_part_id_means_the_whole_session_joined_in_order() {
        // A plain id, and one whose file names are hashed keys.
        for sid in ["11111111-2222-3333-4444-555555555555", "ses_long_one"] {
            let tmp = tempfile::tempdir().unwrap();
            let bodies = [line(sid, "a < b"), line(sid, "two"), line(sid, "three")];
            put(
                tmp.path(),
                "20260101T000000Z",
                &sanitize_sid(sid),
                sid,
                &bodies[0],
            );
            // The parts carry later or earlier stamps than their neighbours;
            // the number in the id orders them.
            for (k, stamp) in [(3, "20260102T000000Z"), (2, "20260103T000000Z")] {
                let part = format!("{sid}-p{k:02}");
                put(
                    tmp.path(),
                    stamp,
                    &sanitize_sid(&part),
                    &part,
                    &format!("{}{}", part_header(sid, k), bodies[k as usize - 1]),
                );
            }
            let corpus = CaptureCorpus::open(tmp.path()).unwrap();
            for id in [
                sid.to_string(),
                format!("{sid}-p01"),
                format!("{sid}-p02"),
                format!("{sid}-p03"),
            ] {
                let found = corpus.read_session(&id).unwrap().expect("captured");
                assert_eq!(found.jsonl, bodies.concat(), "{id}");
                assert!(found.notes.is_empty(), "{:?}", found.notes);
            }
        }
    }

    #[test]
    fn a_missing_part_is_said() {
        let tmp = tempfile::tempdir().unwrap();
        let sid = "s-1";
        put(tmp.path(), "20260101T000000Z", sid, sid, &line(sid, "one"));
        let body = format!("{}{}", part_header(sid, 4), line(sid, "four"));
        put(tmp.path(), "20260102T000000Z", "s-1-p04", "s-1-p04", &body);
        let corpus = CaptureCorpus::open(tmp.path()).unwrap();
        let found = corpus.read_session(sid).unwrap().unwrap();
        assert_eq!(
            found.jsonl,
            format!("{}{}", line(sid, "one"), line(sid, "four"))
        );
        assert_eq!(
            found.notes,
            ["kb has no capture of part 2, 3 of this session"]
        );
        assert!(corpus.read_session("s-2").unwrap().is_none());
    }

    #[test]
    fn an_id_that_only_ends_like_a_part_is_its_own_session() {
        let tmp = tempfile::tempdir().unwrap();
        put(
            tmp.path(),
            "20260101T000000Z",
            "demo",
            "demo",
            &line("demo", "one"),
        );
        let own = line("demo-p02", "mine");
        put(tmp.path(), "20260102T000000Z", "demo-p02", "demo-p02", &own);
        let corpus = CaptureCorpus::open(tmp.path()).unwrap();
        let found = corpus.read_session("demo-p02").unwrap().unwrap();
        assert_eq!(found.jsonl, own);
        // And it is no part of the session whose id it extends.
        let found = corpus.read_session("demo").unwrap().unwrap();
        assert_eq!(found.jsonl, line("demo", "one"));
    }

    #[test]
    fn parse_capture_filename_roundtrips_hashed_key() {
        let key = sanitize_sid("ses_01HXYZ");
        let fname = format!("session-20260301T090000Z-{key}.html");
        assert_eq!(
            parse_capture_filename(&fname),
            Some(("20260301T090000Z".to_string(), key))
        );
    }

    #[test]
    fn bundle_find_newest_capture_matches_hashed_and_legacy_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let sid = "ses_bundle_9";
        let jsonl = format!("{{\"sessionId\":\"{sid}\"}}\n");
        // Legacy lossy name (pre-v0.45), older.
        let lossy = super::super::import::legacy_lossy_sid(sid);
        std::fs::write(
            dir.join(format!("session-20260101T101010Z-{lossy}.html")),
            capture_html(&lossy, &jsonl),
        )
        .unwrap();
        let hit = find_newest_capture(dir, sid).unwrap().expect("legacy hit");
        assert!(hit.filename.contains(&lossy), "{}", hit.filename);
        // Hashed name, newer: wins.
        let key = sanitize_sid(sid);
        std::fs::write(
            dir.join(format!("session-20260202T090000Z-{key}.html")),
            capture_html(&key, &jsonl),
        )
        .unwrap();
        let hit = find_newest_capture(dir, sid).unwrap().expect("hashed hit");
        assert!(hit.filename.contains(&key), "{}", hit.filename);
        // A colliding id's file (same lossy name, other embedded id) is not a match.
        assert!(find_newest_capture(dir, "ses-bundle-9").unwrap().is_none());
    }

    #[test]
    fn place_transcript_writes_to_project_slug_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("projects");
        let sid = "abc-123";
        let cwd = "/home/user/project/kb";
        let jsonl = b"{\"sessionId\":\"abc-123\"}\n";

        // dry-run writes nothing.
        let out = place_transcript(&base, cwd, sid, jsonl, false, true).unwrap();
        assert!(matches!(out, PlaceOutcome::DryRun(_)));
        assert!(!base.exists(), "dry-run must not create the base dir");

        // real write lands at <base>/-home-user-project-kb/abc-123.jsonl.
        let out = place_transcript(&base, cwd, sid, jsonl, false, false).unwrap();
        let dest = match out {
            PlaceOutcome::Written(d) => d,
            _ => panic!("expected Written"),
        };
        assert_eq!(
            dest,
            base.join("-home-user-project-kb").join("abc-123.jsonl")
        );
        assert_eq!(std::fs::read(&dest).unwrap(), jsonl);

        // re-run without --force skips (idempotent).
        let out = place_transcript(&base, cwd, sid, jsonl, false, false).unwrap();
        assert!(matches!(out, PlaceOutcome::SkippedExisting(_)));

        // --force overwrites with new bytes.
        let jsonl2 = b"{\"sessionId\":\"abc-123\",\"more\":1}\n";
        let out = place_transcript(&base, cwd, sid, jsonl2, true, false).unwrap();
        assert!(matches!(out, PlaceOutcome::Written(_)));
        assert_eq!(std::fs::read(&dest).unwrap(), jsonl2);
    }

    #[test]
    fn full_round_trip_capture_to_placement() {
        // capture on disk → export bundle in memory → rehydrate placement,
        // asserting the placed transcript is byte-identical to the original.
        let tmp = tempfile::tempdir().unwrap();
        let sid = "77777777-8888-9999-aaaa-bbbbbbbbbbbb";
        let jsonl =
            format!("{{\"sessionId\":\"{sid}\",\"cwd\":\"/w/x\"}}\n{{\"t\":\"x < y & z\"}}\n");
        std::fs::write(
            tmp.path()
                .join(format!("session-20260303T101010Z-{sid}.html")),
            capture_html(sid, &jsonl),
        )
        .unwrap();

        let hit = find_newest_capture(tmp.path(), sid).unwrap().unwrap();
        let html = std::fs::read_to_string(&hit.path).unwrap();
        let recovered = recover_jsonl_from_capture(&html).unwrap();
        let act = parse_session_activity(&recovered);
        let manifest = BundleManifest::from_activity(
            sid.to_string(),
            Some(hit.started_at),
            None,
            BundleOrigin::default(),
            &act,
        );
        let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
        let zip = build_bundle_zip(&manifest_json, &recovered).unwrap();

        // ... on the "other machine":
        let (m2, j2) = read_bundle_zip(&zip).unwrap();
        assert_eq!(m2.session_id, sid);
        let base = tmp.path().join("dst-projects");
        let out =
            place_transcript(&base, "/some/where/else", &m2.session_id, &j2, false, false).unwrap();
        let dest = match out {
            PlaceOutcome::Written(d) => d,
            _ => panic!("expected Written"),
        };
        assert_eq!(
            dest.file_name().unwrap().to_str().unwrap(),
            format!("{sid}.jsonl")
        );
        assert_eq!(
            String::from_utf8(std::fs::read(&dest).unwrap()).unwrap(),
            jsonl,
            "placed transcript is byte-identical to the original"
        );
    }
}

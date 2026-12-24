//! Reader link tokens: generation, the on-disk record format, and the
//! daemon's fail-closed, re-stat-reloading view of a token directory.
//!
//! A reader token is a bearer capability for the `[reader]` surface (see
//! `kb_server::routes::reader`): `kbr_` + 32 random bytes in unpadded
//! base64url (47 characters). The cleartext is shown once, by `kb reader
//! issue`; only its SHA-256 is ever stored.
//!
//! A token reads. It may ALSO add comments only when its record carries the
//! `comments` grant (absent = off), and then only in corpora the operator's
//! `[reader] comment_corpora` allows; `kb reader issue --comments` and `kb
//! reader set` write the flag. The grant covers replies and closing one's own
//! comments too. What is written through a link is attributed to
//! [`reader_user`] (`<label>@reader`); a comment is tagged
//! [`READER_COMMENT_TAG`].
//!
//! A token reads as nobody, unless its record names a user in `reads_as`.
//! Then, where [`reading_granted`] agrees, its pages show and change that
//! user's reading state.
//!
//! STORAGE. One small JSON file per token, `<id>.json`, inside the directory
//! `[reader] tokens_dir` names. A directory rather than one file because the
//! CLI (host) and the daemon (often a container) share it by bind mount, and
//! a single bind-mounted file keeps pointing at the OLD inode after an atomic
//! rename, so a revocation would report success while the daemon still
//! honoured the token. The CLI writes tmp + fsync + rename into the same
//! directory; the daemon never writes here. A tmp file is named
//! `.<id>.<pid>.<n>.json.tmp` (opened `create_new`; a name left behind by a
//! killed writer takes the next number), and a read-modify-write (`revoke`,
//! `set_grants`) holds an advisory lock on `.lock` in the same directory.
//! Both dot-prefixed names are never records.
//!
//! RELOAD. [`TokenStore::snapshot`] re-lists the directory at most every
//! [`RECHECK`] and re-reads only when a file's (inode, mtime, ctime, size)
//! signature changed, so a rename-replaced record is noticed even when its
//! size and mtime happen to match.
//!
//! FAIL CLOSED. A missing directory is an empty store (nothing to honour).
//! A directory that cannot be read, or any `*.json` record that cannot be
//! read or parsed, makes the whole store DENY EVERYTHING until it is fixed:
//! a corrupt revocation record must never turn into a skipped one.
//!
//! The records hold only a hash of a 256-bit random value plus a label, so
//! they are written world-readable (0644) on purpose: a daemon running as a
//! different uid than the CLI must be able to read them, and an unreadable
//! record would deny every token.

use crate::config::ReaderSection;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Total token length: prefix + 43 base64url characters (32 bytes).
pub const TOKEN_LEN: usize = 47;
/// How often the daemon re-lists the directory at most.
pub const RECHECK: Duration = Duration::from_secs(5);
/// More records than this is treated as a broken directory.
pub const MAX_RECORDS: usize = 5000;
/// A record file larger than this is treated as corrupt.
const MAX_RECORD_BYTES: u64 = 64 * 1024;

/// One family of link tokens. The machinery (hashing, the record directory,
/// the fail-closed store) is shared; a family differs only in these constants.
/// A record of one family is a parse error in the other's directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Family {
    /// Every token of the family starts with this.
    pub prefix: &'static str,
    /// Schema tag written into every record.
    pub schema: &'static str,
    /// The longest `expires - created` a record may carry.
    pub max_lifetime_secs: i64,
    /// When set, a record created in the future (beyond a small skew) is not
    /// live: see [`TokenRecord::is_live_in`].
    pub strict_created: bool,
    /// Word used in log lines.
    pub log_label: &'static str,
    /// File (in the daemon's state directory, NOT the token directory, which
    /// the daemon never writes) holding the last time each token id was used.
    pub last_used_file: &'static str,
}

/// Reader links (`kbr_`): up to 365 days.
pub const READER: Family = Family {
    prefix: "kbr_",
    schema: "kb-reader-token/1",
    max_lifetime_secs: 365 * 86_400,
    strict_created: false,
    log_label: "reader",
    last_used_file: "reader-last-used.json",
};

/// Guest tokens (`kbg_`): up to 90 days, `created` must not be in the future.
pub const GUEST: Family = Family {
    prefix: "kbg_",
    schema: "kb-guest-token/1",
    max_lifetime_secs: 90 * 86_400,
    strict_created: true,
    log_label: "guest",
    last_used_file: "guest-last-used.json",
};

/// Allowed clock skew when `strict_created` is set (seconds).
const CREATED_SKEW_SECS: i64 = 300;

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("token directory: {0}")]
    Io(String),
    #[error("record `{file}`: {why}")]
    Record { file: String, why: String },
}

/// One issued token, as stored. Never holds the cleartext.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenRecord {
    pub schema: String,
    /// 8 lowercase hex characters; the handle used by `list`/`revoke` and by
    /// the audit log. NOT secret and NOT a prefix of the token.
    pub id: String,
    pub label: String,
    /// Lowercase hex SHA-256 of the cleartext token.
    pub sha256: String,
    /// kb names this token may name (narrowed by `[reader] corpora`).
    pub kbs: Vec<String>,
    /// Unix seconds.
    pub created: i64,
    /// Unix seconds; a token is dead at and after this instant.
    pub expires: i64,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub revoked_at: Option<i64>,
    /// May this token read AND add comments (in corpora `[reader]
    /// comment_corpora` allows)? Absent = false. An older daemon ignores the
    /// key, which is the safe direction.
    #[serde(default, skip_serializing_if = "is_false")]
    pub comments: bool,
    /// The user whose reading state this link shows and changes, where
    /// [`reading_granted`] allows it. Absent = nobody's. Reader family only.
    /// An older daemon ignores the key, which is the safe direction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reads_as: Option<String>,
    /// May this (guest) token submit drops? Absent = false. Guest family only;
    /// a reader record carrying it is a parse error.
    #[serde(default, skip_serializing_if = "is_false")]
    pub drop: bool,
    /// May this (guest) token follow the sessions in progress of the
    /// projects `[guest] session_roots` lists (read only)? Absent = false.
    /// Guest family only; a reader record carrying it is a parse error.
    #[serde(default, skip_serializing_if = "is_false")]
    pub sessions: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Suffix of the attribution name stamped on a comment written through a
/// reader link. Reserved: nobody in the operator tier can hold it.
pub const READER_USER_SUFFIX: &str = "@reader";
/// Comment tag stamped on every such comment.
pub const READER_COMMENT_TAG: &str = "reader-link";

/// `("Kindle PW", "3214b89c")` -> `"kindle-pw.3214b89c@reader"`. The token id
/// (not a secret; `kb reader list` shows it) is part of the name, so two
/// links that share a label never share an author. Lowercase ASCII; every character
/// outside `[a-z0-9._-]` becomes `-`; runs of `-` collapse; leading and
/// trailing `-._` are trimmed; at most 40 characters; an empty result is
/// `link`. Always satisfies `identity::username_is_valid`.
pub fn reader_user(label: &str, id: &str) -> String {
    attribution(label, id, READER_USER_SUFFIX)
}

/// Suffix of the attribution name for a guest token. Reserved like
/// [`READER_USER_SUFFIX`].
pub const GUEST_USER_SUFFIX: &str = "@guest";

/// Same slug rules as [`reader_user`], with the guest suffix.
pub fn guest_user(label: &str, id: &str) -> String {
    attribution(label, id, GUEST_USER_SUFFIX)
}

fn attribution(label: &str, id: &str, suffix: &str) -> String {
    let mut slug = String::new();
    for ch in label.chars() {
        let c = ch.to_ascii_lowercase();
        let c = if matches!(c, 'a'..='z' | '0'..='9' | '.' | '_' | '-') {
            c
        } else {
            '-'
        };
        if c == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(c);
    }
    let mut slug: String = slug
        .trim_matches(|c| matches!(c, '-' | '.' | '_'))
        .chars()
        .take(40)
        .collect();
    slug = slug
        .trim_matches(|c| matches!(c, '-' | '.' | '_'))
        .to_string();
    if slug.is_empty() {
        slug = "link".to_string();
    }
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .take(16)
        .collect();
    if id.is_empty() {
        format!("{slug}{suffix}")
    } else {
        format!("{slug}.{id}{suffix}")
    }
}

/// Does `user` carry the reserved reader-link suffix?
pub fn is_reader_user(user: &str) -> bool {
    user.len() > READER_USER_SUFFIX.len() && user.ends_with(READER_USER_SUFFIX)
}

/// Does `user` carry the reserved guest suffix?
pub fn is_guest_user(user: &str) -> bool {
    user.len() > GUEST_USER_SUFFIX.len() && user.ends_with(GUEST_USER_SUFFIX)
}

impl TokenRecord {
    /// Live = not revoked and not yet expired at `now` (unix seconds).
    pub fn is_live(&self, now: i64) -> bool {
        !self.revoked && now < self.expires
    }

    /// [`is_live`](Self::is_live) plus, for a family with `strict_created`, a
    /// `created` that is not in the future (beyond a small clock skew).
    pub fn is_live_in(&self, family: &Family, now: i64) -> bool {
        self.is_live(now) && (!family.strict_created || self.created <= now + CREATED_SKEW_SECS)
    }
}

/// The user as whom `rec` reads in a corpus, or `None`. THE predicate of the
/// reading grant: everything the reader surface shows or stores about reading
/// asks it. All three must agree:
///
/// - the operator listed the user in `[reader] reading_users`,
/// - the token names that user (`reads_as`),
/// - the corpus records reading at all (`[kb.*] reading_progress`).
///
/// Whether the token is live and names the corpus is decided before this.
pub fn reading_granted<'a>(
    cfg: &ReaderSection,
    rec: &'a TokenRecord,
    corpus_reading_progress: bool,
) -> Option<&'a str> {
    rec.reads_as
        .as_deref()
        .filter(|u| corpus_reading_progress && cfg.reading_users.iter().any(|r| r == u))
}

/// Lowercase hex SHA-256 of `token`.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Cheap shape check done BEFORE hashing: right length, right prefix,
/// base64url alphabet only. A presented value that fails this cannot be a
/// token this module issued.
pub fn token_shape_ok(family: &Family, token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.starts_with(family.prefix)
        && token[family.prefix.len()..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Mint a fresh token and its record. The caller prints the cleartext once
/// and persists only the record.
pub fn issue(
    family: &Family,
    label: &str,
    kbs: Vec<String>,
    now: i64,
    expires: i64,
    drop: bool,
) -> Result<(String, TokenRecord), TokenError> {
    issue_with_sessions(family, label, kbs, now, expires, drop, false)
}

/// [`issue`] with the `sessions` grant too (guest family only).
pub fn issue_with_sessions(
    family: &Family,
    label: &str,
    kbs: Vec<String>,
    now: i64,
    expires: i64,
    drop: bool,
    sessions: bool,
) -> Result<(String, TokenRecord), TokenError> {
    if drop && *family == READER {
        return Err(TokenError::Record {
            file: label.to_string(),
            why: "the drop grant is guest-only".into(),
        });
    }
    if sessions && *family == READER {
        return Err(TokenError::Record {
            file: label.to_string(),
            why: "the sessions grant is guest-only".into(),
        });
    }
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| TokenError::Io(format!("entropy: {e}")))?;
    let token = format!(
        "{}{}",
        family.prefix,
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    );
    let mut id_raw = [0u8; 4];
    getrandom::fill(&mut id_raw).map_err(|e| TokenError::Io(format!("entropy: {e}")))?;
    let rec = TokenRecord {
        schema: family.schema.to_string(),
        id: hex::encode(id_raw),
        label: label.to_string(),
        sha256: hash_token(&token),
        kbs,
        created: now,
        expires,
        revoked: false,
        revoked_at: None,
        comments: false,
        reads_as: None,
        drop,
        sessions,
    };
    debug_assert!(token_shape_ok(family, &token));
    Ok((token, rec))
}

fn id_ok(id: &str) -> bool {
    id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn file_for(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Create the directory (0755) when missing.
pub fn ensure_dir(dir: &Path) -> Result<(), TokenError> {
    std::fs::create_dir_all(dir).map_err(|e| TokenError::Io(format!("{}: {e}", dir.display())))
}

/// A tmp name no other writer shares: dot-prefixed (the directory listing
/// skips it), carrying the process id and a sequence number.
fn tmp_name(dir: &Path, id: &str, n: u64) -> PathBuf {
    dir.join(format!(".{id}.{}.{n}.json.tmp", std::process::id()))
}

/// The next process-wide sequence number.
fn next_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

/// The name of the directory lock file. Dot-prefixed, so it is never a record.
const LOCK_FILE: &str = ".lock";

/// How long production code waits for the directory lock.
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// Take the exclusive lock of a token directory for the whole of a
/// read-modify-write, polling with `try_lock` until `wait` has passed (a
/// holder that is stopped or hung must not wedge the caller). `Ok(None)` when
/// the directory does not exist (nothing to lock, nothing is created); a
/// timeout is an `ErrorKind::TimedOut` error. Dropping the file releases it.
///
/// The lock file is created 0644 so another user's CLI can reach it; when it
/// exists and cannot be opened for writing it is opened read-only, which an
/// exclusive advisory lock does not mind.
fn lock_dir_within(dir: &Path, wait: Duration) -> std::io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if !dir.is_dir() {
        return Ok(None);
    }
    let path = dir.join(LOCK_FILE);
    let f = match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o644)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            std::fs::OpenOptions::new().read(true).open(&path)?
        }
        Err(e) => return Err(e),
    };
    let deadline = Instant::now() + wait;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(Some(f)),
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "the token directory lock is held elsewhere",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// Write `rec` atomically: tmp file (dot-prefixed, so a reader that lists
/// the directory mid-write ignores it), fsync, rename over `<id>.json`.
pub fn write_record(dir: &Path, rec: &TokenRecord) -> Result<(), TokenError> {
    write_record_with(dir, rec, &mut next_seq)
}

/// [`write_record`] with the tmp sequence injected. A tmp name that already
/// exists (a leftover of a writer killed before its rename) takes the next
/// number, up to 64 tries; the tmp file is removed on every error after it
/// was created.
fn write_record_with(
    dir: &Path,
    rec: &TokenRecord,
    seq: &mut dyn FnMut() -> u64,
) -> Result<(), TokenError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    if !id_ok(&rec.id) {
        return Err(TokenError::Record {
            file: rec.id.clone(),
            why: "id must be 8 lowercase hex characters".into(),
        });
    }
    ensure_dir(dir)?;
    let final_path = file_for(dir, &rec.id);
    let body = serde_json::to_vec_pretty(rec).map_err(|e| TokenError::Io(e.to_string()))?;
    let mut created = None;
    for _ in 0..64 {
        let tmp = tmp_name(dir, &rec.id, seq());
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&tmp)
        {
            Ok(f) => {
                created = Some((tmp, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(TokenError::Io(format!("{}: {e}", tmp.display()))),
        }
    }
    let Some((tmp, mut f)) = created else {
        return Err(TokenError::Io(format!(
            "{}: no free temporary file name",
            dir.display()
        )));
    };
    let io = |e: std::io::Error| TokenError::Io(format!("{}: {e}", tmp.display()));
    let written = f
        .write_all(&body)
        .and_then(|()| f.write_all(b"\n"))
        .and_then(|()| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    if let Err(e) = std::fs::rename(&tmp, &final_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(TokenError::Io(format!("{}: {e}", final_path.display())));
    }
    // Persist the rename itself; best-effort (some filesystems refuse a
    // directory fsync, and the record is already durable).
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Read the daemon's last-use map (`id` to unix seconds). Missing, unreadable
/// or unparsable is an empty map: last-use is informational and never gates
/// anything.
pub fn read_last_used(
    family: &Family,
    state_dir: &Path,
) -> std::collections::BTreeMap<String, i64> {
    std::fs::read(state_dir.join(family.last_used_file))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Write the last-use map atomically (tmp + rename) into `state_dir`.
pub fn write_last_used(
    family: &Family,
    state_dir: &Path,
    map: &std::collections::BTreeMap<String, i64>,
) -> Result<(), TokenError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let io = |e: std::io::Error| TokenError::Io(format!("{}: {e}", state_dir.display()));
    std::fs::create_dir_all(state_dir).map_err(io)?;
    let tmp = state_dir.join(format!(".{}.tmp", family.last_used_file));
    let body = serde_json::to_vec(map).map_err(|e| TokenError::Io(e.to_string()))?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(io)?;
    f.write_all(&body).map_err(io)?;
    drop(f);
    std::fs::rename(&tmp, state_dir.join(family.last_used_file)).map_err(io)
}

fn parse_record(family: &Family, file_name: &str, bytes: &[u8]) -> Result<TokenRecord, TokenError> {
    let bad = |why: &str| TokenError::Record {
        file: file_name.to_string(),
        why: why.to_string(),
    };
    let rec: TokenRecord =
        serde_json::from_slice(bytes).map_err(|e| bad(&format!("not valid JSON: {e}")))?;
    if rec.schema != family.schema {
        return Err(bad("unknown schema"));
    }
    if *family == READER && rec.drop {
        return Err(bad("a reader record cannot carry the drop grant"));
    }
    if *family == READER && rec.sessions {
        return Err(bad("a reader record cannot carry the sessions grant"));
    }
    if *family == GUEST && rec.comments {
        return Err(bad("a guest record cannot carry the comments grant"));
    }
    if *family == GUEST && rec.reads_as.is_some() {
        return Err(bad("a guest record cannot read as a user"));
    }
    if !id_ok(&rec.id) || format!("{}.json", rec.id) != file_name {
        return Err(bad("id does not match the file name"));
    }
    // The cap on a token's lifetime is enforced HERE, where the daemon reads
    // records, not only by the CLI that normally writes them: a hand-written
    // record with a far-future `expires` must not be honoured.
    if rec.expires.saturating_sub(rec.created) > family.max_lifetime_secs {
        return Err(bad(&format!(
            "lifetime is longer than the {}-day maximum",
            family.max_lifetime_secs / 86_400
        )));
    }
    if rec.sha256.len() != 64
        || !rec
            .sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(bad("sha256 is not 64 lowercase hex characters"));
    }
    Ok(rec)
}

/// Names of the record files in `dir`: `*.json`, not dot-prefixed.
fn record_names(dir: &Path) -> Result<Vec<String>, TokenError> {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(TokenError::Io(format!("{}: {e}", dir.display()))),
    };
    let mut names = Vec::new();
    for ent in rd {
        let ent = ent.map_err(|e| TokenError::Io(format!("{}: {e}", dir.display())))?;
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !name.ends_with(".json") {
            continue;
        }
        names.push(name);
    }
    if names.len() > MAX_RECORDS {
        return Err(TokenError::Io(format!(
            "{} holds more than {MAX_RECORDS} records",
            dir.display()
        )));
    }
    names.sort();
    Ok(names)
}

/// Read every record. Strict: the first unreadable or unparsable record is
/// an error (the daemon turns that into deny-all; the CLI reports it).
pub fn read_all(family: &Family, dir: &Path) -> Result<Vec<TokenRecord>, TokenError> {
    let mut out = Vec::new();
    for name in record_names(dir)? {
        let p = dir.join(&name);
        let md = std::fs::metadata(&p).map_err(|e| TokenError::Record {
            file: name.clone(),
            why: e.to_string(),
        })?;
        if md.len() > MAX_RECORD_BYTES {
            return Err(TokenError::Record {
                file: name,
                why: "record is implausibly large".into(),
            });
        }
        let bytes = std::fs::read(&p).map_err(|e| TokenError::Record {
            file: name.clone(),
            why: e.to_string(),
        })?;
        out.push(parse_record(family, &name, &bytes)?);
    }
    Ok(out)
}

fn find_one(family: &Family, dir: &Path, id_or_prefix: &str) -> Result<TokenRecord, TokenError> {
    let all = read_all(family, dir)?;
    let hits: Vec<&TokenRecord> = all
        .iter()
        .filter(|r| !id_or_prefix.is_empty() && r.id.starts_with(id_or_prefix))
        .collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(TokenError::Record {
            file: id_or_prefix.to_string(),
            why: "no such token id".into(),
        }),
        _ => Err(TokenError::Record {
            file: id_or_prefix.to_string(),
            why: "ambiguous id prefix".into(),
        }),
    }
}

/// Mark `id` revoked (idempotent) and rewrite its record atomically.
/// Returns the updated record.
pub fn revoke(
    family: &Family,
    dir: &Path,
    id_or_prefix: &str,
    now: i64,
) -> Result<TokenRecord, TokenError> {
    revoke_within(family, dir, id_or_prefix, now, LOCK_WAIT)
}

fn revoke_within(
    family: &Family,
    dir: &Path,
    id_or_prefix: &str,
    now: i64,
    wait: Duration,
) -> Result<TokenRecord, TokenError> {
    // Best effort: a revocation is never blocked, neither by a filesystem
    // without locks nor by a holder that never lets go (it proceeds unlocked
    // once `wait` has passed).
    let _guard = lock_dir_within(dir, wait).ok().flatten();
    let mut rec = find_one(family, dir, id_or_prefix)?;
    if !rec.revoked {
        rec.revoked = true;
        rec.revoked_at = Some(now);
        write_record(dir, &rec)?;
    }
    Ok(rec)
}

/// The grants to change on a reader record; `None` leaves one as it is.
#[derive(Debug, Clone, Default)]
pub struct GrantChange {
    pub comments: Option<bool>,
    /// `Some(None)` switches reading as a user off.
    pub reads_as: Option<Option<String>>,
}

/// Switch the comments grant of one record: [`set_grants`] for that one grant.
pub fn set_comments(
    family: &Family,
    dir: &Path,
    id_or_prefix: &str,
    on: bool,
    now: i64,
) -> Result<(TokenRecord, bool), TokenError> {
    let change = GrantChange {
        comments: Some(on),
        ..Default::default()
    };
    set_grants(family, dir, id_or_prefix, &change, now)
}

/// Change the grants of one record (id or unique prefix; same lookup and errors
/// as [`revoke`]). Refuses a revoked or expired record. Returns the record and
/// whether anything changed; rewrites atomically only when it did.
pub fn set_grants(
    family: &Family,
    dir: &Path,
    id_or_prefix: &str,
    change: &GrantChange,
    now: i64,
) -> Result<(TokenRecord, bool), TokenError> {
    set_grants_within(family, dir, id_or_prefix, change, now, LOCK_WAIT)
}

fn set_grants_within(
    family: &Family,
    dir: &Path,
    id_or_prefix: &str,
    change: &GrantChange,
    now: i64,
    wait: Duration,
) -> Result<(TokenRecord, bool), TokenError> {
    if *family != READER {
        return Err(TokenError::Record {
            file: id_or_prefix.to_string(),
            why: "the comments and reading grants are reader-only".into(),
        });
    }
    // Held across find, mutate and write: a revocation landing in between
    // must not be overwritten by this stale copy.
    let _guard = lock_dir_within(dir, wait).map_err(|e| {
        TokenError::Io(format!(
            "{}: cannot lock the token directory: {e}",
            dir.display()
        ))
    })?;
    let mut rec = find_one(family, dir, id_or_prefix)?;
    if !rec.is_live(now) {
        return Err(TokenError::Record {
            file: rec.id.clone(),
            why: "token is revoked or expired".into(),
        });
    }
    let before = rec.clone();
    if let Some(on) = change.comments {
        rec.comments = on;
    }
    if let Some(user) = &change.reads_as {
        rec.reads_as = user.clone();
    }
    let changed = rec != before;
    if changed {
        write_record(dir, &rec)?;
    }
    Ok((rec, changed))
}

type Signature = Vec<(String, u64, i64, i64, i64, u64)>;

fn signature(dir: &Path) -> Result<Signature, TokenError> {
    use std::os::unix::fs::MetadataExt as _;
    let mut sig = Vec::new();
    for name in record_names(dir)? {
        let md = std::fs::metadata(dir.join(&name))
            .map_err(|e| TokenError::Io(format!("{name}: {e}")))?;
        sig.push((
            name,
            md.ino(),
            md.mtime(),
            md.mtime_nsec(),
            md.ctime(),
            md.size(),
        ));
    }
    Ok(sig)
}

enum Outcome {
    Records(Arc<Vec<TokenRecord>>),
    DenyAll,
}

struct Cache {
    checked_at: Option<Instant>,
    sig: Option<Signature>,
    outcome: Outcome,
}

/// The daemon's view of a token directory. Cheap to share (`Arc`).
pub struct TokenStore {
    family: Family,
    dir: PathBuf,
    interval: Duration,
    cache: Mutex<Cache>,
}

impl TokenStore {
    pub fn new(family: &Family, dir: PathBuf) -> Self {
        Self::with_interval(family, dir, RECHECK)
    }

    pub fn with_interval(family: &Family, dir: PathBuf, interval: Duration) -> Self {
        Self {
            family: *family,
            dir,
            interval,
            cache: Mutex::new(Cache {
                checked_at: None,
                sig: None,
                outcome: Outcome::DenyAll,
            }),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The family whose records this store accepts.
    pub fn family(&self) -> &Family {
        &self.family
    }

    /// True when the next [`snapshot`](Self::snapshot) will touch the
    /// filesystem (so an async caller can hop to a blocking thread first).
    pub fn due(&self) -> bool {
        let c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        c.checked_at.is_none_or(|t| t.elapsed() >= self.interval)
    }

    /// The current records, or `None` when the store must deny everything
    /// (directory unreadable, or any record unreadable/unparsable). Re-stats
    /// at most every `interval`; re-reads only on a changed signature.
    pub fn snapshot(&self) -> Option<Arc<Vec<TokenRecord>>> {
        let mut c = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if c.checked_at.is_some_and(|t| t.elapsed() < self.interval) {
            return match &c.outcome {
                Outcome::Records(r) => Some(Arc::clone(r)),
                Outcome::DenyAll => None,
            };
        }
        c.checked_at = Some(Instant::now());
        let sig = match signature(&self.dir) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "{} token directory unreadable: denying all", self.family.log_label);
                c.sig = None;
                c.outcome = Outcome::DenyAll;
                return None;
            }
        };
        if c.sig.as_ref() == Some(&sig) {
            return match &c.outcome {
                Outcome::Records(r) => Some(Arc::clone(r)),
                Outcome::DenyAll => None,
            };
        }
        match read_all(&self.family, &self.dir) {
            Ok(recs) => {
                let recs = Arc::new(recs);
                c.sig = Some(sig);
                c.outcome = Outcome::Records(Arc::clone(&recs));
                Some(recs)
            }
            Err(e) => {
                tracing::warn!(error = %e, "{} token record unreadable: denying all", self.family.log_label);
                // Keep no signature: the next tick re-reads even when the
                // bad file is unchanged, so a repaired directory recovers.
                c.sig = None;
                c.outcome = Outcome::DenyAll;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn issued_token_has_the_documented_shape_and_only_its_hash_is_stored() {
        let (tok, rec) = issue(&READER, "ereader", vec!["a".into()], 100, 200, false).unwrap();
        assert_eq!(tok.len(), TOKEN_LEN);
        assert!(token_shape_ok(&READER, &tok));
        assert_eq!(rec.sha256, hash_token(&tok));
        let json = serde_json::to_string(&rec).unwrap();
        assert!(!json.contains(&tok));
        assert!(!json.contains(&tok[READER.prefix.len()..]));
        let (tok2, rec2) = issue(&READER, "ereader", vec![], 100, 200, false).unwrap();
        assert_ne!(tok, tok2);
        assert_ne!(rec.id, rec2.id);
    }

    #[test]
    fn a_link_reads_as_a_user_only_when_all_three_halves_agree() {
        let (_, mut rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        let cfg = |users: &[&str]| ReaderSection {
            reading_users: users.iter().map(|u| u.to_string()).collect(),
            ..Default::default()
        };
        assert_eq!(reading_granted(&cfg(&["alice"]), &rec, true), None);
        rec.reads_as = Some("alice".into());
        assert_eq!(reading_granted(&cfg(&["alice"]), &rec, true), Some("alice"));
        assert_eq!(reading_granted(&cfg(&["alice"]), &rec, false), None);
        assert_eq!(reading_granted(&cfg(&["bob"]), &rec, true), None);
        assert_eq!(reading_granted(&cfg(&[]), &rec, true), None);
    }

    #[test]
    fn set_grants_changes_only_what_it_is_given() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        // Off is not written, so an older record stays byte for byte the same.
        let stored = std::fs::read_to_string(file_for(d.path(), &rec.id)).unwrap();
        assert!(!stored.contains("reads_as"), "{stored}");
        let set = |change: GrantChange| set_grants(&READER, d.path(), &rec.id, &change, 5).unwrap();
        let on = GrantChange {
            reads_as: Some(Some("alice".into())),
            ..Default::default()
        };
        assert!(set(on.clone()).1);
        assert!(!set(on).1, "already so");
        set_comments(&READER, d.path(), &rec.id, true, 5).unwrap();
        let r = find_one(&READER, d.path(), &rec.id).unwrap();
        assert!(
            r.comments && r.reads_as.as_deref() == Some("alice"),
            "{r:?}"
        );
        let (r, changed) = set(GrantChange {
            reads_as: Some(None),
            ..Default::default()
        });
        assert!(changed && r.comments && r.reads_as.is_none(), "{r:?}");
    }

    #[test]
    fn a_guest_record_that_reads_as_a_user_is_refused() {
        let d = tmp();
        let (_, mut rec) = issue(&GUEST, "a", vec![], 0, 1000, false).unwrap();
        rec.reads_as = Some("alice".into());
        write_record(d.path(), &rec).unwrap();
        assert!(read_all(&GUEST, d.path()).is_err());
    }

    #[test]
    fn set_comments_waits_for_the_directory_lock_and_then_sees_the_revocation() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let held = lock_dir_within(d.path(), Duration::from_secs(1)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = d.path().to_path_buf();
        let id = rec.id.clone();
        let h = std::thread::spawn(move || {
            let r = set_comments(&READER, &dir, &id, true, 10);
            tx.send(r.is_err()).unwrap();
        });
        // the grant is blocked behind the lock ...
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        // ... while a revocation lands (as `revoke` does under the lock)
        let mut revoked = rec.clone();
        revoked.revoked = true;
        revoked.revoked_at = Some(5);
        write_record(d.path(), &revoked).unwrap();
        drop(held);
        // the waiting grant re-reads, sees the revocation and refuses
        assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap());
        h.join().unwrap();
        let stored = find_one(&READER, d.path(), &rec.id).unwrap();
        assert!(stored.revoked && !stored.comments, "{stored:?}");
    }

    #[test]
    fn two_writers_never_share_a_tmp_file() {
        let d = tmp();
        let (a, b) = (next_seq(), next_seq());
        assert_ne!(
            tmp_name(d.path(), "0a0b0c0d", a),
            tmp_name(d.path(), "0a0b0c0d", b)
        );
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let dir = d.path().to_path_buf();
                let rec = rec.clone();
                std::thread::spawn(move || write_record(&dir, &rec))
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap();
        }
        assert_eq!(read_all(&READER, d.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_leftover_tmp_file_never_blocks_a_writer() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        // The names the next writes would pick first already exist (a writer
        // killed before its rename, in a process that restarts at pid/0).
        for n in 0..3 {
            std::fs::write(tmp_name(d.path(), &rec.id, n), b"{").unwrap();
        }
        let mut n = 0;
        let mut seq = || {
            n += 1;
            n - 1
        };
        let mut revoked = rec.clone();
        revoked.revoked = true;
        write_record_with(d.path(), &revoked, &mut seq).unwrap();
        assert!(find_one(&READER, d.path(), &rec.id).unwrap().revoked);
        // and a failed rename leaves no tmp file of its own behind
        let before = std::fs::read_dir(d.path()).unwrap().count();
        std::fs::remove_file(file_for(d.path(), &rec.id)).unwrap();
        std::fs::create_dir(file_for(d.path(), &rec.id)).unwrap();
        let mut m = 100;
        let mut seq2 = || {
            m += 1;
            m
        };
        assert!(write_record_with(d.path(), &rec, &mut seq2).is_err());
        assert!(!tmp_name(d.path(), &rec.id, 101).exists());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), before);
    }

    #[test]
    fn revoke_proceeds_when_the_lock_is_never_released() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let _held = lock_dir_within(d.path(), Duration::from_secs(1)).unwrap();
        let t = Instant::now();
        let got = revoke_within(&READER, d.path(), &rec.id, 5, Duration::from_millis(200)).unwrap();
        assert!(got.revoked);
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(find_one(&READER, d.path(), &rec.id).unwrap().revoked);
    }

    #[test]
    fn set_comments_refuses_when_the_lock_is_never_released() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let _held = lock_dir_within(d.path(), Duration::from_secs(1)).unwrap();
        let err = set_grants_within(
            &READER,
            d.path(),
            &rec.id,
            &GrantChange {
                comments: Some(true),
                ..Default::default()
            },
            10,
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(err.to_string().contains("cannot lock"), "{err}");
        assert!(!find_one(&READER, d.path(), &rec.id).unwrap().comments);
    }

    #[test]
    fn a_missing_token_directory_is_still_no_such_token() {
        let d = tmp();
        let gone = d.path().join("absent");
        let e = revoke(&READER, &gone, "0a0b0c0d", 1).unwrap_err();
        assert!(e.to_string().contains("no such token id"), "{e}");
        let e = set_comments(&READER, &gone, "0a0b0c0d", true, 1).unwrap_err();
        assert!(e.to_string().contains("no such token id"), "{e}");
        assert!(!gone.exists(), "nothing is created");
    }

    #[test]
    fn a_revoke_waits_for_a_set_in_flight_and_wins() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        // a `set` between its read and its write
        let held = lock_dir_within(d.path(), Duration::from_secs(1)).unwrap();
        let stale = find_one(&READER, d.path(), &rec.id).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = d.path().to_path_buf();
        let id = rec.id.clone();
        let h = std::thread::spawn(move || {
            let r = revoke(&READER, &dir, &id, 5);
            tx.send(r.is_ok()).unwrap();
        });
        // the revocation is still waiting behind the lock
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        let mut stale_grant = stale;
        stale_grant.comments = true;
        write_record(d.path(), &stale_grant).unwrap();
        drop(held);
        assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap());
        h.join().unwrap();
        let stored = find_one(&READER, d.path(), &rec.id).unwrap();
        assert!(stored.revoked, "{stored:?}");
    }

    #[test]
    fn a_lock_file_is_not_a_record() {
        let d = tmp();
        let (_, rec) = issue(&READER, "a", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let before = signature(d.path()).unwrap();
        drop(lock_dir_within(d.path(), Duration::from_secs(1)).unwrap());
        assert!(d.path().join(LOCK_FILE).exists());
        assert_eq!(record_names(d.path()).unwrap().len(), 1);
        assert_eq!(read_all(&READER, d.path()).unwrap().len(), 1);
        assert_eq!(signature(d.path()).unwrap(), before);
    }

    #[test]
    fn shape_check_rejects_wrong_length_prefix_and_alphabet() {
        let (tok, _) = issue(&READER, "x", vec![], 0, 1, false).unwrap();
        assert!(!token_shape_ok(&READER, &tok[..46]));
        assert!(!token_shape_ok(&READER, &format!("{tok}A")));
        assert!(!token_shape_ok(&READER, &tok.replacen("kbr_", "kbx_", 1)));
        assert!(!token_shape_ok(&READER, &format!("{}/", &tok[..46])));
        assert!(!token_shape_ok(&READER, ""));
    }

    #[test]
    fn liveness_respects_expiry_and_revocation() {
        let (_, mut rec) = issue(&READER, "x", vec![], 0, 1000, false).unwrap();
        assert!(rec.is_live(999));
        assert!(!rec.is_live(1000));
        rec.revoked = true;
        assert!(!rec.is_live(1));
    }

    #[test]
    fn write_then_read_round_trips_and_leaves_no_tmp() {
        let d = tmp();
        let (_, rec) = issue(
            &READER,
            "ereader",
            vec!["a".into(), "b".into()],
            5,
            50,
            false,
        )
        .unwrap();
        write_record(d.path(), &rec).unwrap();
        let all = read_all(&READER, d.path()).unwrap();
        assert_eq!(all, vec![rec]);
        let leftovers: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn missing_directory_is_an_empty_store_not_an_error() {
        let d = tmp();
        let store = TokenStore::new(&READER, d.path().join("nope"));
        assert_eq!(store.snapshot().unwrap().len(), 0);
    }

    #[test]
    fn corrupt_record_denies_everything_and_recovers_when_fixed() {
        let d = tmp();
        let (_, good) = issue(&READER, "ok", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &good).unwrap();
        let store = TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::ZERO);
        assert_eq!(store.snapshot().unwrap().len(), 1);
        std::fs::write(d.path().join("deadbeef.json"), b"{ not json").unwrap();
        assert!(store.snapshot().is_none(), "unparsable record => deny all");
        std::fs::remove_file(d.path().join("deadbeef.json")).unwrap();
        assert_eq!(store.snapshot().unwrap().len(), 1, "recovers once repaired");
    }

    #[test]
    fn wrong_id_or_hash_in_a_record_denies_everything() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, 10, false).unwrap();
        let mut lie = rec.clone();
        lie.id = "00000000".into();
        std::fs::write(
            d.path().join(format!("{}.json", rec.id)),
            serde_json::to_vec(&lie).unwrap(),
        )
        .unwrap();
        let store = TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::ZERO);
        assert!(store.snapshot().is_none());
        let mut short = rec.clone();
        short.sha256 = "abc".into();
        std::fs::write(
            d.path().join(format!("{}.json", rec.id)),
            serde_json::to_vec(&short).unwrap(),
        )
        .unwrap();
        assert!(store.snapshot().is_none());
    }

    #[test]
    fn unreadable_directory_denies_everything() {
        let d = tmp();
        // A regular file where the directory should be: read_dir fails with
        // something other than NotFound.
        let f = d.path().join("file");
        std::fs::write(&f, b"x").unwrap();
        let store = TokenStore::with_interval(&READER, f, Duration::ZERO);
        assert!(store.snapshot().is_none());
    }

    #[test]
    fn rename_replace_is_noticed_even_when_size_is_unchanged() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let store = TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::ZERO);
        assert!(!store.snapshot().unwrap()[0].revoked);
        // Same-length rewrite through tmp + rename: `revoked` flips and the
        // size can stay equal only by accident; the inode changes either way.
        let mut flipped = rec.clone();
        flipped.revoked = true;
        write_record(d.path(), &flipped).unwrap();
        assert!(store.snapshot().unwrap()[0].revoked);
    }

    #[test]
    fn the_recheck_interval_is_honoured() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let store =
            TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::from_secs(3600));
        assert!(store.due());
        assert_eq!(store.snapshot().unwrap().len(), 1);
        assert!(!store.due());
        let (_, rec2) = issue(&READER, "two", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &rec2).unwrap();
        assert_eq!(
            store.snapshot().unwrap().len(),
            1,
            "within the interval: cached"
        );
    }

    #[test]
    fn revoke_by_prefix_is_idempotent_and_ambiguity_is_refused() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let r1 = revoke(&READER, d.path(), &rec.id[..4], 77).unwrap();
        assert!(r1.revoked);
        assert_eq!(r1.revoked_at, Some(77));
        let r2 = revoke(&READER, d.path(), &rec.id, 99).unwrap();
        assert_eq!(
            r2.revoked_at,
            Some(77),
            "second revoke does not move the stamp"
        );
        assert!(revoke(&READER, d.path(), "zzzz", 1).is_err());
        assert!(revoke(&READER, d.path(), "", 1).is_err());
    }

    #[test]
    fn a_record_without_the_comments_key_is_read_only_and_round_trips_byte_identically() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec!["a".into()], 0, 10, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let path = d.path().join(format!("{}.json", rec.id));
        let before = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("comments"));
        let all = read_all(&READER, d.path()).unwrap();
        assert!(!all[0].comments);
        write_record(d.path(), &all[0]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn set_comments_flips_the_grant_and_is_idempotent() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        let (r, changed) = set_comments(&READER, d.path(), &rec.id[..4], true, 5).unwrap();
        assert!(r.comments && changed);
        assert!(read_all(&READER, d.path()).unwrap()[0].comments);
        let (_, changed) = set_comments(&READER, d.path(), &rec.id, true, 5).unwrap();
        assert!(!changed);
        let (r, changed) = set_comments(&READER, d.path(), &rec.id, false, 5).unwrap();
        assert!(!r.comments && changed);
        assert!(set_comments(&READER, d.path(), "zzzz", true, 5).is_err());
        assert!(set_comments(&READER, d.path(), "", true, 5).is_err());
        // expired
        assert!(set_comments(&READER, d.path(), &rec.id, true, 1000).is_err());
        // revoked
        revoke(&READER, d.path(), &rec.id, 6).unwrap();
        assert!(set_comments(&READER, d.path(), &rec.id, true, 7).is_err());
        // ambiguous: two records sharing a first hex digit
        let d2 = tmp();
        for _ in 0..40 {
            let (_, r) = issue(&READER, "x", vec![], 0, 1000, false).unwrap();
            write_record(d2.path(), &r).unwrap();
        }
        let all = read_all(&READER, d2.path()).unwrap();
        let first = all[0].id.chars().next().unwrap().to_string();
        if all.iter().filter(|r| r.id.starts_with(&first)).count() > 1 {
            assert!(set_comments(&READER, d2.path(), &first, true, 5).is_err());
        }
    }

    #[test]
    fn reader_user_is_always_a_valid_reserved_username() {
        let long = "x".repeat(70);
        for label in [
            "ereader",
            "Kindle PW",
            "  ",
            "\u{c0}\u{c9}!",
            long.as_str(),
            "a@b",
            "--.a_b.--",
        ] {
            let u = reader_user(label, "3214b89c");
            assert!(crate::identity::username_is_valid(&u), "{label:?} -> {u}");
            assert!(is_reader_user(&u), "{u}");
        }
        assert_eq!(
            reader_user("Kindle PW", "3214b89c"),
            "kindle-pw.3214b89c@reader"
        );
        assert_eq!(reader_user("  ", "3214b89c"), "link.3214b89c@reader");
        // Same label, different token: different author.
        assert_ne!(
            reader_user("Kindle PW", "3214b89c"),
            reader_user("Kindle PW", "6080e713")
        );
        assert_eq!(
            reader_user(&long, "3214b89c").len(),
            40 + 1 + 8 + READER_USER_SUFFIX.len()
        );
        assert!(!is_reader_user("@reader"));
        assert!(!is_reader_user("someone"));
    }

    #[test]
    fn dot_files_and_non_json_are_ignored() {
        let d = tmp();
        let (_, rec) = issue(&READER, "ok", vec![], 0, 10, false).unwrap();
        write_record(d.path(), &rec).unwrap();
        std::fs::write(d.path().join(".half.json.tmp"), b"{").unwrap();
        std::fs::write(d.path().join("notes.txt"), b"hi").unwrap();
        assert_eq!(read_all(&READER, d.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_record_longer_lived_than_the_maximum_denies_everything() {
        let d = tmp();
        let (_, ok) = issue(&READER, "a", vec![], 0, READER.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &ok).unwrap();
        assert!(
            read_all(&READER, d.path()).is_ok(),
            "exactly the maximum is allowed"
        );
        let (_, long) =
            issue(&READER, "b", vec![], 0, READER.max_lifetime_secs + 1, false).unwrap();
        write_record(d.path(), &long).unwrap();
        assert!(read_all(&READER, d.path()).is_err());
        let store =
            TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::from_millis(0));
        assert!(store.snapshot().is_none(), "the store fails closed");
    }

    #[test]
    fn last_used_round_trips_and_a_missing_file_is_empty() {
        let d = tmp();
        assert!(read_last_used(&READER, d.path()).is_empty());
        let mut m = std::collections::BTreeMap::new();
        m.insert("0123abcd".to_string(), 1234_i64);
        write_last_used(&READER, d.path(), &m).unwrap();
        assert_eq!(read_last_used(&READER, d.path()), m);
        std::fs::write(d.path().join(READER.last_used_file), b"{not json").unwrap();
        assert!(read_last_used(&READER, d.path()).is_empty());
    }

    #[test]
    fn family_constants_are_the_documented_ones() {
        assert_eq!(READER.last_used_file, "reader-last-used.json");
        assert_eq!(READER.prefix, "kbr_");
        assert_eq!(READER.schema, "kb-reader-token/1");
        assert_eq!(READER.max_lifetime_secs, 365 * 86_400);
        const { assert!(!READER.strict_created) };
        assert_eq!(GUEST.prefix, "kbg_");
        assert_eq!(GUEST.schema, "kb-guest-token/1");
        assert_eq!(GUEST.max_lifetime_secs, 90 * 86_400);
        const { assert!(GUEST.strict_created) };
        assert_ne!(GUEST.last_used_file, READER.last_used_file);
        assert_eq!(GUEST.prefix.len(), READER.prefix.len());
    }

    #[test]
    fn a_reader_record_without_drop_serialises_with_the_previous_key_order() {
        let (_, rec) = issue(&READER, "ereader", vec!["a".into()], 5, 50, false).unwrap();
        let json = serde_json::to_string(&rec).unwrap();
        assert!(!json.contains("drop"), "{json}");
        assert!(!json.contains("comments"), "{json}");
        let keys: Vec<usize> = [
            "schema",
            "id",
            "label",
            "sha256",
            "kbs",
            "created",
            "expires",
            "revoked",
            "revoked_at",
        ]
        .iter()
        .map(|k| json.find(&format!("\"{k}\"")).unwrap())
        .collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{json}");
        assert!(json.ends_with("\"revoked_at\":null}"), "{json}");
    }

    #[test]
    fn a_guest_token_has_its_own_prefix_and_shape() {
        let (tok, rec) = issue(&GUEST, "muse", vec!["a".into()], 0, 100, true).unwrap();
        assert!(tok.starts_with("kbg_"));
        assert_eq!(tok.len(), TOKEN_LEN);
        assert!(token_shape_ok(&GUEST, &tok));
        assert!(!token_shape_ok(&READER, &tok));
        assert_eq!(rec.schema, "kb-guest-token/1");
        assert!(rec.drop);
        let (rtok, _) = issue(&READER, "x", vec![], 0, 1, false).unwrap();
        assert!(!token_shape_ok(&GUEST, &rtok));
    }

    #[test]
    fn the_sessions_grant_is_guest_only_and_absent_means_false() {
        assert!(issue_with_sessions(&READER, "x", vec![], 0, 10, false, true).is_err());
        let (_, rec) = issue_with_sessions(&GUEST, "x", vec![], 0, 10, false, true).unwrap();
        assert!(rec.sessions && !rec.drop);
        let json = serde_json::to_string(&rec).unwrap();
        assert!(json.contains("\"sessions\":true"), "{json}");
        // A record written before the flag existed reads as false and
        // serialises without the key.
        let (_, old) = issue(&GUEST, "x", vec![], 0, 10, false).unwrap();
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("sessions"), "{json}");
        let back: TokenRecord = serde_json::from_str(&json).unwrap();
        assert!(!back.sessions);
        // A reader record that carries the flag is a parse error.
        let d = tmp();
        let (_, mut r) = issue(&READER, "x", vec![], 0, 10, false).unwrap();
        r.sessions = true;
        write_record(d.path(), &r).unwrap();
        assert!(read_all(&READER, d.path()).is_err(), "reader + sessions");
        // The guest family carries it through the store.
        let d2 = tmp();
        write_record(d2.path(), &rec).unwrap();
        assert!(read_all(&GUEST, d2.path()).unwrap()[0].sessions);
    }

    #[test]
    fn a_reader_token_cannot_be_issued_with_the_drop_grant() {
        assert!(issue(&READER, "x", vec![], 0, 10, true).is_err());
    }

    #[test]
    fn a_record_of_one_family_denies_everything_in_the_others_directory() {
        let d = tmp();
        let (_, r) = issue(&READER, "x", vec![], 0, 10, false).unwrap();
        write_record(d.path(), &r).unwrap();
        let guest = TokenStore::with_interval(&GUEST, d.path().to_path_buf(), Duration::ZERO);
        assert!(guest.snapshot().is_none(), "reader record in a guest store");
        let reader = TokenStore::with_interval(&READER, d.path().to_path_buf(), Duration::ZERO);
        assert_eq!(reader.snapshot().unwrap().len(), 1);

        let d2 = tmp();
        let (_, g) = issue(&GUEST, "x", vec![], 0, 10, false).unwrap();
        write_record(d2.path(), &g).unwrap();
        let reader = TokenStore::with_interval(&READER, d2.path().to_path_buf(), Duration::ZERO);
        assert!(
            reader.snapshot().is_none(),
            "guest record in a reader store"
        );
        let guest = TokenStore::with_interval(&GUEST, d2.path().to_path_buf(), Duration::ZERO);
        assert_eq!(guest.snapshot().unwrap().len(), 1);
    }

    #[test]
    fn each_family_rejects_the_others_grant_flag_at_parse() {
        let d = tmp();
        let (_, mut r) = issue(&READER, "x", vec![], 0, 10, false).unwrap();
        r.drop = true;
        write_record(d.path(), &r).unwrap();
        assert!(read_all(&READER, d.path()).is_err(), "reader + drop");

        let d2 = tmp();
        let (_, mut g) = issue(&GUEST, "x", vec![], 0, 10, true).unwrap();
        g.comments = true;
        write_record(d2.path(), &g).unwrap();
        assert!(read_all(&GUEST, d2.path()).is_err(), "guest + comments");
    }

    #[test]
    fn the_guest_lifetime_cap_is_ninety_days_and_enforced_at_read() {
        let d = tmp();
        let (_, ok) = issue(&GUEST, "a", vec![], 0, GUEST.max_lifetime_secs, false).unwrap();
        write_record(d.path(), &ok).unwrap();
        assert!(read_all(&GUEST, d.path()).is_ok());
        let (_, long) = issue(&GUEST, "b", vec![], 0, GUEST.max_lifetime_secs + 1, false).unwrap();
        write_record(d.path(), &long).unwrap();
        assert!(read_all(&GUEST, d.path()).is_err());
        let store = TokenStore::with_interval(&GUEST, d.path().to_path_buf(), Duration::ZERO);
        assert!(store.snapshot().is_none());
        // 100 days is a fine reader lifetime and an invalid guest one.
        let d2 = tmp();
        let (_, hundred) = issue(&READER, "c", vec![], 0, 100 * 86_400, false).unwrap();
        write_record(d2.path(), &hundred).unwrap();
        assert!(read_all(&READER, d2.path()).is_ok());
    }

    #[test]
    fn a_guest_record_created_in_the_future_is_not_live_but_a_reader_one_is() {
        let now = 1_000_000;
        let (_, rec) = issue(&GUEST, "x", vec![], now + 3600, now + 7200, false).unwrap();
        assert!(!rec.is_live_in(&GUEST, now));
        assert!(rec.is_live_in(&READER, now));
        assert!(rec.is_live(now));
        // Within the skew allowance it is live.
        let (_, near) = issue(&GUEST, "x", vec![], now + 100, now + 7200, false).unwrap();
        assert!(near.is_live_in(&GUEST, now));
        // Expiry still applies under both.
        let (_, dead) = issue(&GUEST, "x", vec![], now - 10, now - 1, false).unwrap();
        assert!(!dead.is_live_in(&GUEST, now));
    }

    #[test]
    fn set_comments_is_refused_for_the_guest_family() {
        let d = tmp();
        let (_, g) = issue(&GUEST, "x", vec![], 0, 1000, false).unwrap();
        write_record(d.path(), &g).unwrap();
        assert!(set_comments(&GUEST, d.path(), &g.id, true, 5).is_err());
        assert!(!read_all(&GUEST, d.path()).unwrap()[0].comments);
    }

    #[test]
    fn guest_attribution_uses_its_own_reserved_suffix() {
        assert_eq!(guest_user("Muse", "1a2b3c4d"), "muse.1a2b3c4d@guest");
        assert!(is_guest_user("muse.1a2b3c4d@guest"));
        assert!(!is_guest_user("@guest"));
        assert!(!is_guest_user("muse.1a2b3c4d@reader"));
        assert!(!is_reader_user("muse.1a2b3c4d@guest"));
        assert!(crate::identity::username_is_valid(&guest_user(
            "  ", "1a2b3c4d"
        )));
        assert_eq!(
            reader_user("Kindle PW", "3214b89c"),
            "kindle-pw.3214b89c@reader"
        );
    }

    #[test]
    fn guest_last_used_lives_in_its_own_file() {
        let d = tmp();
        let mut m = std::collections::BTreeMap::new();
        m.insert("0123abcd".to_string(), 7_i64);
        write_last_used(&GUEST, d.path(), &m).unwrap();
        assert!(d.path().join("guest-last-used.json").exists());
        assert!(read_last_used(&READER, d.path()).is_empty());
        assert_eq!(read_last_used(&GUEST, d.path()), m);
    }
}

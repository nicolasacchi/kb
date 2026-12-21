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
//! reader set` write the flag. A comment written through a link is attributed
//! to [`reader_user`] (`<label>@reader`) and tagged [`READER_COMMENT_TAG`].
//!
//! STORAGE. One small JSON file per token, `<id>.json`, inside the directory
//! `[reader] tokens_dir` names. A directory rather than one file because the
//! CLI (host) and the daemon (often a container) share it by bind mount, and
//! a single bind-mounted file keeps pointing at the OLD inode after an atomic
//! rename, so a revocation would report success while the daemon still
//! honoured the token. The CLI writes tmp + fsync + rename into the same
//! directory; the daemon never writes here.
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

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Schema tag written into every record.
pub const RECORD_SCHEMA: &str = "kb-reader-token/1";
/// Every token starts with this.
pub const TOKEN_PREFIX: &str = "kbr_";
/// Total token length: prefix + 43 base64url characters (32 bytes).
pub const TOKEN_LEN: usize = 47;
/// How often the daemon re-lists the directory at most.
pub const RECHECK: Duration = Duration::from_secs(5);
/// More records than this is treated as a broken directory.
pub const MAX_RECORDS: usize = 5000;
/// The longest `expires - created` a record may carry (365 days).
pub const MAX_LIFETIME_SECS: i64 = 365 * 86_400;
/// File (in the daemon's state directory, NOT the token directory, which the
/// daemon never writes) holding the last time each token id was used.
pub const LAST_USED_FILE: &str = "reader-last-used.json";
/// A record file larger than this is treated as corrupt.
const MAX_RECORD_BYTES: u64 = 64 * 1024;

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
        format!("{slug}{READER_USER_SUFFIX}")
    } else {
        format!("{slug}.{id}{READER_USER_SUFFIX}")
    }
}

/// Does `user` carry the reserved reader-link suffix?
pub fn is_reader_user(user: &str) -> bool {
    user.len() > READER_USER_SUFFIX.len() && user.ends_with(READER_USER_SUFFIX)
}

impl TokenRecord {
    /// Live = not revoked and not yet expired at `now` (unix seconds).
    pub fn is_live(&self, now: i64) -> bool {
        !self.revoked && now < self.expires
    }
}

/// Lowercase hex SHA-256 of `token`.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Cheap shape check done BEFORE hashing: right length, right prefix,
/// base64url alphabet only. A presented value that fails this cannot be a
/// token this module issued.
pub fn token_shape_ok(token: &str) -> bool {
    token.len() == TOKEN_LEN
        && token.starts_with(TOKEN_PREFIX)
        && token[TOKEN_PREFIX.len()..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Mint a fresh token and its record. The caller prints the cleartext once
/// and persists only the record.
pub fn issue(
    label: &str,
    kbs: Vec<String>,
    now: i64,
    expires: i64,
) -> Result<(String, TokenRecord), TokenError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| TokenError::Io(format!("entropy: {e}")))?;
    let token = format!(
        "{TOKEN_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
    );
    let mut id_raw = [0u8; 4];
    getrandom::fill(&mut id_raw).map_err(|e| TokenError::Io(format!("entropy: {e}")))?;
    let rec = TokenRecord {
        schema: RECORD_SCHEMA.to_string(),
        id: hex::encode(id_raw),
        label: label.to_string(),
        sha256: hash_token(&token),
        kbs,
        created: now,
        expires,
        revoked: false,
        revoked_at: None,
        comments: false,
    };
    debug_assert!(token_shape_ok(&token));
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

/// Write `rec` atomically: tmp file (dot-prefixed, so a reader that lists
/// the directory mid-write ignores it), fsync, rename over `<id>.json`.
pub fn write_record(dir: &Path, rec: &TokenRecord) -> Result<(), TokenError> {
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
    let tmp = dir.join(format!(".{}.json.tmp", rec.id));
    let body = serde_json::to_vec_pretty(rec).map_err(|e| TokenError::Io(e.to_string()))?;
    let io = |e: std::io::Error| TokenError::Io(format!("{}: {e}", tmp.display()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)
        .map_err(io)?;
    f.write_all(&body).map_err(io)?;
    f.write_all(b"\n").map_err(io)?;
    f.sync_all().map_err(io)?;
    drop(f);
    std::fs::rename(&tmp, &final_path)
        .map_err(|e| TokenError::Io(format!("{}: {e}", final_path.display())))?;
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
pub fn read_last_used(state_dir: &Path) -> std::collections::BTreeMap<String, i64> {
    std::fs::read(state_dir.join(LAST_USED_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Write the last-use map atomically (tmp + rename) into `state_dir`.
pub fn write_last_used(
    state_dir: &Path,
    map: &std::collections::BTreeMap<String, i64>,
) -> Result<(), TokenError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let io = |e: std::io::Error| TokenError::Io(format!("{}: {e}", state_dir.display()));
    std::fs::create_dir_all(state_dir).map_err(io)?;
    let tmp = state_dir.join(format!(".{LAST_USED_FILE}.tmp"));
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
    std::fs::rename(&tmp, state_dir.join(LAST_USED_FILE)).map_err(io)
}

fn parse_record(file_name: &str, bytes: &[u8]) -> Result<TokenRecord, TokenError> {
    let bad = |why: &str| TokenError::Record {
        file: file_name.to_string(),
        why: why.to_string(),
    };
    let rec: TokenRecord =
        serde_json::from_slice(bytes).map_err(|e| bad(&format!("not valid JSON: {e}")))?;
    if rec.schema != RECORD_SCHEMA {
        return Err(bad("unknown schema"));
    }
    if !id_ok(&rec.id) || format!("{}.json", rec.id) != file_name {
        return Err(bad("id does not match the file name"));
    }
    // The cap on a token's lifetime is enforced HERE, where the daemon reads
    // records, not only by the CLI that normally writes them: a hand-written
    // record with a far-future `expires` must not be honoured.
    if rec.expires.saturating_sub(rec.created) > MAX_LIFETIME_SECS {
        return Err(bad("lifetime is longer than the 365-day maximum"));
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
pub fn read_all(dir: &Path) -> Result<Vec<TokenRecord>, TokenError> {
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
        out.push(parse_record(&name, &bytes)?);
    }
    Ok(out)
}

fn find_one(dir: &Path, id_or_prefix: &str) -> Result<TokenRecord, TokenError> {
    let all = read_all(dir)?;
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
pub fn revoke(dir: &Path, id_or_prefix: &str, now: i64) -> Result<TokenRecord, TokenError> {
    let mut rec = find_one(dir, id_or_prefix)?;
    if !rec.revoked {
        rec.revoked = true;
        rec.revoked_at = Some(now);
        write_record(dir, &rec)?;
    }
    Ok(rec)
}

/// Switch the comments grant of one record (id or unique prefix; same lookup
/// and errors as [`revoke`]). Refuses a revoked or expired record. Returns the
/// record and whether anything changed; rewrites atomically only when it did.
pub fn set_comments(
    dir: &Path,
    id_or_prefix: &str,
    on: bool,
    now: i64,
) -> Result<(TokenRecord, bool), TokenError> {
    let mut rec = find_one(dir, id_or_prefix)?;
    if !rec.is_live(now) {
        return Err(TokenError::Record {
            file: rec.id.clone(),
            why: "token is revoked or expired".into(),
        });
    }
    if rec.comments == on {
        return Ok((rec, false));
    }
    rec.comments = on;
    write_record(dir, &rec)?;
    Ok((rec, true))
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
    dir: PathBuf,
    interval: Duration,
    cache: Mutex<Cache>,
}

impl TokenStore {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_interval(dir, RECHECK)
    }

    pub fn with_interval(dir: PathBuf, interval: Duration) -> Self {
        Self {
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
                tracing::warn!(error = %e, "reader token directory unreadable: denying all");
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
        match read_all(&self.dir) {
            Ok(recs) => {
                let recs = Arc::new(recs);
                c.sig = Some(sig);
                c.outcome = Outcome::Records(Arc::clone(&recs));
                Some(recs)
            }
            Err(e) => {
                tracing::warn!(error = %e, "reader token record unreadable: denying all");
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
        let (tok, rec) = issue("ereader", vec!["a".into()], 100, 200).unwrap();
        assert_eq!(tok.len(), TOKEN_LEN);
        assert!(token_shape_ok(&tok));
        assert_eq!(rec.sha256, hash_token(&tok));
        let json = serde_json::to_string(&rec).unwrap();
        assert!(!json.contains(&tok));
        assert!(!json.contains(&tok[TOKEN_PREFIX.len()..]));
        let (tok2, rec2) = issue("ereader", vec![], 100, 200).unwrap();
        assert_ne!(tok, tok2);
        assert_ne!(rec.id, rec2.id);
    }

    #[test]
    fn shape_check_rejects_wrong_length_prefix_and_alphabet() {
        let (tok, _) = issue("x", vec![], 0, 1).unwrap();
        assert!(!token_shape_ok(&tok[..46]));
        assert!(!token_shape_ok(&format!("{tok}A")));
        assert!(!token_shape_ok(&tok.replacen("kbr_", "kbx_", 1)));
        assert!(!token_shape_ok(&format!("{}/", &tok[..46])));
        assert!(!token_shape_ok(""));
    }

    #[test]
    fn liveness_respects_expiry_and_revocation() {
        let (_, mut rec) = issue("x", vec![], 0, 1000).unwrap();
        assert!(rec.is_live(999));
        assert!(!rec.is_live(1000));
        rec.revoked = true;
        assert!(!rec.is_live(1));
    }

    #[test]
    fn write_then_read_round_trips_and_leaves_no_tmp() {
        let d = tmp();
        let (_, rec) = issue("ereader", vec!["a".into(), "b".into()], 5, 50).unwrap();
        write_record(d.path(), &rec).unwrap();
        let all = read_all(d.path()).unwrap();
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
        let store = TokenStore::new(d.path().join("nope"));
        assert_eq!(store.snapshot().unwrap().len(), 0);
    }

    #[test]
    fn corrupt_record_denies_everything_and_recovers_when_fixed() {
        let d = tmp();
        let (_, good) = issue("ok", vec![], 0, MAX_LIFETIME_SECS).unwrap();
        write_record(d.path(), &good).unwrap();
        let store = TokenStore::with_interval(d.path().to_path_buf(), Duration::ZERO);
        assert_eq!(store.snapshot().unwrap().len(), 1);
        std::fs::write(d.path().join("deadbeef.json"), b"{ not json").unwrap();
        assert!(store.snapshot().is_none(), "unparsable record => deny all");
        std::fs::remove_file(d.path().join("deadbeef.json")).unwrap();
        assert_eq!(store.snapshot().unwrap().len(), 1, "recovers once repaired");
    }

    #[test]
    fn wrong_id_or_hash_in_a_record_denies_everything() {
        let d = tmp();
        let (_, rec) = issue("ok", vec![], 0, 10).unwrap();
        let mut lie = rec.clone();
        lie.id = "00000000".into();
        std::fs::write(
            d.path().join(format!("{}.json", rec.id)),
            serde_json::to_vec(&lie).unwrap(),
        )
        .unwrap();
        let store = TokenStore::with_interval(d.path().to_path_buf(), Duration::ZERO);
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
        let store = TokenStore::with_interval(f, Duration::ZERO);
        assert!(store.snapshot().is_none());
    }

    #[test]
    fn rename_replace_is_noticed_even_when_size_is_unchanged() {
        let d = tmp();
        let (_, rec) = issue("ok", vec![], 0, MAX_LIFETIME_SECS).unwrap();
        write_record(d.path(), &rec).unwrap();
        let store = TokenStore::with_interval(d.path().to_path_buf(), Duration::ZERO);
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
        let (_, rec) = issue("ok", vec![], 0, MAX_LIFETIME_SECS).unwrap();
        write_record(d.path(), &rec).unwrap();
        let store = TokenStore::with_interval(d.path().to_path_buf(), Duration::from_secs(3600));
        assert!(store.due());
        assert_eq!(store.snapshot().unwrap().len(), 1);
        assert!(!store.due());
        let (_, rec2) = issue("two", vec![], 0, MAX_LIFETIME_SECS).unwrap();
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
        let (_, rec) = issue("ok", vec![], 0, MAX_LIFETIME_SECS).unwrap();
        write_record(d.path(), &rec).unwrap();
        let r1 = revoke(d.path(), &rec.id[..4], 77).unwrap();
        assert!(r1.revoked);
        assert_eq!(r1.revoked_at, Some(77));
        let r2 = revoke(d.path(), &rec.id, 99).unwrap();
        assert_eq!(
            r2.revoked_at,
            Some(77),
            "second revoke does not move the stamp"
        );
        assert!(revoke(d.path(), "zzzz", 1).is_err());
        assert!(revoke(d.path(), "", 1).is_err());
    }

    #[test]
    fn a_record_without_the_comments_key_is_read_only_and_round_trips_byte_identically() {
        let d = tmp();
        let (_, rec) = issue("ok", vec!["a".into()], 0, 10).unwrap();
        write_record(d.path(), &rec).unwrap();
        let path = d.path().join(format!("{}.json", rec.id));
        let before = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&before).contains("comments"));
        let all = read_all(d.path()).unwrap();
        assert!(!all[0].comments);
        write_record(d.path(), &all[0]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn set_comments_flips_the_grant_and_is_idempotent() {
        let d = tmp();
        let (_, rec) = issue("ok", vec![], 0, 1000).unwrap();
        write_record(d.path(), &rec).unwrap();
        let (r, changed) = set_comments(d.path(), &rec.id[..4], true, 5).unwrap();
        assert!(r.comments && changed);
        assert!(read_all(d.path()).unwrap()[0].comments);
        let (_, changed) = set_comments(d.path(), &rec.id, true, 5).unwrap();
        assert!(!changed);
        let (r, changed) = set_comments(d.path(), &rec.id, false, 5).unwrap();
        assert!(!r.comments && changed);
        assert!(set_comments(d.path(), "zzzz", true, 5).is_err());
        assert!(set_comments(d.path(), "", true, 5).is_err());
        // expired
        assert!(set_comments(d.path(), &rec.id, true, 1000).is_err());
        // revoked
        revoke(d.path(), &rec.id, 6).unwrap();
        assert!(set_comments(d.path(), &rec.id, true, 7).is_err());
        // ambiguous: two records sharing a first hex digit
        let d2 = tmp();
        for _ in 0..40 {
            let (_, r) = issue("x", vec![], 0, 1000).unwrap();
            write_record(d2.path(), &r).unwrap();
        }
        let all = read_all(d2.path()).unwrap();
        let first = all[0].id.chars().next().unwrap().to_string();
        if all.iter().filter(|r| r.id.starts_with(&first)).count() > 1 {
            assert!(set_comments(d2.path(), &first, true, 5).is_err());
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
        let (_, rec) = issue("ok", vec![], 0, 10).unwrap();
        write_record(d.path(), &rec).unwrap();
        std::fs::write(d.path().join(".half.json.tmp"), b"{").unwrap();
        std::fs::write(d.path().join("notes.txt"), b"hi").unwrap();
        assert_eq!(read_all(d.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_record_longer_lived_than_the_maximum_denies_everything() {
        let d = tmp();
        let (_, ok) = issue("a", vec![], 0, MAX_LIFETIME_SECS).unwrap();
        write_record(d.path(), &ok).unwrap();
        assert!(read_all(d.path()).is_ok(), "exactly the maximum is allowed");
        let (_, long) = issue("b", vec![], 0, MAX_LIFETIME_SECS + 1).unwrap();
        write_record(d.path(), &long).unwrap();
        assert!(read_all(d.path()).is_err());
        let store = TokenStore::with_interval(d.path().to_path_buf(), Duration::from_millis(0));
        assert!(store.snapshot().is_none(), "the store fails closed");
    }

    #[test]
    fn last_used_round_trips_and_a_missing_file_is_empty() {
        let d = tmp();
        assert!(read_last_used(d.path()).is_empty());
        let mut m = std::collections::BTreeMap::new();
        m.insert("0123abcd".to_string(), 1234_i64);
        write_last_used(d.path(), &m).unwrap();
        assert_eq!(read_last_used(d.path()), m);
        std::fs::write(d.path().join(LAST_USED_FILE), b"{not json").unwrap();
        assert!(read_last_used(d.path()).is_empty());
    }
}

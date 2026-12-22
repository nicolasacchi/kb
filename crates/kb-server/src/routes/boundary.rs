//! Floors every link-token surface shares: the `[reader]` Host today, the
//! guest Host next. Each function here answers with a TYPED result, never a
//! `Response`, so a surface keeps its own refusal shape (the reader's one
//! fixed empty 404, the guest's problem+json) while the checks themselves
//! exist exactly once:
//!
//! - budgets: [`KeyedLimiter`], [`client_ip`], [`limiter_key`];
//! - token matching: [`snapshot`] + [`match_token`] (constant-time compare
//!   against every record, a hash honoured only when every record carrying it
//!   is live);
//! - the grant: [`grant`] (the token's own list, within the ceiling, each kb
//!   present and never a memory-scope corpus);
//! - row and file floors: [`visible`], [`normalize`], [`confine`];
//! - search: [`search`], the ONE keyword search a boundary surface may run
//!   (see its doc: a hit is returned only when every query term is in the
//!   row's analysed text after the corpus redaction rules were applied).
//!
//! Moved verbatim from `routes::reader`; behaviour is unchanged.

use crate::middleware::{peer_is_trusted, timing_safe_eq, xff_real_client};
use crate::state::{KbContext, KbHandles};
use axum::http::HeaderMap;
use kb_core::reader_tokens::{Family, TokenRecord, TokenStore};
use kb_core::scrub::OutboundCache;
use kb_core::storage::actor::StorageHandle;
use kb_core::storage::lance::DocSummary;
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fixed-window counter map keyed by a string. Memory is bounded: expired
/// windows are swept amortised, and a map that is still huge after a sweep
/// (an address-rotating flood) is dropped wholesale rather than grown.
pub(crate) struct KeyedLimiter {
    cap: u32,
    window: Duration,
    map: Mutex<HashMap<String, (Instant, u32)>>,
}

impl KeyedLimiter {
    const SWEEP_AT: usize = 4096;
    const HARD_MAX: usize = 16_384;

    pub(crate) fn new(cap: u32, window: Duration) -> Self {
        Self {
            cap,
            window,
            map: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, u32)>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hits recorded for `key` in the current window.
    pub(crate) fn hits(&self, key: &str) -> u32 {
        let m = self.lock();
        match m.get(key) {
            Some((start, n)) if start.elapsed() < self.window => *n,
            _ => 0,
        }
    }

    /// Seconds until `key`'s window ends (at least 1).
    pub(crate) fn retry_after(&self, key: &str) -> u64 {
        let m = self.lock();
        m.get(key)
            .map(|(start, _)| self.window.saturating_sub(start.elapsed()).as_secs().max(1))
            .unwrap_or(1)
    }

    /// Record one hit and return the count including it.
    pub(crate) fn hit(&self, key: &str) -> u32 {
        let mut m = self.lock();
        if m.len() >= Self::SWEEP_AT {
            let w = self.window;
            m.retain(|_, (start, _)| start.elapsed() < w);
            if m.len() >= Self::HARD_MAX {
                m.clear();
            }
        }
        let now = Instant::now();
        let e = m.entry(key.to_string()).or_insert((now, 0));
        if e.0.elapsed() >= self.window {
            *e = (now, 0);
        }
        e.1 = e.1.saturating_add(1);
        e.1
    }

    /// `Ok` and one slot taken, or `Err(retry_after_secs)` when the window
    /// is already full.
    pub(crate) fn consume(&self, key: &str) -> Result<(), u64> {
        if self.hits(key) >= self.cap {
            return Err(self.retry_after(key));
        }
        self.hit(key);
        Ok(())
    }
}

/// The client address used for budgets: the TCP peer, or the real client
/// from `X-Forwarded-For` when (and only when) the peer is a trusted hop.
/// Loopback gets no bypass: a loopback peer is simply a client.
pub(crate) fn client_ip(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted: &[IpAddr],
) -> Option<IpAddr> {
    let peer = peer?;
    if peer_is_trusted(Some(peer), trusted) {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(real) = xff_real_client(xff, trusted) {
                return Some(real);
            }
        }
    }
    Some(peer)
}

/// Budget key: an IPv6 address collapses to its /64 so rotating within a
/// delegated prefix does not mint fresh budgets.
pub(crate) fn limiter_key(ip: Option<IpAddr>) -> String {
    // An IPv4 peer on a dual-stack socket arrives as `::ffff:a.b.c.d`; without
    // this every such client would share one /64 bucket.
    match ip.map(|i| i.to_canonical()) {
        None => "unknown".to_string(),
        Some(IpAddr::V4(v4)) => v4.to_string(),
        Some(IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// The store's records, or `None` when the store must deny everything. The
/// store re-stats its directory at most every few seconds; that touches the
/// filesystem, so hop off the async worker when due.
pub(crate) async fn snapshot(store: &Arc<TokenStore>) -> Option<Arc<Vec<TokenRecord>>> {
    let store = Arc::clone(store);
    if store.due() {
        // A panicked or cancelled task is `None`: deny, never allow.
        tokio::task::spawn_blocking(move || store.snapshot())
            .await
            .unwrap_or_default()
    } else {
        store.snapshot()
    }
}

/// What a presented token hash matched.
pub(crate) enum TokenMatch<'a> {
    /// Matched, and every record carrying the hash is live.
    Live(&'a TokenRecord),
    /// Matched a record that is revoked, expired or (for a strict family)
    /// created in the future, or a hash carried by more than one record of
    /// which one is dead.
    Dead(&'a TokenRecord),
    /// Matched nothing.
    Unknown,
}

/// Constant-time compare of `presented` (a `reader_tokens::hash_token`
/// value) against EVERY stored hash; no early exit, so the time taken does not
/// depend on which record (if any) matched. Two records with the same hash are
/// only honoured when BOTH are live.
pub(crate) fn match_token<'a>(
    records: &'a [TokenRecord],
    family: &Family,
    presented: &str,
    now: i64,
) -> TokenMatch<'a> {
    let mut matched: Option<&TokenRecord> = None;
    let mut all_live = true;
    for rec in records.iter() {
        if timing_safe_eq(presented, &rec.sha256) {
            all_live &= rec.is_live_in(family, now);
            matched = Some(rec);
        }
    }
    match matched {
        Some(r) if all_live => TokenMatch::Live(r),
        Some(r) => TokenMatch::Dead(r),
        None => TokenMatch::Unknown,
    }
}

/// A kb a token's grant covers, with its live context.
pub(crate) struct Granted<'a> {
    pub(crate) name: String,
    pub(crate) ctx: &'a KbContext,
}

/// The names `kbs` keeps once cut to the ceiling `allowed` and deduplicated
/// (first occurrence wins).
fn allowed_names(kbs: &[String], allowed: &BTreeSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for name in kbs {
        if !allowed.contains(name) || !seen.insert(name.clone()) {
            continue;
        }
        out.push(name.clone());
    }
    out
}

/// The grant: the token's own list, within the ceiling, each kb present and
/// not an agent-memory corpus, sorted by name. A valid token that grants
/// nothing right now is an empty vector; the caller answers it like any other
/// miss.
pub(crate) fn grant<'a>(
    kbs: &[String],
    allowed: &BTreeSet<String>,
    state: &'a KbHandles,
) -> Vec<Granted<'a>> {
    let mut grant: Vec<Granted<'a>> = Vec::new();
    for name in &allowed_names(kbs, allowed) {
        if let Some((_, ctx)) = state.kbs.iter().find(|(k, _)| k.as_str() == name) {
            if ctx.memory_scope.is_none() {
                grant.push(Granted {
                    name: name.clone(),
                    ctx,
                });
            }
        }
    }
    grant.sort_by(|a, b| a.name.cmp(&b.name));
    grant
}

/// May a row be shown? Defence in depth beside the corpus grant: a row in a
/// memory category is never shown even inside a granted corpus.
pub(crate) fn visible(doc: &DocSummary) -> bool {
    !doc.kb_category
        .as_deref()
        .is_some_and(|c| c.starts_with("memory"))
}

/// How many candidates a boundary search examines per hit it may return, and
/// the most it ever examines.
const CANDIDATES_PER_HIT: usize = 5;
const MAX_CANDIDATES: usize = 100;

/// What a boundary search found.
#[derive(Debug, Default)]
pub(crate) struct BoundaryHits {
    /// The visible rows whose text justifies the query, in the index's order,
    /// at most `limit`.
    pub(crate) hits: Vec<DocSummary>,
    /// At least one visible candidate was refused: its text, with the corpus
    /// rules applied, does not contain every query term. A surface that keeps
    /// the query text anywhere must not keep it when this is true.
    pub(crate) dropped: bool,
    /// The corpus rules would rewrite the query itself, so no search ran at
    /// all.
    pub(crate) probing: bool,
}

/// The ONE keyword search a boundary surface (the `[reader]` Host, the guest
/// Host) may run. `q` is the already-cleaned query.
///
/// The index is built over the raw text and redaction only shapes what is
/// shown, so a plain BM25 hit list confirms text the surface withholds: a term
/// that lives only in a kb-prompt, or a guess at a redacted value in a spelling
/// the rule's regex does not rewrite. This answers only from text the caller
/// could read: a row is returned only when every term of the analysed query is
/// among the analysed terms of its title, body, headings and code AFTER the
/// corpus `[outbound]` rules were applied, and never because of the `prompt`
/// column. The analyzer is the index's own (`kb_core::boundary_search`).
///
/// Order: a query the rules would rewrite runs no search (`probing`); the FTS
/// index is ensured; up to `limit * 5` (at most 100) candidates come back from
/// an exact match with their text; rows that are not [`visible`] are dropped;
/// the rest are justified on a blocking thread, in the index's order, until
/// `limit` are kept. No typo tolerance: every term must appear as a word.
///
/// Stated limits: among the hits the ORDER is the index's, so it still reflects
/// raw term counts (presence is the property, order is not); with more than
/// the candidate cap matching, which rows are examined is the index's choice;
/// and the check is against the indexed text with the rules applied, not the
/// converted read text.
///
/// `Err` is a storage or task failure; the caller maps it to its own
/// "unavailable".
pub(crate) async fn search(
    ctx: &KbContext,
    q: &str,
    limit: usize,
) -> kb_core::Result<BoundaryHits> {
    search_in(&ctx.storage, ctx.outbound.clone(), q, limit).await
}

async fn search_in(
    storage: &StorageHandle,
    rules: Option<Arc<OutboundCache>>,
    q: &str,
    limit: usize,
) -> kb_core::Result<BoundaryHits> {
    if kb_core::reader_html::redact_text(q, rules.as_deref()) != q {
        return Ok(BoundaryHits {
            probing: true,
            ..BoundaryHits::default()
        });
    }
    if q.is_empty() || limit == 0 {
        return Ok(BoundaryHits::default());
    }
    // A query the index's analyzer reduces to nothing (stop words, bare
    // punctuation) justifies no row, so it never reaches the index.
    let mut analyzer = kb_core::boundary_search::Analyzer::new()?;
    let terms = analyzer.query_terms(q);
    if terms.is_empty() {
        return Ok(BoundaryHits::default());
    }
    storage.ensure_fts_index().await?;
    let asked = limit.saturating_mul(CANDIDATES_PER_HIT).min(MAX_CANDIDATES);
    let candidates = storage
        .boundary_candidates(q.to_string(), asked as u32)
        .await?;
    tokio::task::spawn_blocking(move || -> kb_core::Result<BoundaryHits> {
        let mut out = BoundaryHits::default();
        for c in candidates.into_iter().filter(|c| visible(&c.summary)) {
            if out.hits.len() >= limit {
                break;
            }
            if kb_core::boundary_search::justified(&mut analyzer, &terms, &c, rules.as_deref()) {
                out.hits.push(c.summary);
            } else {
                out.dropped = true;
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| kb_core::Error::Storage(format!("boundary search task: {e}")))?
}

/// Lexically normalise `p` (no filesystem access): drop `.`, resolve `..`,
/// refuse an absolute or prefix component.
pub(crate) fn normalize(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => out.push(c.as_os_str()),
        }
    }
    Some(out)
}

/// A stored path proven to sit inside its kb's source root.
pub(crate) struct Confined {
    pub(crate) canon: PathBuf,
    pub(crate) meta: std::fs::Metadata,
}

/// The stored path cannot be shown: it does not resolve, resolves outside the
/// source root, or is not a regular file. Callers map every case to their one
/// "not found" answer.
#[derive(Debug)]
pub(crate) struct NotConfined;

/// Confine a row's stored path to the kb's source root: the path is
/// canonicalised again here (so a symlink swapped in after indexing, or a row
/// pointing elsewhere, cannot walk out), inside `source_path`, and a regular
/// file.
pub(crate) async fn confine(source_path: &Path, row_path: &str) -> Result<Confined, NotConfined> {
    let Ok(canon) = tokio::fs::canonicalize(row_path).await else {
        return Err(NotConfined);
    };
    if !canon.starts_with(source_path) {
        return Err(NotConfined);
    }
    let Ok(meta) = tokio::fs::metadata(&canon).await else {
        return Err(NotConfined);
    };
    if !meta.is_file() {
        return Err(NotConfined);
    }
    Ok(Confined { canon, meta })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use kb_core::reader_tokens;

    #[test]
    fn limiter_blocks_at_the_cap_and_isolates_keys() {
        let l = KeyedLimiter::new(3, Duration::from_secs(60));
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_err());
        assert!(l.consume("b").is_ok(), "another key has its own window");
        assert_eq!(l.hits("a"), 3);
    }

    #[test]
    fn limiter_window_expires() {
        // A window wide enough that a loaded CI box cannot expire it between
        // the two consumes, and a sleep comfortably past it.
        let l = KeyedLimiter::new(1, Duration::from_millis(1500));
        assert!(l.consume("a").is_ok());
        assert!(l.consume("a").is_err());
        std::thread::sleep(Duration::from_millis(1700));
        assert!(l.consume("a").is_ok());
    }

    #[test]
    fn client_ip_trusts_xff_only_from_a_trusted_peer() {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        let proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let outsider: IpAddr = "198.51.100.7".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        assert_eq!(
            client_ip(Some(proxy), &h, &[proxy]),
            Some("203.0.113.9".parse().unwrap())
        );
        // An untrusted peer's XFF is ignored.
        assert_eq!(client_ip(Some(outsider), &h, &[proxy]), Some(outsider));
        // A loopback peer is ALWAYS a trusted hop (`peer_is_trusted`: the
        // same-host reverse proxy), so its XFF IS read and the walk returns
        // the first non-loopback, non-trusted entry from the right.
        assert_eq!(
            client_ip(Some(loopback), &h, &[proxy]),
            Some("203.0.113.9".parse().unwrap())
        );
        // With no XFF header there is nothing to read: the peer itself.
        assert_eq!(
            client_ip(Some(loopback), &HeaderMap::new(), &[]),
            Some(loopback)
        );
        // A missing peer fails closed.
        assert_eq!(client_ip(None, &h, &[proxy]), None);
    }

    #[test]
    fn limiter_keys_collapse_a_v6_prefix() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::9".parse().unwrap();
        let c: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(limiter_key(Some(a)), limiter_key(Some(b)));
        assert_ne!(limiter_key(Some(a)), limiter_key(Some(c)));
        assert_eq!(limiter_key(None), "unknown");
        let v4: IpAddr = "203.0.113.9".parse().unwrap();
        assert_eq!(limiter_key(Some(v4)), "203.0.113.9");
        // An IPv4 peer on a dual-stack socket keys as the IPv4 address, not
        // as one shared `0:0:0:0::/64` bucket.
        let mapped: IpAddr = "::ffff:203.0.113.9".parse().unwrap();
        assert_eq!(limiter_key(Some(mapped)), "203.0.113.9");
        let other: IpAddr = "::ffff:203.0.113.10".parse().unwrap();
        assert_ne!(limiter_key(Some(mapped)), limiter_key(Some(other)));
    }

    #[test]
    fn normalize_resolves_dots_and_refuses_escaping_the_root() {
        assert_eq!(
            normalize(Path::new("a/b/../c/./d")),
            Some(PathBuf::from("a/c/d"))
        );
        assert_eq!(normalize(Path::new("../x")), None);
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn grant_names_drop_kbs_outside_the_ceiling_and_collapse_duplicates() {
        let allowed: BTreeSet<String> = names(&["a", "b"]).into_iter().collect();
        assert_eq!(
            allowed_names(&names(&["b", "x", "a", "b", "a"]), &allowed),
            names(&["b", "a"])
        );
        assert!(allowed_names(&names(&["x"]), &allowed).is_empty());
        assert!(allowed_names(&[], &allowed).is_empty());
    }

    fn row(category: Option<&str>) -> DocSummary {
        DocSummary {
            kb_category: category.map(str::to_string),
            ..DocSummary::default()
        }
    }

    #[test]
    fn visible_hides_every_memory_category_row() {
        assert!(visible(&row(None)));
        assert!(visible(&row(Some("note"))));
        assert!(!visible(&row(Some("memory"))));
        assert!(!visible(&row(Some("memory-session"))));
        assert!(!visible(&row(Some("memory-kb"))));
    }

    fn rec(hash_of: &str, created: i64, expires: i64, revoked: bool) -> TokenRecord {
        let (_, mut r) =
            reader_tokens::issue(&reader_tokens::GUEST, "t", vec![], created, expires, false)
                .unwrap();
        r.sha256 = reader_tokens::hash_token(hash_of);
        r.revoked = revoked;
        r
    }

    #[test]
    fn match_token_is_live_dead_or_unknown_and_a_shared_hash_needs_every_record_live() {
        let now = 1_000_000;
        let fam = &reader_tokens::READER;
        let h = |s: &str| reader_tokens::hash_token(s);
        let live = rec("live", now - 10, now + 1000, false);
        let revoked = rec("revoked", now - 10, now + 1000, true);
        let expired = rec("expired", now - 100, now - 1, false);
        let all = vec![live.clone(), revoked, expired];
        assert!(matches!(
            match_token(&all, fam, &h("live"), now),
            TokenMatch::Live(r) if r.id == live.id
        ));
        assert!(matches!(
            match_token(&all, fam, &h("revoked"), now),
            TokenMatch::Dead(_)
        ));
        assert!(matches!(
            match_token(&all, fam, &h("expired"), now),
            TokenMatch::Dead(_)
        ));
        assert!(matches!(
            match_token(&all, fam, &h("nobody"), now),
            TokenMatch::Unknown
        ));
        assert!(matches!(
            match_token(&[], fam, &h("live"), now),
            TokenMatch::Unknown
        ));
        // The same hash on a live and a dead record: dead wins, in either order.
        let twin_dead = rec("live", now - 100, now - 1, false);
        for pair in [
            vec![live.clone(), twin_dead.clone()],
            vec![twin_dead, live.clone()],
        ] {
            assert!(matches!(
                match_token(&pair, fam, &h("live"), now),
                TokenMatch::Dead(_)
            ));
        }
    }

    #[test]
    fn match_token_applies_the_families_liveness_rule() {
        let now = 1_000_000;
        let future = rec("f", now + 3600, now + 7200, false);
        let h = reader_tokens::hash_token("f");
        assert!(matches!(
            match_token(
                std::slice::from_ref(&future),
                &reader_tokens::GUEST,
                &h,
                now
            ),
            TokenMatch::Dead(_)
        ));
        assert!(matches!(
            match_token(
                std::slice::from_ref(&future),
                &reader_tokens::READER,
                &h,
                now
            ),
            TokenMatch::Live(_)
        ));
    }

    #[tokio::test]
    async fn confine_refuses_escapes_missing_files_and_directories() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("src")).unwrap();
        let src = root.path().join("src").canonicalize().unwrap();
        std::fs::write(src.join("in.md"), "x").unwrap();
        std::fs::create_dir_all(src.join("sub")).unwrap();
        let outside = root.path().join("out.md");
        std::fs::write(&outside, "y").unwrap();
        std::os::unix::fs::symlink(&outside, src.join("link.md")).unwrap();

        let ok = confine(&src, src.join("in.md").to_str().unwrap()).await;
        assert!(ok.is_ok());
        assert!(confine(&src, outside.to_str().unwrap()).await.is_err());
        assert!(confine(&src, src.join("link.md").to_str().unwrap())
            .await
            .is_err());
        assert!(confine(&src, src.join("sub").to_str().unwrap())
            .await
            .is_err());
        assert!(confine(&src, src.join("nope.md").to_str().unwrap())
            .await
            .is_err());
    }

    // ---- the search floor -------------------------------------------------

    use kb_core::config::{OutboundSection, RegexRule};
    use kb_core::storage::actor::StorageActor;
    use kb_core::storage::schema::Doc;

    fn secret_rule() -> Option<Arc<OutboundCache>> {
        OutboundCache::from_section(&OutboundSection {
            strip_kb_prompt: false,
            redactions: vec![RegexRule {
                pattern: r"SECRET-\d+".to_string(),
                replacement: "[redacted]".to_string(),
            }],
        })
    }

    fn doc(id: &str, title: &str, body: &str) -> Doc {
        let mut d = Doc::placeholder(id, format!("/tmp/{id}.html"));
        d.title = title.into();
        d.body = body.into();
        d
    }

    async fn floor_fixture() -> (StorageHandle, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let h = StorageActor::spawn(tmp.path().join("lance"), tmp.path().join("index.db"), None)
            .await
            .unwrap();
        let mut memory = doc("m", "Memory row", "a gardenia note about zebra");
        memory.kb_category = Some("memory-note".into());
        h.upsert_docs(vec![
            doc("a", "Plain", "The key is SECRET-123456 and a quokka."),
            doc("b", "Garden", "A secret garden with a quokka."),
            doc("c", "Other", "Nothing relevant here at all."),
            memory,
        ])
        .await
        .unwrap();
        (h, tmp)
    }

    /// The hit ids, sorted: the index's order is not what these tests pin.
    fn ids(h: &BoundaryHits) -> Vec<&str> {
        let mut v: Vec<&str> = h.hits.iter().map(|d| d.id.as_str()).collect();
        v.sort_unstable();
        v
    }

    #[tokio::test]
    async fn floor_reports_dropped_when_a_visible_candidate_was_refused() {
        let (h, _t) = floor_fixture().await;
        // `secret` is raw-indexed in both `a` (inside the span) and `b`
        // (plain prose). Only `b` is justified; `a` was refused.
        let r = search_in(&h, secret_rule(), "secret", 10).await.unwrap();
        assert_eq!(ids(&r), ["b"]);
        assert!(r.dropped, "a refused candidate must be reported");
        assert!(!r.probing);
        // Only a refused row sets it: both rows of `quokka` are justified.
        let r = search_in(&h, secret_rule(), "quokka", 10).await.unwrap();
        assert_eq!(ids(&r), ["a", "b"]);
        assert!(!r.dropped && !r.probing, "{r:?}");
    }

    #[tokio::test]
    async fn floor_reports_probing_for_a_query_the_rules_rewrite_and_searches_nothing() {
        let (h, _t) = floor_fixture().await;
        let r = search_in(&h, secret_rule(), "SECRET-123456", 10)
            .await
            .unwrap();
        assert!(r.probing);
        assert!(r.hits.is_empty() && !r.dropped, "{r:?}");
    }

    #[tokio::test]
    async fn floor_reports_neither_flag_for_an_ordinary_query() {
        let (h, _t) = floor_fixture().await;
        let r = search_in(&h, secret_rule(), "garden", 10).await.unwrap();
        assert_eq!(ids(&r), ["b"]);
        assert!(!r.dropped && !r.probing, "{r:?}");
        // No rules at all: the same word is an ordinary hit on both rows.
        let r = search_in(&h, None, "secret", 10).await.unwrap();
        assert_eq!(ids(&r), ["a", "b"]);
        assert!(!r.dropped && !r.probing, "{r:?}");
    }

    #[tokio::test]
    async fn floor_never_returns_a_memory_row_and_does_not_count_it_as_dropped() {
        let (h, _t) = floor_fixture().await;
        let r = search_in(&h, None, "zebra", 10).await.unwrap();
        assert!(r.hits.is_empty(), "{r:?}");
        assert!(!r.dropped, "an invisible row is not a refused candidate");
    }

    #[tokio::test]
    async fn floor_stop_word_only_and_empty_queries_return_nothing_without_error() {
        let (h, _t) = floor_fixture().await;
        for q in ["the and of", "", "!!!"] {
            let r = search_in(&h, secret_rule(), q, 10).await.unwrap();
            assert!(r.hits.is_empty() && !r.probing, "`{q}`: {r:?}");
        }
    }

    #[tokio::test]
    async fn floor_keeps_at_most_limit_hits() {
        let (h, _t) = floor_fixture().await;
        let r = search_in(&h, None, "quokka", 1).await.unwrap();
        assert_eq!(r.hits.len(), 1);
    }
}

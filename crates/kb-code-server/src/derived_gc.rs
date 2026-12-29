//! Cleanup of the derived data (symbols, highlights, occurrences, …) of file
//! versions nobody uses any more.
//!
//! Derived rows are keyed by the content of a file and stay when the file
//! changes or goes away (ADR-2), so that a branch switch extracts nothing
//! again. Nothing else ever removed them, so every saved version of a file
//! stayed for good. This pass deletes the rows of a blob that has been unused
//! for [`KEEP_SECS`]. A blob is in use while
//!
//! * a `files` row of any repo points at it, or
//! * it is in a tree the daemon can be asked about without a checkout: a
//!   patchset or base of a review, the tip of a local branch, or `HEAD`.
//!
//! Rows that are deleted too early cost one extraction when the content comes
//! back to a working tree. They are not made for a file that is only read at
//! a commit, hence the second rule.
//!
//! # Shape
//!
//! The rules of the other sweeps (`lanes::gc`): never on the way to the bind,
//! and in pages, because the store has one connection. Each page is a short
//! transaction followed by a pause at least as long. A pass that is cut off
//! has deleted some blobs completely and the others not at all.
//!
//! When a blob became unused is kept in a file beside the database. It is not
//! a table, for the reason `lib::SALT_SWEEP_MARKER` gives: a migration would
//! make the volume unreadable for the previous binary. Losing the file only
//! starts the time over.
//!
//! The database file does not shrink: SQLite reuses the freed pages, so it
//! stops growing. `kb-code shrink` makes it smaller, with the daemon stopped.

use crate::config::RepoEntry;
use crate::git::roots::GitCtx;
use crate::history::run_git_raw;
use crate::store::{Store, StoreBlocking};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a blob must be unused before its rows are deleted.
const KEEP_SECS: i64 = 14 * 86_400;
/// The boot walk, which brings blobs back into use, goes first.
const FIRST_PASS_AFTER: Duration = Duration::from_secs(600);
const INTERVAL: Duration = Duration::from_secs(6 * 3600);
/// Blobs one page looks at.
const SCAN_PAGE: usize = 128;
/// Blobs and rows after which one deleting page ends. A blob is never split,
/// so a page can pass the row limit by the rows of one file.
const DELETE_BLOBS: usize = 16;
const DELETE_ROWS: usize = 4000;
const MIN_PAUSE: Duration = Duration::from_millis(50);
/// Commits one `git rev-list` lists the trees of. Bounds its output.
const COMMITS_PER_GIT: usize = 64;

const LEDGER_FILE: &str = "unused-blobs.tsv";

/// Blob to the unix second at which a pass first saw it unused. A blob that is
/// in use, by either rule of the module doc, is not in it.
type Ledger = HashMap<String, i64>;

/// Never awaited by `bind_and_spawn`.
pub fn spawn(store: Arc<Store>, repos: Vec<RepoEntry>, state_dir: PathBuf) {
    tokio::spawn(async move {
        let ledger = state_dir.join(LEDGER_FILE);
        tokio::time::sleep(FIRST_PASS_AFTER).await;
        loop {
            let now = chrono::Utc::now().timestamp();
            match run_pass(&store, &repos, &ledger, now).await {
                Ok(PassReport { blobs: 0, .. }) => {}
                Ok(report) => tracing::info!(
                    blobs = report.blobs,
                    rows = report.rows,
                    still_waiting = report.waiting,
                    "kb-code: deleted the derived data of unused file versions",
                ),
                Err(e) => tracing::warn!(
                    error = %format!("{e:#}"),
                    "kb-code: cleanup of unused derived data stopped; the next pass tries again",
                ),
            }
            tokio::time::sleep(INTERVAL).await;
        }
    });
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PassReport {
    /// Blobs whose rows were deleted.
    blobs: usize,
    rows: usize,
    /// Unused blobs that are not old enough yet.
    waiting: usize,
}

async fn run_pass(
    store: &Arc<Store>,
    repos: &[RepoEntry],
    ledger_path: &Path,
    now: i64,
) -> anyhow::Result<PassReport> {
    let mut unused = scan(store).await?;
    // Before the ledger is written, and for the young ones too: the time
    // starts when the last branch or review lets a blob go.
    if !unused.is_empty() {
        let kept = in_pinned_trees(store, repos, &unused).await?;
        unused.retain(|blob| !kept.contains(blob));
    }
    let path = ledger_path.to_path_buf();
    let ledger = crate::exec::spawn_blocking(move || -> anyhow::Result<Ledger> {
        let ledger = updated(&read_ledger(&path), unused, now);
        write_ledger(&path, &ledger)?;
        Ok(ledger)
    })
    .await??;

    let total = ledger.len();
    let mut due: Vec<String> = ledger
        .into_iter()
        .filter(|(_, since)| now - since >= KEEP_SECS)
        .map(|(blob, _)| blob)
        .collect();
    due.sort_unstable();
    let mut report = PassReport {
        waiting: total - due.len(),
        ..PassReport::default()
    };
    while !due.is_empty() {
        let started = Instant::now();
        let page: Vec<String> = due.iter().take(DELETE_BLOBS).cloned().collect();
        let page = store
            .run_blocking(move |store| store.delete_unused_blobs(&page, DELETE_ROWS))
            .await?;
        due.drain(..page.visited);
        report.blobs += page.blobs;
        report.rows += page.rows;
        tokio::time::sleep(started.elapsed().max(MIN_PAUSE)).await;
    }
    Ok(report)
}

/// Every blob with derived rows that no `files` row points at.
async fn scan(store: &Arc<Store>) -> anyhow::Result<Vec<String>> {
    let mut unused = Vec::new();
    let mut after = String::new();
    loop {
        let started = Instant::now();
        let from = after.clone();
        let (found, next) = store
            .run_blocking(move |store| store.unused_blobs_page(&from, SCAN_PAGE))
            .await?;
        unused.extend(found);
        match next {
            Some(next) => after = next,
            None => return Ok(unused),
        }
        tokio::time::sleep(started.elapsed().max(MIN_PAUSE)).await;
    }
}

/// `old` with the blobs that are unused now, each since it was first seen.
fn updated(old: &Ledger, unused: Vec<String>, now: i64) -> Ledger {
    let since = |blob: &str| old.get(blob).map_or(now, |since| now.min(*since));
    unused
        .into_iter()
        .map(|blob| {
            let since = since(&blob);
            (blob, since)
        })
        .collect()
}

/// One `<blob>\t<unix second>` per line. A line that does not parse is as good
/// as missing.
fn read_ledger(path: &Path) -> Ledger {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let entries = text.lines().filter_map(|line| line.split_once('\t'));
    entries
        .filter_map(|(blob, since)| Some((blob.to_string(), since.parse().ok()?)))
        .collect()
}

fn write_ledger(path: &Path, ledger: &Ledger) -> std::io::Result<()> {
    let text: String = ledger
        .iter()
        .map(|(blob, since)| format!("{blob}\t{since}\n"))
        .collect();
    let new = path.with_extension("tmp");
    std::fs::write(&new, text)?;
    std::fs::rename(new, path)
}

/// The ones of `blobs` in a tree that is still asked about (module doc). An
/// error when git cannot tell for one of `repos`: then nothing may be deleted.
/// A repo that was missing when the daemon started is not in `repos`, so its
/// versions are kept only by the time limit. Commits that are in no object store protect nothing, since their
/// files cannot be read either.
async fn in_pinned_trees(
    store: &Arc<Store>,
    repos: &[RepoEntry],
    blobs: &[String],
) -> anyhow::Result<HashSet<String>> {
    let wanted: Arc<HashSet<String>> = Arc::new(blobs.iter().cloned().collect());
    let mut kept = HashSet::new();
    for repo in repos {
        let (store, entry) = (store.clone(), repo.clone());
        let (root, commits) = crate::exec::spawn_blocking(move || -> anyhow::Result<_> {
            let ctx = GitCtx::for_entry(&store, &entry);
            if ctx.is_fallback() && store.store_for_repo_name(&entry.name)?.is_some() {
                // Its commits would look like lost ones.
                anyhow::bail!("the review store of {} is not ready", entry.name);
            }
            // The work tree sees the objects of the review store too.
            let root = ctx.bridged_work_tree();
            let mut tips = run_git_raw(
                &root,
                &["for-each-ref", "--format=%(objectname)", "refs/heads"],
            )?;
            // It can be detached. It has no commit in a repo without any,
            // which git reports as a failure.
            tips.extend(run_git_raw(&root, &["rev-parse", "HEAD"]).unwrap_or_default());
            let mut commits: HashSet<String> = String::from_utf8_lossy(&tips)
                .lines()
                .map(str::to_string)
                .collect();
            for (_, _, tip, base, base_tip) in store.patchsets_for_repos(&[entry.name])? {
                commits.extend([tip, base]);
                commits.extend(base_tip);
            }
            commits.retain(|sha| sha.bytes().all(|b| b.is_ascii_hexdigit()));
            Ok((root, commits.into_iter().collect::<Vec<_>>()))
        })
        .await??;
        for page in commits.chunks(COMMITS_PER_GIT) {
            let (root, page, wanted) = (root.clone(), page.to_vec(), wanted.clone());
            let found = crate::exec::spawn_blocking(move || {
                let mut args = vec![
                    "rev-list",
                    "--objects",
                    "--no-object-names",
                    "--no-walk",
                    "--ignore-missing",
                    "--missing=allow-any",
                ];
                args.extend(page.iter().map(String::as_str));
                run_git_raw(&root, &args).map(|listed| -> Vec<String> {
                    let listed = String::from_utf8_lossy(&listed);
                    let found = listed.lines().filter(|id| wanted.contains(*id));
                    found.map(str::to_string).collect()
                })
            })
            .await??;
            kept.extend(found);
        }
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::RUST;

    const DAY: i64 = 86_400;

    struct Fixture {
        tmp: tempfile::TempDir,
        store: Arc<Store>,
        repo: RepoEntry,
        repo_id: i64,
    }

    impl Fixture {
        /// A repo with one commit on `main` that holds `a.rs`.
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("repo");
            std::fs::create_dir(&root).unwrap();
            let store = Arc::new(Store::open(&tmp.path().join("index.db")).unwrap());
            let repo_id = store.upsert_repo("r", root.to_str().unwrap()).unwrap();
            let repo = RepoEntry {
                name: "r".to_string(),
                path: root,
                projects: Vec::new(),
            };
            let fixture = Self {
                tmp,
                store,
                repo,
                repo_id,
            };
            fixture.git(&["init", "-q", "-b", "main"]);
            fixture.commit("fn a() {}\n");
            fixture
        }

        fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&self.repo.path)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        /// Commit `a.rs` with this content and return the commit.
        fn commit(&self, content: &str) -> String {
            std::fs::write(self.repo.path.join("a.rs"), content).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "c"]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// Index `content` as `path`, as a save of the file does.
        fn index(&self, path: &str, content: &str) -> (String, bool) {
            let blob = crate::ingest::git_blob_hash(content.as_bytes());
            let outcome = crate::ingest::index_file(
                &self.store,
                self.repo_id,
                path,
                content.as_bytes(),
                &blob,
                true,
                false,
                &crate::comments::KeywordSet::defaults(),
            )
            .unwrap();
            (blob, outcome.cache_hit)
        }

        fn has_symbols(&self, blob: &str) -> bool {
            self.store.has_symbols(blob, RUST.symbol_salt).unwrap()
        }

        async fn pass(&self, now: i64) -> anyhow::Result<PassReport> {
            let ledger = self.tmp.path().join(LEDGER_FILE);
            run_pass(&self.store, std::slice::from_ref(&self.repo), &ledger, now).await
        }
    }

    #[tokio::test]
    async fn a_version_unused_for_long_enough_is_deleted_and_extracted_again_when_it_returns() {
        let f = Fixture::new();
        let (old, _) = f.index("b.rs", "fn one() {}\n");
        let (new, _) = f.index("b.rs", "fn two() {}\n");

        // The copy of the index in memory (`store::changes`).
        let copy = crate::search::SymbolIndex::new();
        copy.warm(&f.store, f.repo_id).unwrap();

        assert_eq!(f.pass(0).await.unwrap().waiting, 1);
        let early = f.pass(KEEP_SECS - 1).await.unwrap();
        assert_eq!((early.blobs, early.waiting), (0, 1));
        assert!(f.has_symbols(&old));

        let report = f.pass(KEEP_SECS).await.unwrap();
        assert_eq!((report.blobs, report.waiting), (1, 0));
        assert!(!f.has_symbols(&old));
        assert!(f.has_symbols(&new));
        let fresh = || {
            let index = crate::search::SymbolIndex::new();
            index.snapshot(&f.store, f.repo_id).unwrap()
        };
        assert_eq!(copy.snapshot(&f.store, f.repo_id).unwrap(), fresh());

        let (_, cache_hit) = f.index("b.rs", "fn one() {}\n");
        assert!(!cache_hit);
        assert!(f.has_symbols(&old));
        assert_eq!(copy.snapshot(&f.store, f.repo_id).unwrap(), fresh());
    }

    #[tokio::test]
    async fn a_version_that_was_used_in_between_starts_over() {
        let f = Fixture::new();
        let (old, _) = f.index("b.rs", "fn one() {}\n");
        f.index("b.rs", "fn two() {}\n");
        f.pass(0).await.unwrap();
        f.index("other.rs", "fn one() {}\n");
        f.pass(DAY).await.unwrap();
        f.store.delete_file(f.repo_id, "other.rs").unwrap();
        f.pass(2 * DAY).await.unwrap();

        assert_eq!(f.pass(KEEP_SECS + DAY).await.unwrap().blobs, 0);
        assert!(f.has_symbols(&old));
        assert_eq!(f.pass(KEEP_SECS + 2 * DAY).await.unwrap().blobs, 1);
    }

    #[tokio::test]
    async fn versions_in_a_review_or_on_a_branch_are_kept() {
        let f = Fixture::new();
        let base = f.git(&["rev-parse", "HEAD"]);
        let tip = f.commit("fn reviewed() {}\n");
        f.git(&["reset", "-q", "--hard", &base]);
        f.git(&["checkout", "-q", "-b", "topic"]);
        f.commit("fn on_branch() {}\n");
        f.git(&["checkout", "-q", "main"]);
        let review = f
            .store
            .create_review("r", None, "main", "topic", None, 0)
            .unwrap();
        f.store.insert_patchset(review, 1, &tip, &base, 0).unwrap();
        // A patchset whose commits are lost must not stop the cleanup.
        let lost = "1".repeat(40);
        f.store.insert_patchset(review, 2, &lost, &lost, 0).unwrap();
        let versions = [
            "fn reviewed() {}\n",
            "fn on_branch() {}\n",
            "fn never_committed() {}\n",
            "fn a() {}\n",
        ];
        let [reviewed, on_branch, lone, _] = versions.map(|v| f.index("a.rs", v).0);

        f.pass(0).await.unwrap();
        let report = f.pass(KEEP_SECS).await.unwrap();

        assert_eq!((report.blobs, report.waiting), (1, 0));
        assert!(!f.has_symbols(&lone));
        assert!(f.has_symbols(&reviewed) && f.has_symbols(&on_branch));
    }

    #[tokio::test]
    async fn versions_of_a_detached_head_or_the_tip_of_a_review_base_are_kept() {
        let f = Fixture::new();
        let base = f.git(&["rev-parse", "HEAD"]);
        let base_tip = f.commit("fn base_moved_on() {}\n");
        f.git(&["reset", "-q", "--hard", &base]);
        let review = f
            .store
            .create_review("r", None, "main", "topic", None, 0)
            .unwrap();
        f.store
            .insert_patchset_with_base(review, 1, &base, &base, Some(&base_tip), None, 0)
            .unwrap();
        f.git(&["checkout", "-q", "--detach"]);
        f.commit("fn detached() {}\n");
        let versions = [
            "fn base_moved_on() {}\n",
            "fn detached() {}\n",
            "fn a() {}\n",
        ];
        let [moved, detached, _] = versions.map(|v| f.index("a.rs", v).0);

        f.pass(0).await.unwrap();
        let report = f.pass(KEEP_SECS).await.unwrap();

        assert_eq!((report.blobs, report.waiting), (0, 0));
        assert!(f.has_symbols(&moved) && f.has_symbols(&detached));
    }

    /// The commits of its reviews would look like lost ones.
    #[tokio::test]
    async fn nothing_is_deleted_while_a_review_store_is_not_ready() {
        let f = Fixture::new();
        let (old, _) = f.index("b.rs", "fn one() {}\n");
        f.index("b.rs", "fn two() {}\n");
        f.pass(0).await.unwrap();
        let uuid = "11111111-1111-4111-8111-111111111111";
        let id = f
            .store
            .create_review_store(uuid, "example.com/o/r", "/nonexistent.git", None, None, 0)
            .unwrap();
        f.store.add_repo_to_store(f.repo_id, id).unwrap();

        let error = f.pass(KEEP_SECS).await.unwrap_err();
        assert!(error.to_string().contains("not ready"), "{error:#}");
        assert!(f.has_symbols(&old));
    }

    #[tokio::test]
    async fn the_time_starts_when_a_branch_lets_a_version_go() {
        let f = Fixture::new();
        f.git(&["checkout", "-q", "-b", "topic"]);
        f.commit("fn on_branch() {}\n");
        f.git(&["checkout", "-q", "main"]);
        let (blob, _) = f.index("a.rs", "fn on_branch() {}\n");
        f.index("a.rs", "fn a() {}\n");
        f.pass(0).await.unwrap();
        let gone = KEEP_SECS + 5 * DAY;
        f.pass(gone - DAY).await.unwrap();
        f.git(&["branch", "-q", "-D", "topic"]);

        let first = f.pass(gone).await.unwrap();
        assert_eq!((first.blobs, first.waiting), (0, 1));
        let early = f.pass(gone + KEEP_SECS - 1).await.unwrap();
        assert_eq!((early.blobs, early.waiting), (0, 1));
        assert!(f.has_symbols(&blob));
        assert_eq!(f.pass(gone + KEEP_SECS).await.unwrap().blobs, 1);
    }

    #[tokio::test]
    async fn nothing_is_deleted_when_git_does_not_answer() {
        let f = Fixture::new();
        let (old, _) = f.index("b.rs", "fn one() {}\n");
        f.index("b.rs", "fn two() {}\n");
        f.pass(0).await.unwrap();
        std::fs::remove_dir_all(f.repo.path.join(".git")).unwrap();

        f.pass(KEEP_SECS).await.unwrap_err();
        assert!(f.has_symbols(&old));
    }

    #[test]
    fn a_ledger_survives_a_restart_and_damage() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LEDGER_FILE);
        assert!(read_ledger(&path).is_empty());
        let ledger = Ledger::from([("a".to_string(), 5), ("b".to_string(), 7)]);
        write_ledger(&path, &ledger).unwrap();
        assert_eq!(read_ledger(&path), ledger);
        std::fs::write(&path, "a\t5\nb\tseven\nc").unwrap();
        assert_eq!(read_ledger(&path), Ledger::from([("a".to_string(), 5)]));
    }

    /// A clock that was ahead once must not keep a blob for longer.
    #[test]
    fn a_time_in_the_future_counts_as_now() {
        let old = Ledger::from([("a".to_string(), 500)]);
        assert_eq!(updated(&old, vec!["a".to_string()], 100)["a"], 100);
    }
}

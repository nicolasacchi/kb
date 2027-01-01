//! Per-kb SQLite tracking — sources, errors, index_runs, edges. Lance owns
//! the indexed Doc columns; this side-channel holds operational state that
//! doesn't fit columnar storage. Refinery handles forward migrations from
//! `crates/kb-core/migrations/`.
//!
//! Connection settings: WAL journal mode, synchronous NORMAL (durable-enough
//! with WAL), ~16 MiB page cache, a modest mmap window, busy_timeout 5 s,
//! foreign_keys ON (per topic 01 §Decisions).

use crate::config::RetentionSection;
use crate::ids::{ErrorId, RunId, SourceSlug};
use crate::lists::{ImportMode, NewListEntry, Patch, PositionSpec, ResolutionUpdate};
use crate::reading::{ReadMark, ReadingPlace, ReadingTurn};
use crate::sessions::links::{FileOrigin, LeftAt, LinkKind, LinkProof, LinkRow, OriginFacts};
use crate::sessions::shared::Twice;
use crate::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

mod embedded {
    refinery::embed_migrations!("./migrations");
}

/// This binary's kb schema epoch — the highest version among the migrations
/// EMBEDDED in it (`crates/kb-core/migrations/`). One binary, one epoch:
/// every per-kb `index.db` this process opens is migrated by this same set.
/// Surfaced on `GET /api/identity` as `schema_epoch` (kb-sibling/1) and
/// compared against each volume's own epoch by [`Db::open`].
pub fn schema_epoch() -> u32 {
    crate::sibling::binary_epoch(&embedded::migrations::runner())
}

/// The furthest scroll depth of a visit in whole percent, over `history`
/// columns: pixels for a website visit, words for a reader visit.
const SCROLL_PCT: &str = "CASE WHEN scroll_max > 0 \
     THEN MIN(100, MAX(0, CAST(ROUND(100.0 * scroll_y_max / scroll_max) AS INTEGER))) \
     ELSE 0 END";

/// The most time one page of the reader surface may add: a book left open
/// overnight is not being read.
const MAX_PAGE_MS: i64 = 15 * 60 * 1000;

/// The columns [`place_from_row`] reads, in its order.
const PLACE_COLUMNS: &str = "section_id, pct, max_pct, mark, answers_seen_at, updated_at";

fn place_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReadingPlace> {
    // The table's CHECK admits only the two marks and NULL.
    let mark: Option<String> = row.get(3)?;
    Ok(ReadingPlace {
        section_id: row.get(0)?,
        pct: row.get(1)?,
        max_pct: row.get(2)?,
        mark: mark.and_then(|m| m.parse().ok()),
        answers_seen_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

/// The row as stored: under an unread mark it still holds the hidden values.
fn stored_place(conn: &Connection, artifact_id: &str, user: &str) -> Result<Option<ReadingPlace>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT {PLACE_COLUMNS} FROM reading_places WHERE artifact_id = ?1 AND \"user\" = ?2"
        ))?
        .query_row(params![artifact_id, user], place_from_row)
        .optional()?)
}

/// Write a place after a visit or a turn changed it. `source` (`web` |
/// `reader`) and `moved_at` tell which surface last moved it, and when.
fn store_place(
    conn: &Connection,
    artifact_id: &str,
    user: &str,
    place: &ReadingPlace,
    source: &str,
    moved_at: i64,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO reading_places
            (artifact_id, \"user\", section_id, pct, max_pct, mark, answers_seen_at,
             source, moved_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            artifact_id,
            user,
            place.section_id,
            place.pct,
            place.max_pct,
            place.mark.map(ReadMark::as_str),
            place.answers_seen_at,
            source,
            moved_at,
            place.updated_at,
        ],
    )?;
    Ok(())
}

/// Per-kb SQLite handle. Owns one rusqlite `Connection`.
pub struct Db {
    conn: Connection,
    /// See [`Db::set_records_reading`].
    records_reading: bool,
}

/// Invariant #11 — the ONE newest-capture collapse, as a SQL predicate.
///
/// A long Claude Code session is captured at EVERY Stop, so one `session_id`
/// accrues many `sessions` rows (one per capture, each with its own
/// `artifact_id`), and every capture re-records the same child rows in
/// `session_files`/`session_decisions`/`session_commits`/`session_research`.
/// The newest capture is the SUPERSET, so any read that lists sessions, joins
/// child rows, or aggregates (`COUNT(*)`, `SUM`, `GROUP BY`) must scope to it
/// — otherwise a 5-Stop session counts 5×. `sessions_folders` shipped without
/// this scope and double-counted the folder facet for months; the milestone
/// verification greps for bare `GROUP BY cwd|session_id` in sessions queries,
/// and this fn is the only sanctioned answer.
///
/// `artifact_col` is the column being constrained (`artifact_id` on `sessions`
/// itself, `artifact_id_session` — optionally alias-qualified — on a child
/// table). `session_id_expr` is the SQL expression naming the session whose
/// newest capture we want: a correlated column (`sessions.session_id`,
/// `c.session_id`) or a bind placeholder (`?1`).
///
/// PF-R1 (V0040): this used to be a correlated `ORDER BY started_at DESC,
/// artifact_id ASC LIMIT 1` re-sort of the WHOLE capture group, evaluated on
/// EVERY read. `sessions.is_newest` now materializes that same tie-break at
/// WRITE time ([`recompute_is_newest`]), so the subquery here is a plain
/// indexed equality lookup (`idx_sessions_newest_by_session`, a UNIQUE
/// partial index over `session_id WHERE is_newest = 1`) — same shape, same
/// two-arg contract, cheaper. `LIMIT 1` stays as defense in depth: a scalar
/// subquery returning more than one row is a SQLite runtime error, and the
/// UNIQUE index only guarantees that CAN'T happen if maintenance is correct.
///
/// The subquery aliases `sessions` as `s2`, so no caller may use that alias in
/// its outer query. A handful of call sites compare the `sessions` table
/// against itself (`artifact_col = "artifact_id"`, `session_id_expr =
/// "sessions.session_id"`, no other table in scope) — those read
/// `is_newest = 1` directly instead of calling this fn, since the subquery
/// then degenerates to "is this row itself the flagged one".
fn newest_capture_pred(artifact_col: &str, session_id_expr: &str) -> String {
    format!(
        "{artifact_col} = (SELECT artifact_id FROM sessions s2 \
         WHERE s2.session_id = {session_id_expr} AND s2.is_newest = 1 LIMIT 1)"
    )
}

/// V0042 live-serve rows are stamped `served-{session}-{served_at}-{pos}`
/// and are not a `sessions` capture, so [`newest_capture_pred`] never
/// matches them. Readers that should count those hits OR this fragment
/// beside that predicate — replacing it would let a stale capture's rows
/// leak. The prefix has no LIKE metacharacters. A caller scoped to one
/// session must also constrain `session_id`; a bare prefix matches every
/// session's serves.
/// How far apart (seconds) a live serve and the capture row of the same
/// injection may be. The capture row's `recalled_at` is its enclosing turn's
/// `ts`; the serve is stamped when the hook's recall request lands, moments
/// after the prompt that opened the turn.
const SERVE_CAPTURE_SLACK_SECS: i64 = 300;

fn served_artifact_pred(artifact_col: &str) -> String {
    format!("{artifact_col} LIKE 'served-%'")
}

/// The READ-time form of the live-serve term (v0.44 H1/I1, M7 reader side).
///
/// A live serve (`served-%`) whose injection a LANDED capture row already
/// records must not count a second time. The write side retires such serve
/// rows when a capture is replaced (`memory_recalls_replace`), but a serve
/// appended AFTER that replace (the hook's recall request can land after the
/// Stop-hook capture of the same turn) is never revisited, and a reader that
/// ORs both terms counts the injection twice. So every reader selects serve
/// rows through THIS predicate: a serve is visible unless the session's
/// NEWEST capture holds a row for the same memory, the same pos (a pre-MR1
/// capture row without a pos matches on memory alone) within
/// `SERVE_CAPTURE_SLACK_SECS` — exactly the write-side retire rule, so the
/// two can never disagree. Only the NEWEST capture covers: a stale
/// capture's rows are invisible to readers and must not hide a serve.
///
/// V0045/seg1 — a live serve is stamped with the harness's RAW session id,
/// but a segmented session's later turns are captured under the part ids
/// (`<raw>-pNN`, each with its own `is_newest` capture). Coverage therefore
/// looks across the whole chain: the raw id's newest capture AND every
/// part whose `segment_of` is that raw id. For an unsegmented session the
/// chain is the session itself, so the predicate is exactly the pre-V0045
/// one.
///
/// `outer` is the range variable (or table name) of the `memory_recalls`
/// row being tested; the inner scan is aliased `cap`/`s9`. Coverage matches
/// on `(memory_kb, memory_id)`, never `memory_id` alone: ids are a hash of the
/// source-relative path, so two corpora can mint the same id (invariant #7 v2)
/// and a capture row for one must not hide the other corpus's serve.
fn served_uncovered_pred(outer: &str) -> String {
    format!(
        "({outer}.artifact_id LIKE 'served-%' AND NOT EXISTS (\
            SELECT 1 FROM memory_recalls cap \
            WHERE cap.session_id IN (SELECT sg.session_id FROM sessions sg \
                                     WHERE sg.is_newest = 1 \
                                       AND (sg.session_id = {outer}.session_id \
                                            OR sg.segment_of = {outer}.session_id)) \
              AND cap.memory_kb = {outer}.memory_kb \
              AND cap.memory_id = {outer}.memory_id \
              AND cap.artifact_id NOT LIKE 'served-%' \
              AND cap.artifact_id = (SELECT s9.artifact_id FROM sessions s9 \
                                     WHERE s9.session_id = cap.session_id \
                                       AND s9.is_newest = 1 LIMIT 1) \
              AND (cap.pos IS NULL OR {outer}.pos = cap.pos) \
              AND (cap.recalled_at IS NULL OR {outer}.recalled_at IS NULL \
                   OR ABS({outer}.recalled_at - cap.recalled_at) <= {slack})))",
        slack = SERVE_CAPTURE_SLACK_SECS,
    )
}

/// v0.44 H1/I1 (A3.f9) — when the LAST capture of a session is deleted,
/// drop that session's live-serve rows (`served-%`) with it.
///
/// Serve rows are tied to no artifact, so neither the per-artifact cascade
/// nor the orphan sweep (its predicate excludes them) ever reclaims one; the
/// only other reaper is the history-window prune, which is off unless a
/// retention window is configured. With every capture gone the session has
/// no transcript left for the ledger to describe: the rows would sit in the
/// table forever and keep feeding the census. A session that STILL has any
/// capture is untouched, and a re-captured transcript re-derives its own
/// ledger rows from the `kb-recall` markers it carries. Runs inside the
/// caller's transaction. Returns the rows deleted.
fn drop_served_recalls_if_no_capture(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
) -> Result<usize> {
    // V0045/seg1 — serve rows carry the RAW id, so a chain that still has any
    // part (even with its part-1 capture replaced mid re-plan) keeps them.
    let remaining: i64 = tx.query_row(
        "SELECT COUNT(*) FROM sessions WHERE session_id = ?1 OR segment_of = ?1",
        params![session_id],
        |r| r.get(0),
    )?;
    if remaining > 0 {
        return Ok(0);
    }
    Ok(tx.execute(
        &format!(
            "DELETE FROM memory_recalls WHERE session_id = ?1 AND {}",
            served_artifact_pred("artifact_id")
        ),
        params![session_id],
    )?)
}

/// PF-R1 (V0040) — re-derive the materialized `is_newest` flag for one
/// `session_id`'s capture group, inside the CALLER's transaction. Clears any
/// currently-flagged row for the group, then re-applies the flag to the
/// group's newest capture by the EXACT tie-break `newest_capture_pred` used
/// before materialization (`started_at DESC, artifact_id ASC`) — a full
/// recompute rather than a diff against the candidate row, so it stays
/// correct regardless of write order (out-of-order captures, a reindex that
/// repairs `session_id`, a delete of any row in the group). A group left
/// with zero rows is a no-op: the second UPDATE's subquery returns no match.
///
/// Called by every write that can change which capture is newest for a
/// session_id: [`Db::sessions_upsert`] (new or reindexed capture) and the
/// `sessions` step of [`Db::cascade_delete_doc`] / [`Db::sessions_delete`]
/// (removing a capture, possibly the currently-flagged one).
/// [`Db::cascade_relocate_doc`] needs no call here — it only ever rekeys
/// `artifact_id`, never `session_id`, so the flag rides the row unchanged.
fn recompute_is_newest(tx: &rusqlite::Transaction<'_>, session_id: &str) -> Result<()> {
    tx.execute(
        "UPDATE sessions SET is_newest = 0 WHERE session_id = ?1 AND is_newest = 1",
        params![session_id],
    )?;
    tx.execute(
        "UPDATE sessions SET is_newest = 1 WHERE artifact_id = (
            SELECT artifact_id FROM sessions
            WHERE session_id = ?1
            ORDER BY started_at DESC, artifact_id ASC LIMIT 1
        )",
        params![session_id],
    )?;
    Ok(())
}

/// Saturating `i64` → `u32` for counter columns read from sqlite (negative
/// values collapse to 0; values above `u32::MAX` clamp rather than wrap).
fn i64_as_u32_sat(v: i64) -> u32 {
    u32::try_from(v.max(0)).unwrap_or(u32::MAX)
}

/// Saturating `i64` → `u64` for large counters (`token_total`, etc.).
fn i64_as_u64_sat(v: i64) -> u64 {
    u64::try_from(v.max(0)).unwrap_or(u64::MAX)
}

/// Runs kept per source in `index_runs`; [`Db::start_run`] prunes past it.
/// Only the newest run is ever shown. The rest is recent history, and room for
/// the runs one ingest batch holds open at once.
const INDEX_RUNS_KEPT: u32 = 200;

/// Most rows one [`Db::start_run`] deletes. A database from before the bound
/// can hold one row per file ever indexed, so its backlog drains over many
/// runs instead of in one long write on the storage actor.
const INDEX_RUNS_PRUNE_MAX: u32 = 100;

/// Newest run of one source, over `idx_runs_source_started`. Runs that share a
/// second resolve to the one inserted first.
const LAST_RUN_SQL: &str = "SELECT id, source_slug, started_at, finished_at, ok_count, err_count
     FROM index_runs WHERE source_slug = ?1
     ORDER BY started_at DESC, rowid ASC LIMIT 1";

/// Prune one source to its `?2` newest runs, at most `?3` rows at a time.
/// Same order as [`LAST_RUN_SQL`], so the row that names is never deleted.
const PRUNE_RUNS_SQL: &str = "DELETE FROM index_runs WHERE rowid IN (
         SELECT rowid FROM index_runs WHERE source_slug = ?1
         ORDER BY started_at DESC, rowid ASC LIMIT ?3 OFFSET ?2)";

/// The children of one session: `?1` counts a root's whole tree, `?2` a
/// session's direct children. Callers bind exactly one.
const SESSIONS_CHILDREN_COUNT_SQL: &str = "SELECT COUNT(*) FROM sessions
     WHERE is_newest = 1 AND ((
         (?1 IS NOT NULL AND root_session_id = ?1)
         OR (?2 IS NOT NULL AND parent_session_id = ?2)
     ))";

/// [`Db::sessions_usage_since`]. The activity expression is the one
/// `idx_sessions_newest_activity` (V0049) is built on.
const SESSIONS_USAGE_SQL: &str = "SELECT session_id,
            COALESCE(root_session_id, segment_of, session_id),
            title, first_user_prompt, harness, project_key, repo_root, cwd,
            MAX(ended_at, started_at), usage_json, project_slug
     FROM sessions
     WHERE is_newest = 1 AND MAX(ended_at, started_at) >= ?1
     ORDER BY MAX(ended_at, started_at) DESC, session_id ASC, artifact_id ASC
     LIMIT ?2";

/// [`Db::sessions_link_rows`]. Each arm runs on a partial index (V0045, V0048,
/// V0054) or on the session id.
const SESSIONS_LINK_ROWS_SQL: &str = "SELECT session_id, harness, title,
            substr(first_user_prompt, 1, 400), started_at,
            origin_kind, origin_harness, origin_session_id, origin_at_key,
            origin_at_n, origin_proof, first_message_key, own_from_line,
            continued_from_harness, continued_from_session_id,
            segment_of, segment_idx
     FROM sessions
     WHERE session_id IN (
         SELECT session_id FROM sessions WHERE origin_session_id IS NOT NULL
         UNION SELECT origin_session_id FROM sessions WHERE origin_session_id IS NOT NULL
         UNION SELECT session_id FROM sessions WHERE continued_from_session_id > ''
         UNION SELECT continued_from_session_id FROM sessions
               WHERE continued_from_session_id > ''
         UNION SELECT session_id FROM sessions WHERE segment_of IS NOT NULL
         UNION SELECT segment_of FROM sessions WHERE segment_of IS NOT NULL
         UNION SELECT value FROM json_each(?1)
     )
     ORDER BY session_id ASC, is_newest DESC, ended_at DESC, artifact_id ASC";

/// [`Db::sessions_link_neighbours`], over the index on `cwd`. A helper has a root;
/// a run that an agent started has only a parent, and can be a copy.
const SESSIONS_LINK_NEIGHBOURS_SQL: &str = "SELECT COALESCE(s.segment_of, s.session_id)
     FROM sessions me
     JOIN sessions s ON s.cwd = me.cwd AND s.harness = me.harness
     WHERE me.is_newest = 1 AND me.session_id = ?1
       AND s.is_newest = 1 AND s.root_session_id IS NULL
       AND s.ended_at >= ?2
       AND COALESCE(s.segment_of, s.session_id) <> COALESCE(me.segment_of, me.session_id)
     GROUP BY COALESCE(s.segment_of, s.session_id)
     ORDER BY COALESCE(MAX(s.first_message_key = me.first_message_key), 0) DESC,
              MIN(ABS(s.ended_at - me.ended_at)) ASC,
              COALESCE(s.segment_of, s.session_id) ASC
     LIMIT ?3";

/// [`Db::sessions_project_rows`]. No index holds these columns, so this reads
/// every capture; the older ones too, because the newest of a session may be
/// the one that was made after its directory was gone.
const SESSIONS_PROJECT_ROWS_SQL: &str = "SELECT project_key, cwd, repo_root, project_slug,
            MAX(MAX(ended_at, started_at)) AS latest
     FROM sessions
     GROUP BY project_key, cwd, repo_root, project_slug
     ORDER BY latest DESC, project_slug ASC, project_key ASC, cwd ASC, repo_root ASC
     LIMIT ?1";

/// Most combinations of key, directory, repository and slug one corpus answers with, the
/// latest first: a bound on what the daemon keeps in memory.
const PROJECT_ROWS_MAX: u32 = 20_000;

/// [`Db::sessions_start_rows`], over `idx_sessions_newest_started` (V0049). A
/// name shows the start of a prompt, so a longer one is cut here.
const SESSIONS_START_ROWS_SQL: &str = "SELECT COALESCE(segment_of, session_id),
            started_at, ended_at, harness, cwd, project_key, repo_root,
            project_slug, model, title, substr(first_user_prompt, 1, 2000)
     FROM sessions
     WHERE is_newest = 1
       AND root_session_id IS NULL AND parent_session_id IS NULL
       AND user_turns >= 2 AND substr(cwd, 1, 1) = '/'
     ORDER BY started_at DESC, artifact_id ASC
     LIMIT ?1";

/// Most sessions one corpus answers [`Db::sessions_start_rows`] with.
const START_ROWS_MAX: u32 = 3_000;

/// [`Db::sessions_projects_stats`], over `idx_sessions_newest_started` (V0049).
const SESSIONS_PROJECTS_STATS_SQL: &str = "SELECT project_key, repo_root, cwd, project_slug,
            COALESCE(segment_of, session_id), harness, started_at, error_count,
            files_edited_count, token_total, commit_count, active_secs, session_id
     FROM sessions
     WHERE is_newest = 1
     ORDER BY started_at DESC, artifact_id ASC";

/// [`Db::sessions_usage_missing`], over the same index.
const SESSIONS_USAGE_MISSING_SQL: &str = "SELECT artifact_id, source_relative
     FROM sessions
     WHERE is_newest = 1 AND MAX(ended_at, started_at) >= ?1 AND usage_json IS NULL
     ORDER BY MAX(ended_at, started_at) DESC, session_id ASC, artifact_id ASC
     LIMIT ?2";

/// The exclusive upper bound of the BINARY range that holds every string
/// starting with `prefix`: the prefix with its last byte bumped. `None` when
/// the prefix is empty or not plain ASCII, which no stored id starts with.
fn prefix_upper_bound(prefix: &str) -> Option<String> {
    if !prefix.is_ascii() {
        return None;
    }
    let mut upper = prefix.as_bytes().to_vec();
    match upper.last_mut() {
        Some(b) if *b < 0x7f => *b += 1,
        _ => return None,
    }
    String::from_utf8(upper).ok()
}

/// The `sessions` column list [`SessionRow`] is read from — shared by
/// `sessions_list_with` and `sessions_active_since` so both go through
/// `Db::map_session_row` with one positional contract.
const SESSION_ROW_COLS: &str = "artifact_id, session_id, started_at, ended_at,
                            message_count, first_user_prompt, source_relative,
                            title, cwd, git_branch, files_read_count, files_edited_count,
                            token_total, tool_calls, model, error_count,
                            subagent_count, subagent_tokens, subagent_tool_calls,
                            subagent_files_edited, subagent_launched_unstatted,
                            project_key, repo_root, harness, cc_version,
                            last_assistant_text, all_cwds, commit_count, user_turns,
                            active_secs, substance, segment_of, segment_idx, evidence_json,
                            parent_session_id, root_session_id, project_slug,
                            continued_from_harness, continued_from_session_id";

impl Db {
    /// Open (or create) the database at `path` and run all pending migrations.
    /// Idempotent across processes thanks to refinery's `refinery_schema_history`
    /// bookkeeping table.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(path)
            .map_err(|e| crate::Error::Storage(format!("sqlite open: {e}")))?;

        // GC-B6 — turn on incremental auto-vacuum for FREE on a brand-new
        // (zero-schema) database file. This MUST run before any other pragma
        // or write below: `auto_vacuum` only takes effect on a database that
        // has never had a page written to it, and setting `journal_mode`
        // (next) already writes page 1 — any later than this and SQLite
        // silently ignores the pragma. An existing database opened here
        // (schema already present, e.g. every kb sqlite file created before
        // this change) is deliberately left alone; `Db::retention_prune`
        // handles that guarded one-time upgrade instead, only when the
        // retention feature is actually enabled.
        let is_new_db: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .map_err(|e| crate::Error::Storage(format!("check new db: {e}")))?;
        if is_new_db == 0 {
            conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")
                .map_err(|e| crate::Error::Storage(format!("set auto_vacuum: {e}")))?;
        }

        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| crate::Error::Storage(format!("set WAL: {e}")))?;
        // synchronous=NORMAL is the standard durable-enough pairing with WAL:
        // it elides the per-commit WAL fsync (paid on every bulk-import /
        // reconcile / session / edge / history write) and risks only the last
        // txn on OS crash / power loss — never corruption.
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| crate::Error::Storage(format!("set synchronous: {e}")))?;
        // Larger page cache (negative = KiB, so ~16 MiB) and a modest mmap
        // window cut read cache-misses on the operational side-channel. Both
        // are best-effort tuning; open still succeeds if the platform ignores
        // mmap.
        conn.pragma_update(None, "cache_size", -16000)
            .map_err(|e| crate::Error::Storage(format!("set cache_size: {e}")))?;
        conn.pragma_update(None, "mmap_size", 268_435_456_i64)
            .map_err(|e| crate::Error::Storage(format!("set mmap_size: {e}")))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| crate::Error::Storage(format!("busy_timeout: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| crate::Error::Storage(format!("set FK: {e}")))?;
        // PF-R1 — the prepare_cached sweep put ~74 distinct statement texts
        // in play (plus bounded-variant shapes); rusqlite's default LRU
        // capacity (16) would evict most of them per request cycle. A miss
        // is only ever a re-prepare (correctness-identical), so this is
        // sizing, not semantics.
        conn.set_prepared_statement_cache_capacity(128);

        // kb-sibling/1 — HARD schema-epoch guard, BEFORE the migration run
        // so a refused boot never writes to a volume it can't understand.
        // Refinery only ever migrates FORWARD, so an older binary opening a
        // newer volume silently no-ops here and then fails at request time
        // on the columns it doesn't know about (the 13.5 h kbc outage). Each
        // kb has its own `index.db`, so this fires per kb as it opens; the
        // error propagates out of `StorageActor::spawn` → `bring_up_kb` →
        // `serve_with_paths`, refusing the daemon's boot.
        crate::sibling::refuse_if_volume_ahead(&conn, path, schema_epoch())
            .map_err(|e| crate::Error::Storage(e.to_string()))?;

        // One transaction for all of it. On its own refinery commits a
        // migration and its history row apart: a process killed in between
        // leaves a volume whose next start runs the same migration again and
        // refuses ("table … already exists").
        embedded::migrations::runner()
            .set_grouped(true)
            .run(&mut conn)
            .map_err(|e| crate::Error::Storage(format!("migration: {e}")))?;

        Ok(Self {
            conn,
            records_reading: true,
        })
    }

    // --- Sources -----------------------------------------------------------

    /// Idempotent UPSERT — first insert, subsequent calls update `path` if
    /// it changed (rare but possible if the user re-aliases a slug).
    pub fn upsert_source(
        &mut self,
        slug: &SourceSlug,
        path: &Path,
        added_at_unix: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sources (slug, path, added_at, paused) VALUES (?1, ?2, ?3, 0)
             ON CONFLICT(slug) DO UPDATE SET path = excluded.path",
            params![slug.as_str(), path.to_string_lossy(), added_at_unix],
        )?;
        Ok(())
    }

    pub fn list_sources(&self) -> Result<Vec<SourceRow>> {
        // GC-F3 (GC-B1 follow-up) — slug tiebreak so added_at ties (bulk
        // config adoption in one second) don't ride rowid/insertion order.
        let mut stmt = self.conn.prepare_cached(
            "SELECT slug, path, added_at, paused FROM sources ORDER BY added_at, slug",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SourceRow {
                    slug: SourceSlug::from_path(Path::new("placeholder")),
                    raw_slug: row.get::<_, String>(0)?,
                    path: PathBuf::from(row.get::<_, String>(1)?),
                    added_at_unix: row.get(2)?,
                    paused: row.get::<_, i64>(3)? != 0,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn set_source_paused(&mut self, slug: &SourceSlug, paused: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE sources SET paused = ?1 WHERE slug = ?2",
            params![if paused { 1 } else { 0 }, slug.as_str()],
        )?;
        Ok(())
    }

    // --- Excluded files (X2) -------------------------------------------------
    //
    // Durable per-file exclusion intent, keyed by source-relative path (the
    // `paths::doc_rel_path` form). Callers normalise the path BEFORE storing
    // (`exclusions::normalize_rel`) so lookups are byte-exact.

    /// Record an exclusion. Idempotent: returns `false` if the path was
    /// already excluded (the original `excluded_at`/`note` win).
    pub fn add_exclusion(
        &mut self,
        path: &str,
        excluded_at_unix: i64,
        note: Option<&str>,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT INTO excluded_files (path, excluded_at, note) VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO NOTHING",
            params![path, excluded_at_unix, note],
        )?;
        Ok(n > 0)
    }

    /// Remove an exclusion. Returns `false` if the path wasn't excluded.
    pub fn remove_exclusion(&mut self, path: &str) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM excluded_files WHERE path = ?1", params![path])?;
        Ok(n > 0)
    }

    /// Every excluded path, newest exclusion first (path tiebreak for
    /// same-second bulk excludes).
    pub fn list_exclusions(&self) -> Result<Vec<ExclusionRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT path, excluded_at, note FROM excluded_files
             ORDER BY excluded_at DESC, path",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ExclusionRow {
                    path: row.get(0)?,
                    excluded_at_unix: row.get(1)?,
                    note: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // --- Runs --------------------------------------------------------------

    /// Open a run, and prune the source's oldest runs past `INDEX_RUNS_KEPT`
    /// in the same transaction.
    pub fn start_run(&mut self, source_slug: &SourceSlug, started_at_unix: i64) -> Result<RunId> {
        let id = RunId::new();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO index_runs (id, source_slug, started_at) VALUES (?1, ?2, ?3)",
            params![id.as_str(), source_slug.as_str(), started_at_unix],
        )?;
        tx.prepare_cached(PRUNE_RUNS_SQL)?.execute(params![
            source_slug.as_str(),
            INDEX_RUNS_KEPT,
            INDEX_RUNS_PRUNE_MAX
        ])?;
        tx.commit()?;
        Ok(id)
    }

    pub fn finish_run(
        &mut self,
        run_id: &RunId,
        ok_count: u32,
        err_count: u32,
        finished_at_unix: i64,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE index_runs SET ok_count = ?1, err_count = ?2, finished_at = ?3
             WHERE id = ?4",
            params![ok_count, err_count, finished_at_unix, run_id.as_str()],
        )?;
        Ok(())
    }

    /// [`Self::finish_run`] for a document whose follow-up work is done too:
    /// the run closes and its `index_follow_ups` row goes in one transaction,
    /// so a normal pass pays no write of its own for the second.
    pub fn finish_indexed_run(
        &mut self,
        run_id: &RunId,
        artifact_id: &str,
        finished_at_unix: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE index_runs SET ok_count = 1, err_count = 0, finished_at = ?1
             WHERE id = ?2",
            params![finished_at_unix, run_id.as_str()],
        )?;
        tx.execute(
            "DELETE FROM index_follow_ups WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    // --- Follow-up work of the indexer (V0051) ------------------------------
    //
    // The document row lives in lance, everything derived from the document
    // lives here, and no transaction spans both. A row in `index_follow_ups`
    // from before the first write until after the last one is what lets the
    // next start finish the documents a stop cut in half, and only those.

    /// Note that the follow-up work of `rows` is about to be owed. Called once
    /// per batch, before anything of the batch is stored. Returns the ids that
    /// were already owed for the same bytes: for those this is another try.
    /// New bytes start the count again.
    pub fn follow_ups_open(&mut self, rows: &[FollowUpRow]) -> Result<Vec<String>> {
        let tx = self.conn.transaction()?;
        let mut again = Vec::new();
        {
            let mut owed = tx.prepare_cached(
                "SELECT 1 FROM index_follow_ups WHERE artifact_id = ?1 AND content_hash = ?2",
            )?;
            let mut open = tx.prepare_cached(
                "INSERT INTO index_follow_ups (artifact_id, rel_path, content_hash)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(artifact_id) DO UPDATE SET
                     rel_path = excluded.rel_path,
                     retries = CASE WHEN content_hash = excluded.content_hash
                                    THEN retries ELSE 0 END,
                     content_hash = excluded.content_hash,
                     waiting = 0",
            )?;
            for row in rows {
                if owed.exists(params![row.artifact_id, row.content_hash])? {
                    again.push(row.artifact_id.clone());
                }
                open.execute(params![row.artifact_id, row.rel_path, row.content_hash])?;
            }
        }
        tx.commit()?;
        Ok(again)
    }

    /// Count one more try at a document's follow-up work, before it is made.
    /// Returns the count with this try in it; 0 when nothing is owed.
    pub fn follow_up_retry(&mut self, artifact_id: &str) -> Result<u32> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE index_follow_ups SET retries = retries + 1 WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        let retries: Option<u32> = tx
            .query_row(
                "SELECT retries FROM index_follow_ups WHERE artifact_id = ?1",
                params![artifact_id],
                |r| r.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(retries.unwrap_or(0))
    }

    /// Leave a document's follow-up work for the next reconcile pass.
    pub fn follow_up_defer(&mut self, artifact_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE index_follow_ups SET waiting = 1 WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        Ok(())
    }

    /// Nothing is owed for this document any more.
    pub fn follow_up_forget(&mut self, artifact_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM index_follow_ups WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        Ok(())
    }

    /// Everything an earlier run of the indexer left unfinished, oldest first,
    /// for the indexer that starts now. All of it is marked as waiting, so what
    /// this start cannot take up (a paused source) is taken up by a reconcile
    /// pass. With nothing left behind this is one read.
    pub fn follow_ups_take(&mut self) -> Result<FollowUpsTaken> {
        let rows = self.follow_up_rows(
            "SELECT artifact_id, rel_path, content_hash, retries FROM index_follow_ups
             ORDER BY rowid",
        )?;
        if !rows.is_empty() {
            self.conn.execute(
                "UPDATE index_follow_ups SET waiting = 1 WHERE waiting = 0",
                [],
            )?;
        }
        let check_due = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM index_follow_ups_check)",
            [],
            |r| r.get(0),
        )?;
        Ok(FollowUpsTaken { rows, check_due })
    }

    /// The follow-up work no run of the indexer has in hand, oldest first.
    pub fn follow_ups_waiting(&self) -> Result<Vec<FollowUpRow>> {
        self.follow_up_rows(
            "SELECT artifact_id, rel_path, content_hash, retries FROM index_follow_ups
             WHERE waiting = 1 ORDER BY rowid",
        )
    }

    fn follow_up_rows(&self, sql: &str) -> Result<Vec<FollowUpRow>> {
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(FollowUpRow {
                    artifact_id: r.get(0)?,
                    rel_path: r.get(1)?,
                    content_hash: r.get(2)?,
                    retries: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Of the `stored` documents, owe the follow-up work of those that an older
    /// binary, which kept no record of it, demonstrably left half done:
    ///
    /// - no `doc_first_seen` row: that row is written first of all, so none of
    ///   the work ran. Not asked while the table is empty (its bring-up seed
    ///   failed): then it says nothing about any document;
    /// - a code-reference header made from other bytes than the stored ones:
    ///   the work ran for an earlier version and not for this one.
    ///
    /// A document without a header is not a sign: one indexed before code
    /// references existed has none either. Clears the mark that asks for this
    /// check, so it runs once per volume. Returns how many were found.
    pub fn follow_ups_add_unfinished(&mut self, stored: &[FollowUpRow]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut found = 0;
        {
            let first_seen_known: bool =
                tx.query_row("SELECT EXISTS (SELECT 1 FROM doc_first_seen)", [], |r| {
                    r.get(0)
                })?;
            let mut unfinished = tx.prepare(
                "SELECT (?3 AND NOT EXISTS (
                            SELECT 1 FROM doc_first_seen WHERE artifact_id = ?1))
                     OR EXISTS (
                            SELECT 1 FROM code_refs_docs
                            WHERE artifact_id = ?1 AND doc_hash != ?2)",
            )?;
            let mut add = tx.prepare(
                "INSERT OR IGNORE INTO index_follow_ups
                     (artifact_id, rel_path, content_hash, waiting)
                 VALUES (?1, ?2, ?3, 1)",
            )?;
            for doc in stored {
                let half_done: bool = unfinished.query_row(
                    params![doc.artifact_id, doc.content_hash, first_seen_known],
                    |r| r.get(0),
                )?;
                if half_done {
                    found +=
                        add.execute(params![doc.artifact_id, doc.rel_path, doc.content_hash])?;
                }
            }
        }
        tx.execute("DELETE FROM index_follow_ups_check", [])?;
        tx.commit()?;
        Ok(found)
    }

    pub fn last_run_for_source(&self, slug: &SourceSlug) -> Result<Option<RunRow>> {
        let row = self
            .conn
            .query_row(LAST_RUN_SQL, params![slug.as_str()], |row| {
                Ok(RunRow {
                    id: row.get(0)?,
                    source_slug: row.get(1)?,
                    started_at_unix: row.get(2)?,
                    finished_at_unix: row.get(3)?,
                    ok_count: row.get(4)?,
                    err_count: row.get(5)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    // --- Errors ------------------------------------------------------------

    pub fn record_error(
        &mut self,
        kind: &str,
        source_slug: &SourceSlug,
        path: &Path,
        message: &str,
        content_hash: Option<&str>,
        created_at_unix: i64,
    ) -> Result<ErrorId> {
        let id = ErrorId::new();
        // Bump retry_count if this (path, content_hash) tuple already has an
        // open error; otherwise insert a new row.
        let bumped = self.conn.execute(
            "UPDATE errors SET retry_count = retry_count + 1, message = ?1, created_at = ?2
             WHERE path = ?3 AND COALESCE(content_hash, '') = COALESCE(?4, '')
                   AND dismissed = 0",
            params![
                message,
                created_at_unix,
                path.to_string_lossy(),
                content_hash
            ],
        )?;
        if bumped == 0 {
            self.conn.execute(
                "INSERT INTO errors (id, kind, source_slug, path, message, content_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id.as_str(),
                    kind,
                    source_slug.as_str(),
                    path.to_string_lossy(),
                    message,
                    content_hash,
                    created_at_unix,
                ],
            )?;
        }
        Ok(id)
    }

    /// Clear all open errors for `path` whose `content_hash` differs from the
    /// new one — i.e. the file changed, the parse error may no longer apply.
    /// Returns the number of rows cleared.
    pub fn clear_errors_for_path_hash(
        &mut self,
        path: &Path,
        new_content_hash: &str,
    ) -> Result<usize> {
        let rows = self.conn.execute(
            "UPDATE errors SET dismissed = 1
             WHERE path = ?1
               AND COALESCE(content_hash, '') != ?2
               AND dismissed = 0",
            params![path.to_string_lossy(), new_content_hash],
        )?;
        Ok(rows)
    }

    /// Clear every open error for `path`, regardless of content_hash. Used by
    /// the un-quarantine route to reset the retry counter so the indexer
    /// gives the artifact a fresh N attempts. Returns rows cleared.
    pub fn clear_errors_for_path(&mut self, path: &Path) -> Result<usize> {
        let rows = self.conn.execute(
            "UPDATE errors SET dismissed = 1
             WHERE path = ?1 AND dismissed = 0",
            params![path.to_string_lossy()],
        )?;
        Ok(rows)
    }

    pub fn dismiss_error(&mut self, id: &ErrorId) -> Result<()> {
        self.conn.execute(
            "UPDATE errors SET dismissed = 1 WHERE id = ?1",
            params![id.as_str()],
        )?;
        Ok(())
    }

    pub fn list_open_errors(&self) -> Result<Vec<ErrorRow>> {
        // GC-F3 (GC-B1 follow-up) — id tiebreak (asc, matching lance's
        // rank_sort convention: primary desc, id asc) so a burst of errors
        // in one second lists deterministically, not in insertion order.
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, source_slug, path, message, content_hash, retry_count, created_at
             FROM errors WHERE dismissed = 0 ORDER BY created_at DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ErrorRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    source_slug: row.get(2)?,
                    path: PathBuf::from(row.get::<_, String>(3)?),
                    message: row.get(4)?,
                    content_hash: row.get(5)?,
                    retry_count: row.get(6)?,
                    created_at_unix: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Count consecutive failures for (path, content_hash) — used by the
    /// indexer to decide when to quarantine (>= 3 per discussion topic 10).
    pub fn retry_count_for_path_hash(&self, path: &Path, content_hash: &str) -> Result<u32> {
        let count: Option<i64> = self
            .conn
            .query_row(
                "SELECT retry_count FROM errors
                 WHERE path = ?1 AND COALESCE(content_hash, '') = ?2 AND dismissed = 0
                 LIMIT 1",
                params![path.to_string_lossy(), content_hash],
                |row| row.get(0),
            )
            .optional()?;
        Ok(count.unwrap_or(0) as u32)
    }

    // --- Edges (v0.3 F1) -------------------------------------------------

    /// Replace the outbound edges for `from_id` with the supplied list.
    /// Atomic — wraps DELETE + INSERTs in a single transaction so a
    /// reindex never leaves the table in a half-rewritten state.
    /// `to_kinds` is a list of `(to_id, kind)`; deduplication of identical
    /// rows is handled by the table's primary key.
    ///
    /// Returns `true` iff the set actually changed — G8: lets the storage
    /// actor skip a redundant gallery-cache generation bump when a reindex's
    /// links are byte-identical (the common case for a content edit that
    /// touches no link). The DB dedups on the `(src, dst, kind)` constraint
    /// (hence `INSERT OR IGNORE`), so comparing as sets matches that.
    pub fn record_edges(&mut self, from_id: &str, to_kinds: &[(String, String)]) -> Result<bool> {
        let existing: std::collections::HashSet<(String, String)> = {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT dst_artifact, kind FROM edges WHERE src_artifact = ?1")?;
            let rows = stmt.query_map(params![from_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let incoming: std::collections::HashSet<(String, String)> =
            to_kinds.iter().cloned().collect();
        if existing == incoming {
            // No change — leave the table (and the gallery generation) alone.
            return Ok(false);
        }

        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM edges WHERE src_artifact = ?1",
            params![from_id],
        )?;
        if !to_kinds.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO edges (src_artifact, dst_artifact, kind) \
                 VALUES (?1, ?2, ?3)",
            )?;
            for (to_id, kind) in to_kinds {
                stmt.execute(params![from_id, to_id, kind])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Outbound BFS from `start_id` to depth `max_depth` (clamped to
    /// `[1, 3]`). Returns one `EdgeRow` per traversed edge in BFS order;
    /// duplicate edges (same src+dst+kind) are emitted only once.
    /// Self-loops (`from == to`) are dropped.
    pub fn edges_from(&self, start_id: &str, max_depth: u32) -> Result<Vec<EdgeRow>> {
        let depth = max_depth.clamp(1, 3);
        let mut frontier: Vec<String> = vec![start_id.to_string()];
        let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
        visited.insert(start_id.to_string());
        let mut out: Vec<EdgeRow> = Vec::new();
        let mut current_depth = 0u32;
        // Prepare once — the same statement is rebound per frontier node.
        let mut stmt = self.conn.prepare_cached(
            "SELECT src_artifact, dst_artifact, kind FROM edges WHERE src_artifact = ?1",
        )?;
        while !frontier.is_empty() && current_depth < depth {
            current_depth += 1;
            let mut next_frontier: Vec<String> = Vec::new();
            for src in &frontier {
                let rows = stmt
                    .query_map(params![src], |row| {
                        Ok(EdgeRow {
                            from_id: row.get::<_, String>(0)?,
                            to_id: row.get::<_, String>(1)?,
                            kind: row.get::<_, String>(2)?,
                            depth: current_depth,
                        })
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                for edge in rows {
                    if edge.to_id == edge.from_id {
                        continue;
                    }
                    if visited.insert(edge.to_id.clone()) {
                        next_frontier.push(edge.to_id.clone());
                    }
                    out.push(edge);
                }
            }
            frontier = next_frontier;
        }
        Ok(out)
    }

    /// Bulk fetch every `kind = 'link'` edge in the kb. Each kb has its
    /// own sqlite, so all rows are intra-kb — no kb filter needed. Used
    /// by the SPA atlas view to draw lines between linked artifacts.
    /// Returns `(src, dst)` pairs in arbitrary order.
    pub fn link_pairs(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT src_artifact, dst_artifact FROM edges WHERE kind = 'link'")?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Inbound edges to `dst_id` — every artifact that links *here*. One
    /// [`EdgeRow`] per incoming edge (`from_id` = the linker, `depth = 1`),
    /// self-edges excluded. Backs the "Linked from" / "Referenced in notes"
    /// panels in the SPA and the `kb notes links` / `kb backlinks` CLI verbs.
    /// The reverse of [`Self::edges_from`]'s first hop; depth-1 only (a
    /// transitive "what eventually reaches here" isn't a backlink).
    pub fn backlinks_of(&self, dst_id: &str) -> Result<Vec<EdgeRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT src_artifact, kind FROM edges \
             WHERE dst_artifact = ?1 AND src_artifact != ?1 \
             ORDER BY src_artifact",
        )?;
        let rows = stmt
            .query_map(params![dst_id], |row| {
                Ok(EdgeRow {
                    from_id: row.get::<_, String>(0)?,
                    to_id: dst_id.to_string(),
                    kind: row.get::<_, String>(1)?,
                    depth: 1,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// v0.6 B2 — backlink + outlink counts for every artifact that has
    /// at least one edge. Two GROUP-BY queries; cost is O(edges) so on
    /// a personal kb (~tens of thousands of edges) this is microsecond
    /// territory. Used by the gallery list-docs route to fill the
    /// `backlinks`/`outlinks` numbers shown on the hybrid card's
    /// glyph-strip footer.
    ///
    /// Returns a map `artifact_id → (outbound, inbound)`. Artifacts
    /// with zero edges are absent from the map; the caller treats
    /// missing entries as `(0, 0)`.
    pub fn edge_counts(&self) -> Result<std::collections::HashMap<String, (u32, u32)>> {
        let mut out: std::collections::HashMap<String, (u32, u32)> =
            std::collections::HashMap::new();
        // One statement instead of two separate GROUP-BY passes: tally
        // outbound + inbound counts per artifact in a single grouped scan
        // over a UNION ALL. The resulting `(out, in)` map is identical to
        // the two-pass form (ids seen only as src get in=0 and vice versa).
        let mut q = self.conn.prepare_cached(
            "SELECT id, SUM(out_c) AS out_count, SUM(in_c) AS in_count FROM (
                 SELECT src_artifact AS id, 1 AS out_c, 0 AS in_c FROM edges
                 UNION ALL
                 SELECT dst_artifact AS id, 0 AS out_c, 1 AS in_c FROM edges
             ) GROUP BY id",
        )?;
        for row in q.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })? {
            let (id, out_c, in_c) = row?;
            out.insert(id, (out_c as u32, in_c as u32));
        }
        Ok(out)
    }

    // --- Code refs (DCB W1.A) ---------------------------------------------
    //
    // The doc→code half of invariant #2. Two tables (V0036): `code_refs_docs`
    // is the per-document header written on EVERY extraction (so a zero-ref
    // doc is distinguishable from an unscanned one and the cursor feed has
    // something monotonic to page over), `code_refs` the ordered rows.
    //
    // Unlike `record_edges`, a code-ref write NEVER bumps the storage-actor
    // index generation — see the `RecordCodeRefs` arm in `actor.rs`.

    /// Replace this artifact's code-ref extraction with `header` + `refs`.
    /// Atomic: DELETE both tables + INSERT both, one transaction — the
    /// [`Self::record_edges`] discipline, so a reindex never leaves a
    /// half-rewritten set.
    ///
    /// Returns `true` iff the extraction actually CHANGED. The comparison
    /// deliberately EXCLUDES `extracted_at` (R4 — a wall-clock candidate
    /// differs on literally EVERY call, touched-doc or not, so including it
    /// would make every no-op reindex pass look "changed") and compares
    /// `doc_hash`, `code_rev`, the counters, `truncated`, and the ORDERED ref
    /// vector. On `false` NOTHING is written — so the stored `extracted_at`
    /// means "wall clock at the write that most recently changed this doc's
    /// extraction", which is monotonic per artifact by construction and is
    /// what makes the W1.B cursor feed both cheap (a corpus-wide `kb reindex`
    /// does not re-emit every doc onto it) and forward-safe for a keyset
    /// consumer.
    pub fn record_code_refs(
        &mut self,
        header: &CodeRefHeaderRow,
        refs: &[CodeRefRow],
    ) -> Result<bool> {
        if let Some(existing) = self.code_refs_of(&header.artifact_id)? {
            let same_header = existing.header.doc_hash == header.doc_hash
                && existing.header.code_rev == header.code_rev
                && existing.header.ref_count == header.ref_count
                && existing.header.group_count == header.group_count
                && existing.header.ungrouped_count == header.ungrouped_count
                && existing.header.truncated == header.truncated;
            if same_header && existing.refs == refs {
                // No change — leave the row (and its `extracted_at`) alone.
                return Ok(false);
            }
        }

        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM code_refs WHERE artifact_id = ?1",
            params![header.artifact_id],
        )?;
        tx.execute(
            "DELETE FROM code_refs_docs WHERE artifact_id = ?1",
            params![header.artifact_id],
        )?;
        tx.execute(
            "INSERT INTO code_refs_docs \
                 (artifact_id, doc_hash, extracted_at, code_rev, ref_count, group_count, \
                  ungrouped_count, truncated) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                header.artifact_id,
                header.doc_hash,
                header.extracted_at,
                header.code_rev,
                header.ref_count,
                header.group_count,
                header.ungrouped_count,
                i64::from(header.truncated),
            ],
        )?;
        if !refs.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO code_refs \
                     (artifact_id, ordinal, kind, raw_text, path_hint, line_start, line_end, \
                      line_spans, symbol_container, symbol_member, context, context_tokens, \
                      group_key, group_label, group_anchor, declared) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?;
            for r in refs {
                stmt.execute(params![
                    header.artifact_id,
                    r.ordinal,
                    r.kind,
                    r.raw_text,
                    r.path_hint,
                    r.line_start,
                    r.line_end,
                    r.line_spans,
                    r.symbol_container,
                    r.symbol_member,
                    r.context,
                    r.context_tokens,
                    r.group_key,
                    r.group_label,
                    r.group_anchor,
                    i64::from(r.declared),
                ])?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// One artifact's extraction, refs ordered by `ordinal`. `None` when the
    /// doc has never been scanned — deliberately distinct from a scan that
    /// found nothing, which is `Some` with an empty `refs`.
    pub fn code_refs_of(&self, artifact_id: &str) -> Result<Option<CodeRefDoc>> {
        let header: Option<CodeRefHeaderRow> = self
            .conn
            .query_row(
                "SELECT artifact_id, doc_hash, extracted_at, code_rev, ref_count, group_count, \
                        ungrouped_count, truncated \
                 FROM code_refs_docs WHERE artifact_id = ?1",
                params![artifact_id],
                Self::map_code_ref_header,
            )
            .optional()?;
        let Some(header) = header else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, ordinal, kind, raw_text, path_hint, line_start, line_end, \
                    line_spans, symbol_container, symbol_member, context, context_tokens, \
                    group_key, group_label, group_anchor, declared \
             FROM code_refs WHERE artifact_id = ?1 ORDER BY ordinal",
        )?;
        let refs = stmt
            .query_map(params![artifact_id], Self::map_code_ref_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        Ok(Some(CodeRefDoc { header, refs }))
    }

    /// Keyset page over the corpus, ASCENDING `(extracted_at, artifact_id)`.
    /// `after` is the previous page's last `(extracted_at, artifact_id)`.
    /// `with_refs = false` returns headers only (`refs` empty) for a cheap
    /// what-changed walk.
    ///
    /// The `WHERE` is spelled out rather than using sqlite's row-value form
    /// so `idx_code_refs_docs_cursor` stays usable; ref bodies are fetched
    /// with ONE `artifact_id IN (…)` statement and bucketed in Rust — never
    /// N+1.
    pub fn code_refs_feed(
        &self,
        after: Option<(i64, &str)>,
        limit: u32,
        with_refs: bool,
    ) -> Result<Vec<CodeRefDoc>> {
        let limit = limit.max(1) as i64;
        let headers: Vec<CodeRefHeaderRow> = match after {
            Some((ts, id)) => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT artifact_id, doc_hash, extracted_at, code_rev, ref_count, \
                            group_count, ungrouped_count, truncated \
                     FROM code_refs_docs \
                     WHERE extracted_at > ?1 OR (extracted_at = ?1 AND artifact_id > ?2) \
                     ORDER BY extracted_at ASC, artifact_id ASC LIMIT ?3",
                )?;
                let rows = stmt
                    .query_map(params![ts, id, limit], Self::map_code_ref_header)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            }
            None => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT artifact_id, doc_hash, extracted_at, code_rev, ref_count, \
                            group_count, ungrouped_count, truncated \
                     FROM code_refs_docs \
                     ORDER BY extracted_at ASC, artifact_id ASC LIMIT ?1",
                )?;
                let rows = stmt
                    .query_map(params![limit], Self::map_code_ref_header)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            }
        };
        let mut docs: Vec<CodeRefDoc> = headers
            .into_iter()
            .map(|header| CodeRefDoc {
                header,
                refs: Vec::new(),
            })
            .collect();

        if with_refs && !docs.is_empty() {
            let ids: Vec<String> = docs.iter().map(|d| d.header.artifact_id.clone()).collect();
            let placeholders = std::iter::repeat_n("?", ids.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT artifact_id, ordinal, kind, raw_text, path_hint, line_start, line_end, \
                        line_spans, symbol_container, symbol_member, context, context_tokens, \
                        group_key, group_label, group_anchor, declared \
                 FROM code_refs WHERE artifact_id IN ({placeholders}) ORDER BY artifact_id, ordinal"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let mut by_id: std::collections::HashMap<String, Vec<CodeRefRow>> =
                std::collections::HashMap::new();
            for row in stmt.query_map(
                rusqlite::params_from_iter(ids.iter()),
                Self::map_code_ref_row,
            )? {
                let (id, r) = row?;
                by_id.entry(id).or_default().push(r);
            }
            for d in &mut docs {
                if let Some(rows) = by_id.remove(&d.header.artifact_id) {
                    d.refs = rows;
                }
            }
        }
        Ok(docs)
    }

    /// CT-B3 — reverse lookup: every doc with a `code_refs` row whose
    /// `path_hint` EXACTLY matches `path`. Backs `?by_target=` on the feed
    /// route (`kb refs --by-target`) so "every doc citing path P" resolves
    /// to an artifact-id set in one query rather than a corpus-wide cursor
    /// walk. Unlike [`Self::code_refs_feed`] this is a complete resolution,
    /// not a page — the caller returns every match with no `next_cursor`.
    /// Same no-N+1 discipline as the feed: one `IN (artifact_id)` query for
    /// headers, one for ref bodies (skipped entirely when `with_refs` is
    /// false).
    pub fn code_refs_by_target(&self, path: &str, with_refs: bool) -> Result<Vec<CodeRefDoc>> {
        let mut id_stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT artifact_id FROM code_refs WHERE path_hint = ?1")?;
        let ids: Vec<String> = id_stmt
            .query_map(params![path], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let header_sql = format!(
            "SELECT artifact_id, doc_hash, extracted_at, code_rev, ref_count, \
                    group_count, ungrouped_count, truncated \
             FROM code_refs_docs WHERE artifact_id IN ({placeholders}) \
             ORDER BY extracted_at ASC, artifact_id ASC"
        );
        let mut stmt = self.conn.prepare(&header_sql)?;
        let headers: Vec<CodeRefHeaderRow> = stmt
            .query_map(
                rusqlite::params_from_iter(ids.iter()),
                Self::map_code_ref_header,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        let mut docs: Vec<CodeRefDoc> = headers
            .into_iter()
            .map(|header| CodeRefDoc {
                header,
                refs: Vec::new(),
            })
            .collect();

        if with_refs && !docs.is_empty() {
            let refs_sql = format!(
                "SELECT artifact_id, ordinal, kind, raw_text, path_hint, line_start, line_end, \
                        line_spans, symbol_container, symbol_member, context, context_tokens, \
                        group_key, group_label, group_anchor, declared \
                 FROM code_refs WHERE artifact_id IN ({placeholders}) ORDER BY artifact_id, ordinal"
            );
            let mut stmt = self.conn.prepare(&refs_sql)?;
            let mut by_id: std::collections::HashMap<String, Vec<CodeRefRow>> =
                std::collections::HashMap::new();
            for row in stmt.query_map(
                rusqlite::params_from_iter(ids.iter()),
                Self::map_code_ref_row,
            )? {
                let (id, r) = row?;
                by_id.entry(id).or_default().push(r);
            }
            for d in &mut docs {
                if let Some(rows) = by_id.remove(&d.header.artifact_id) {
                    d.refs = rows;
                }
            }
        }
        Ok(docs)
    }

    // --- CT-F5 corpus-health SLOs ------------------------------------------
    //
    // Three cheap aggregate reads (one per sqlite-backed indicator) plus the
    // append-only snapshot log. Every one of these is a COUNT over a table
    // that already exists — the SLO surface adds no scan the corpus wasn't
    // already paying for elsewhere, and it never writes anything a reader
    // could mistake for truth about a document.

    /// CT-F5 — `(total_hints, path_shaped_hints)` over this kb's `code_refs`.
    ///
    /// The numerator is [`crate::slo::CODEREF_PATH_SHAPED_KINDS`] — the
    /// closed set of PATH-shaped kinds, single-sourced there and bound into
    /// the `IN (…)` below so the documented definition and the predicate that
    /// implements it cannot drift. The denominator is every extracted row:
    /// symbol/issue/external hints are real extractions and belong in the
    /// total, just never in the numerator. See
    /// `kb_core::slo::SloKey::CoderefResolutionPct` for the ONE definition
    /// this implements.
    ///
    /// NEVER a kb-code call (invariant #2): kb has no checkout, so this is a
    /// structural shape count, not a resolution result.
    pub fn code_ref_shape_counts(&self) -> Result<(u64, u64)> {
        let kinds = crate::slo::CODEREF_PATH_SHAPED_KINDS;
        let placeholders = vec!["?"; kinds.len()].join(",");
        let sql = format!(
            "SELECT COUNT(*), \
                    COALESCE(SUM(CASE WHEN kind IN ({placeholders}) THEN 1 ELSE 0 END), 0) \
             FROM code_refs"
        );
        let (total, shaped): (i64, i64) =
            self.conn
                .query_row(&sql, rusqlite::params_from_iter(kinds.iter()), |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        Ok((i64_as_u64_sat(total), i64_as_u64_sat(shaped)))
    }

    /// CT-F5 — the newest `sessions.started_at` in this kb, or `None` when the
    /// table is empty. Backs the capture-freshness indicator. `started_at`
    /// (not `ended_at`, not an artifact mtime) is the session's own clock and
    /// the column every newest-capture ordering already keys on.
    pub fn sessions_newest_started_at(&self) -> Result<Option<i64>> {
        let v: Option<i64> =
            self.conn
                .query_row("SELECT MAX(started_at) FROM sessions", [], |r| r.get(0))?;
        Ok(v)
    }

    /// Whether a session read could return anything from this kb: it holds a
    /// capture, or a recall-ledger row (live-serve rows need no capture). The
    /// other `session_*` tables are only ever read through a `sessions` row.
    pub fn has_session_rows(&self) -> Result<bool> {
        let v: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions) OR EXISTS(SELECT 1 FROM memory_recalls)",
            [],
            |r| r.get(0),
        )?;
        Ok(v)
    }

    /// CT-F5 — which of `session_ids` have a `sessions` row here. Presence
    /// only: the orphan indicator needs a set-membership answer, not a row, so
    /// this is a one-column projection rather than a
    /// [`Self::sessions_get_many`] call that would map 31 columns per hit.
    /// Multi-capture (invariant #11) is irrelevant to presence — one row or
    /// fifty, the id is present either way — so there is no newest-capture
    /// tie-break here.
    pub fn session_ids_present(&self, session_ids: &[String]) -> Result<Vec<String>> {
        if session_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; session_ids.len()].join(",");
        let sql = format!(
            "SELECT DISTINCT session_id FROM sessions WHERE session_id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(session_ids.iter()), |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// CT-F5 — record one capture's CT-A3 recall parse census (V0039).
    ///
    /// A plain UPDATE, deliberately NOT folded into [`Self::sessions_upsert`]'s
    /// column list: the census is derived by a DIFFERENT hook
    /// (`memory-recall-ledger`, which runs immediately after
    /// `session-capture` in `default_hooks()`'s sequential order), and keeping
    /// it out of the upsert's `ON CONFLICT DO UPDATE SET` means a later
    /// re-capture of the same artifact can never clobber it back to NULL.
    ///
    /// Returns the number of rows updated — `0` when no `sessions` row exists
    /// for this artifact (its capture hook failed). That is a silent no-op by
    /// design: the census stays NULL, and the indicator reports `unknown`
    /// rather than inventing a zero.
    pub fn sessions_set_recall_census(
        &mut self,
        artifact_id: &str,
        marker_parsed: u32,
        fallback_parsed: u32,
        failed: u32,
    ) -> Result<usize> {
        let n = self.conn.execute(
            "UPDATE sessions SET recall_marker_parsed = ?2, recall_fallback_parsed = ?3, \
                                 recall_failed = ?4 \
             WHERE artifact_id = ?1",
            params![
                artifact_id,
                i64::from(marker_parsed),
                i64::from(fallback_parsed),
                i64::from(failed),
            ],
        )?;
        Ok(n)
    }

    /// CT-F5 — `(marker_parsed, fallback_parsed, failed, censused_captures)`
    /// summed over this kb's censused captures.
    ///
    /// Scoped to the NEWEST capture per session via [`newest_capture_pred`]
    /// (invariant #11): a long session is captured at every Stop, so summing
    /// every row would weight one session's injections once per capture and
    /// tilt the corpus-wide rate toward whatever the chattiest session did.
    ///
    /// Rows whose census is NULL (captures predating V0039 — never
    /// backfilled) are excluded from BOTH the sums and the capture count, so a
    /// pre-census corpus answers `(0,0,0,0)` and the indicator reads
    /// `unknown`, not a fabricated 0%.
    pub fn sessions_recall_census_totals(&self) -> Result<(u64, u64, u64, u64)> {
        // PF-R1 (V0040) — self-referential (this row against its OWN
        // session_id group), so it reads the materialized flag directly
        // instead of going through `newest_capture_pred`'s subquery.
        let sql = "SELECT COALESCE(SUM(recall_marker_parsed), 0), \
                    COALESCE(SUM(recall_fallback_parsed), 0), \
                    COALESCE(SUM(recall_failed), 0), \
                    COUNT(*) \
             FROM sessions \
             WHERE recall_marker_parsed IS NOT NULL AND is_newest = 1";
        let (m, f, x, n): (i64, i64, i64, i64) = self.conn.query_row(sql, [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok((
            i64_as_u64_sat(m),
            i64_as_u64_sat(f),
            i64_as_u64_sat(x),
            i64_as_u64_sat(n),
        ))
    }

    /// CT-F5 — append one `kb slo snapshot` run to the append-only log: one
    /// row per indicator, all sharing `taken_at_unix` (that shared instant IS
    /// the run's identity — see the V0039 header for why there is no run id).
    ///
    /// APPEND-ONLY, literally: this is the only write path to `slo_snapshots`,
    /// and it only ever INSERTs. There is deliberately NO dedup-on-unchanged
    /// (the `atlas_snapshots` `coord_hash` skip would be wrong here — a
    /// flat-lining indicator is itself the signal, so every run must land) and
    /// no prune. One transaction so a run is all-or-nothing: a half-written
    /// run would read as a corpus that briefly lost three indicators.
    pub fn slo_snapshot_append(
        &mut self,
        taken_at_unix: i64,
        indicators: &[crate::slo::SloIndicator],
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO slo_snapshots (taken_at_unix, indicator, value, target, status) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for i in indicators {
                stmt.execute(params![
                    taken_at_unix,
                    i.key,
                    i.value,
                    i.target,
                    i.status.as_str(),
                ])?;
            }
        }
        tx.commit()?;
        Ok(indicators.len())
    }

    /// CT-F5 — the newest `limit` snapshot rows, newest-first. Matches
    /// `idx_slo_snapshots_taken`'s `(taken_at_unix DESC, id DESC)` so runs
    /// inside the same second page deterministically.
    pub fn slo_snapshots_list(&self, limit: u32) -> Result<Vec<SloSnapshotRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, taken_at_unix, indicator, value, target, status \
             FROM slo_snapshots ORDER BY taken_at_unix DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok(SloSnapshotRow {
                    id: r.get(0)?,
                    taken_at_unix: r.get(1)?,
                    indicator: r.get(2)?,
                    value: r.get(3)?,
                    target: r.get(4)?,
                    status: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn map_code_ref_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<CodeRefHeaderRow> {
        Ok(CodeRefHeaderRow {
            artifact_id: row.get(0)?,
            doc_hash: row.get(1)?,
            extracted_at: row.get(2)?,
            code_rev: row.get(3)?,
            ref_count: row.get::<_, i64>(4)? as u32,
            group_count: row.get::<_, i64>(5)? as u32,
            ungrouped_count: row.get::<_, i64>(6)? as u32,
            truncated: row.get::<_, i64>(7)? != 0,
        })
    }

    fn map_code_ref_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, CodeRefRow)> {
        Ok((
            row.get::<_, String>(0)?,
            CodeRefRow {
                ordinal: row.get::<_, i64>(1)? as u32,
                kind: row.get(2)?,
                raw_text: row.get(3)?,
                path_hint: row.get(4)?,
                line_start: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                line_end: row.get::<_, Option<i64>>(6)?.map(|v| v as u32),
                line_spans: row.get(7)?,
                symbol_container: row.get(8)?,
                symbol_member: row.get(9)?,
                context: row.get(10)?,
                context_tokens: row.get(11)?,
                group_key: row.get(12)?,
                group_label: row.get(13)?,
                group_anchor: row.get(14)?,
                declared: row.get::<_, i64>(15)? != 0,
            },
        ))
    }

    // --- Atlas labels (W1.B) ---------------------------------------------
    //
    // Deterministic c-TF-IDF cluster labels (`kb_core::atlas_labels`),
    // recomputed whole-kb on every atlas recompute/recluster. One row per
    // (cluster, rank); `set_atlas_labels` replaces the ENTIRE table in one
    // transaction — same replace-the-set shape as `record_edges`, but
    // whole-kb rather than per-`from_id` since a recompute reassigns every
    // cluster at once. Writing this table must NOT bump the storage-actor
    // index generation (invariant #15) — it never touches the lance
    // row-set, exactly like `update_atlas`.

    /// Replace every `atlas_labels` row with `labels`. Idempotent: an empty
    /// `labels` slice just clears the table (e.g. an atlas recompute that
    /// found zero clusterable docs).
    pub fn set_atlas_labels(&mut self, labels: &[AtlasLabelRow]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM atlas_labels", [])?;
        if !labels.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO atlas_labels (cluster, rank, term, tf, ft, score, computed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for l in labels {
                stmt.execute(params![
                    l.cluster,
                    l.rank,
                    l.term,
                    l.tf,
                    l.ft,
                    l.score,
                    l.computed_at
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Every stored label, ordered `(cluster, rank)` — the same order the
    /// `PRIMARY KEY` enforces, made explicit so callers don't depend on
    /// SQLite's incidental physical order.
    pub fn atlas_labels(&self) -> Result<Vec<AtlasLabelRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT cluster, rank, term, tf, ft, score, computed_at \
             FROM atlas_labels ORDER BY cluster, rank",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AtlasLabelRow {
                    cluster: row.get(0)?,
                    rank: row.get(1)?,
                    term: row.get(2)?,
                    tf: row.get(3)?,
                    ft: row.get(4)?,
                    score: row.get(5)?,
                    computed_at: row.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // --- Atlas frames / time-lapse (W3 T-a, V0028) ------------------------
    //
    // One `atlas_snapshots` row per atlas recompute/recluster whose
    // coordinates actually changed, plus its `atlas_snapshot_points`. See
    // `migrations/V0028__atlas_snapshots.sql` for why this is sqlite and not
    // lance columns (one column set = one layout), and for the two honesty
    // caveats every consumer needs: frames start EMPTY and cluster ids
    // RENUMBER between frames (`kmeans_lloyd` seeds by array position and
    // reseeds empty clusters randomly), so colours must be remapped per
    // frame.
    //
    // W3 T-d amendment: `provenance = 'reconstructed'` frames
    // (`atlas::backfill_reconstructed_frames`) can seed an empty timeline —
    // today's embeddings laid out over each past cut point's doc subset.
    // The migration header's "a historical backfill is IMPOSSIBLE" still
    // holds for TRUE history (nothing retains a past layout or embedding);
    // a reconstruction is a different, weaker claim and is labelled as one
    // on every surface (see [`FrameProvenance`]).
    //
    // Writing a frame must NOT bump the storage-actor index generation
    // (invariant #15) — same rule as `update_atlas`/`set_atlas_labels`.

    /// Insert one atlas frame + its points in ONE transaction, then prune to
    /// the newest [`DEFAULT_ATLAS_FRAMES_KEEP`] frames.
    ///
    /// Deduped on `coord_hash` ([`atlas_frame_coord_hash`]): if the computed
    /// hash equals the NEWEST stored frame's hash, nothing is written and
    /// `Ok(None)` is returned — a recompute that changed nothing is not a
    /// frame, and the time-lapse would otherwise fill with identical stills
    /// on every idle reindex. Otherwise the new row id is returned.
    ///
    /// `point_count`/`cluster_count` are derived from `points`, never
    /// caller-supplied, so they can't drift from the stored rows.
    pub fn atlas_frame_insert(
        &mut self,
        frame: &NewAtlasFrame,
        points: &[AtlasFramePoint],
    ) -> Result<Option<i64>> {
        let coord_hash = atlas_frame_coord_hash(points);
        let newest: Option<String> = self
            .conn
            .prepare_cached(
                "SELECT coord_hash FROM atlas_snapshots \
                 ORDER BY created_at_unix DESC, id DESC LIMIT 1",
            )?
            .query_row([], |r| r.get::<_, String>(0))
            .optional()?;
        if newest.as_deref() == Some(coord_hash.as_str()) {
            return Ok(None);
        }

        let cluster_count = points
            .iter()
            .map(|p| p.cluster)
            .collect::<std::collections::BTreeSet<_>>()
            .len() as i64;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO atlas_snapshots \
                (created_at_unix, point_count, cluster_count, layout, coord_hash, provenance) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                frame.created_at_unix,
                points.len() as i64,
                cluster_count,
                frame.layout,
                coord_hash,
                frame.provenance.as_str(),
            ],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO atlas_snapshot_points \
                    (snapshot_id, artifact_id, x, y, cluster) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for p in points {
                stmt.execute(params![
                    id,
                    p.artifact_id,
                    p.x as f64,
                    p.y as f64,
                    p.cluster
                ])?;
            }
        }
        // Prune INSIDE the same transaction: a frame write either lands
        // fully-pruned or not at all, so the retention bound can't be left
        // violated by a crash between the two statements.
        prune_atlas_frames(&tx, DEFAULT_ATLAS_FRAMES_KEEP as i64)?;
        tx.commit()?;
        Ok(Some(id))
    }

    /// Frame metadata, newest first, capped at `limit` (no points — the
    /// timeline list stays cheap).
    pub fn atlas_frames(&self, limit: u32) -> Result<Vec<AtlasFrameRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, created_at_unix, point_count, cluster_count, layout, coord_hash, provenance \
             FROM atlas_snapshots ORDER BY created_at_unix DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(AtlasFrameRow {
                    id: row.get(0)?,
                    created_at_unix: row.get(1)?,
                    point_count: row.get(2)?,
                    cluster_count: row.get(3)?,
                    layout: row.get(4)?,
                    coord_hash: row.get(5)?,
                    provenance: row.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every point of one frame, ordered by `artifact_id` — the SAME order
    /// [`atlas_frame_coord_hash`] hashes, so a caller can re-derive the hash
    /// from a read-back frame and verify it.
    pub fn atlas_frame_points(&self, snapshot_id: i64) -> Result<Vec<AtlasFramePoint>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, x, y, cluster FROM atlas_snapshot_points \
             WHERE snapshot_id = ?1 ORDER BY artifact_id",
        )?;
        let rows = stmt
            .query_map(params![snapshot_id], |row| {
                Ok(AtlasFramePoint {
                    artifact_id: row.get(0)?,
                    x: row.get::<_, f64>(1)? as f32,
                    y: row.get::<_, f64>(2)? as f32,
                    cluster: row.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Drop all but the newest `keep` frames. Returns frames deleted (their
    /// points go with them via `ON DELETE CASCADE` — `foreign_keys` is ON in
    /// [`Db::open`]). Exposed for an explicit operator prune; the insert
    /// path already prunes itself.
    pub fn atlas_frames_prune(&mut self, keep: u32) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let n = prune_atlas_frames(&tx, keep as i64)?;
        tx.commit()?;
        Ok(n)
    }

    // --- History (v0.6+ H1) ---------------------------------------------

    /// Begin or resume a visit for `artifact_id`. The 30-minute gap rule:
    /// if the most recent open for this artifact was bumped within the
    /// last 30 minutes, treat this as the same visit — bump `updated_at`
    /// on the existing row and return the prior scroll. Otherwise
    /// INSERT a new row with scroll_y = 0.
    ///
    /// `is_new_visit` in the result lets the HTTP layer emit the
    /// `history.recorded` SSE only on actual inserts; bumps are silent
    /// so the SPA gallery doesn't refresh on every tab reload.
    ///
    /// `source` (GC-B5) is only stamped on a brand-new row — a bump of an
    /// existing visit within the 30-min gap leaves the original opener's
    /// `source` untouched (append-only, invariant #8: a resume doesn't
    /// retroactively relabel who started the visit). A web-class open never
    /// resumes a `cli` row (it starts its own visit); a `cli` open still
    /// resumes the newest row of any source, but never extends a person's visit:
    /// `updated_at` of a website or reader row is when that person was last
    /// there, and "new answer" measures from it.
    pub fn history_record_open(
        &mut self,
        artifact_id: &str,
        now_unix: i64,
        source: Option<&str>,
        user: &str,
    ) -> Result<OpenResult> {
        use crate::reading::VISIT_GAP_SECS;
        // Visit-gap dedup is per (artifact_id, user) — two users within
        // 30 min get SEPARATE rows (v0.34 X1). A web-class open (`None` or
        // `"web"`) only ever resumes a web-class row: a `kb read`/`cat` cli
        // row must not swallow the operator's real browser visit into a
        // cli-labelled row (that visit is what since-visit measures from).
        // A cli open keeps the old lookup (newest row of any source).
        // A reader open only resumes a reader row: its scroll columns count
        // words, a web row's count pixels.
        let resume_sql = match source {
            None | Some("web") => {
                "SELECT id, scroll_y, updated_at, source, started_at FROM history
                 WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
                   AND (source IS NULL OR source = 'web')
                 ORDER BY started_at DESC, id DESC LIMIT 1"
            }
            Some("reader") => {
                "SELECT id, scroll_y, updated_at, source, started_at FROM history
                 WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
                   AND source = 'reader'
                 ORDER BY started_at DESC, id DESC LIMIT 1"
            }
            Some(_) => {
                "SELECT id, scroll_y, updated_at, source, started_at FROM history
                 WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
                 ORDER BY started_at DESC LIMIT 1"
            }
        };
        type Row = (i64, i64, i64, Option<String>, i64);
        let existing: Option<Row> = self
            .conn
            .query_row(resume_sql, params![artifact_id, user], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?;
        // A website visit is over once the place was moved on the reader
        // surface or marked unread after it began: neither its scroll offset nor
        // its cumulative counters may come back with the next open, which starts
        // at the place instead.
        let web_class = matches!(source, None | Some("web"));
        let moved_at: Option<i64> = if web_class && self.records_reading {
            self.conn
                .query_row(
                    "SELECT max(CASE WHEN mark = 'unread' THEN updated_at ELSE 0 END,
                                CASE WHEN source = 'reader' THEN moved_at ELSE 0 END)
                     FROM reading_places WHERE artifact_id = ?1 AND \"user\" = ?2",
                    params![artifact_id, user],
                    |r| r.get(0),
                )
                .optional()?
                .filter(|at| *at > 0)
        } else {
            None
        };
        let place_moved =
            moved_at.is_some_and(|at| existing.as_ref().is_none_or(|row| at >= row.4));
        if let Some((id, scroll_y, updated_at, row_source, _)) = existing {
            if !place_moved && now_unix - updated_at < VISIT_GAP_SECS {
                if source != Some("cli") || row_source.as_deref() == Some("cli") {
                    self.conn.execute(
                        "UPDATE history SET updated_at = ?1 WHERE id = ?2",
                        params![now_unix, id],
                    )?;
                }
                return Ok(OpenResult {
                    id,
                    scroll_y,
                    is_new_visit: false,
                    place_moved,
                });
            }
        }
        self.conn.execute(
            "INSERT INTO history (kind, artifact_id, scroll_y, scroll_max, started_at, updated_at, source, \"user\")
             VALUES ('open', ?1, 0, 0, ?2, ?2, ?3, ?4)",
            params![artifact_id, now_unix, source, user],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(OpenResult {
            id,
            scroll_y: 0,
            is_new_visit: true,
            place_moved,
        })
    }

    /// UPDATE scroll position on an existing open visit. Returns the
    /// number of rows updated — 0 means the visit_id doesn't exist or
    /// isn't an open-kind row (caller should 404).
    pub fn history_update_scroll(
        &mut self,
        visit_id: i64,
        scroll_y: i64,
        scroll_max: i64,
        now_unix: i64,
    ) -> Result<usize> {
        // scroll_y_max is the per-visit high-water mark — bumped via
        // SQLite's max() builtin so the SPA's "fully read" chip stays
        // sticky once the user reaches the bottom even if they later
        // scroll back up. scroll_y itself still tracks the current
        // position for resume.
        let rows = self.conn.execute(
            "UPDATE history SET scroll_y = ?1, scroll_max = ?2,
                                scroll_y_max = max(scroll_y_max, ?1),
                                updated_at = ?3
             WHERE id = ?4 AND kind = 'open'",
            params![scroll_y, scroll_max, now_unix, visit_id],
        )?;
        Ok(rows)
    }

    /// Record a search query. If the most recent `search` row holds the
    /// identical query within the last 5 seconds, bump its `updated_at`
    /// and return its id (deduplicates accidental double-fires from
    /// SPA Enter + click-result). Otherwise INSERT.
    pub fn history_record_search(&mut self, query: &str, now_unix: i64, user: &str) -> Result<i64> {
        const DEDUP_WINDOW_SECS: i64 = 5;
        // Dedup window is per (query, user) (v0.34 X1).
        let existing: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT id, updated_at FROM history
                 WHERE kind = 'search' AND query = ?1 AND \"user\" = ?2
                 ORDER BY started_at DESC LIMIT 1",
                params![query, user],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, updated_at)) = existing {
            if now_unix - updated_at < DEDUP_WINDOW_SECS {
                self.conn.execute(
                    "UPDATE history SET updated_at = ?1 WHERE id = ?2",
                    params![now_unix, id],
                )?;
                return Ok(id);
            }
        }
        self.conn.execute(
            "INSERT INTO history (kind, query, started_at, updated_at, \"user\")
             VALUES ('search', ?1, ?2, ?2, ?3)",
            params![query, now_unix, user],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record a comment-author event. Always inserts a new row (the
    /// route handler decides whether the upstream save was a "new
    /// comment" vs an edit/resolve and only calls this for the former).
    pub fn history_record_comment(
        &mut self,
        artifact_id: &str,
        comment_id: &str,
        now_unix: i64,
        user: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO history (kind, artifact_id, comment_id, started_at, updated_at, \"user\")
             VALUES ('comment', ?1, ?2, ?3, ?3, ?4)",
            params![artifact_id, comment_id, now_unix, user],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// v0.40 TN2 — delete the ledger row for ONE comment: the exact inverse
    /// of [`Self::history_record_comment`], and the only per-row delete in
    /// this file (everything else here is a purge or a retention window).
    /// It fires on the one transition that must un-write history — a comment
    /// raised PUBLIC and later flipped to a private note.
    ///
    /// Why a delete rather than a filter on the read side: the ledger row
    /// carries no visibility bit, and the surfaces that count
    /// `kind = 'comment'` — daycard's `pivot_activity`, the history
    /// calendar's per-day grid, the `kind=` list, the timeline — are all
    /// deliberately unfiltered because they have no `.review/` to join
    /// against. A row left behind keeps proving the note exists on every one
    /// of them, and an overcount is the direction that leaks.
    ///
    /// `artifact_id` is part of the predicate, not decoration: comment ids
    /// are minted per artifact, and the delete must not reach into another
    /// artifact that happens to carry the same id. Returns the rows deleted;
    /// `0` is the normal answer for a note that was created private and
    /// therefore never got a row.
    pub fn history_forget_comment(&mut self, artifact_id: &str, comment_id: &str) -> Result<usize> {
        // No index on `comment_id`, so this is a scan of the retention-bounded
        // `history` table — one row per visit/comment, pruned by
        // `retention_prune`, and hit once per note transition (not per read).
        Ok(self.conn.execute(
            "DELETE FROM history
             WHERE kind = 'comment' AND artifact_id = ?1 AND comment_id = ?2",
            params![artifact_id, comment_id],
        )?)
    }

    /// Newest-first list of history rows. `limit` clamps the page size;
    /// `before_unix` (exclusive cursor on `started_at`) and `kind_filter`
    /// are optional. Pass `kind_filter = None` for the full timeline.
    pub fn history_list(
        &self,
        limit: u32,
        before_unix: Option<i64>,
        kind_filter: Option<&str>,
        user: Option<&str>,
    ) -> Result<Vec<HistoryRow>> {
        let mut sql = String::from(
            "SELECT id, kind, artifact_id, query, comment_id, scroll_y, scroll_max,
                    scroll_y_max, started_at, updated_at, source, \"user\"
             FROM history WHERE 1=1",
        );
        if before_unix.is_some() {
            sql.push_str(" AND started_at < ?");
        }
        if kind_filter.is_some() {
            sql.push_str(" AND kind = ?");
        }
        if user.is_some() {
            sql.push_str(" AND \"user\" = ?");
        }
        // Tie-break same-second inserts by rowid DESC so the list is
        // deterministically newest-first even when several writes land
        // within the same unix-second boundary (the route is a hot path
        // for the SPA gallery; tests rely on stable ordering).
        sql.push_str(" ORDER BY started_at DESC, id DESC LIMIT ?");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let limit_i64 = limit as i64;
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
        if let Some(b) = before_unix.as_ref() {
            params_vec.push(b);
        }
        if let Some(k) = kind_filter.as_ref() {
            params_vec.push(k);
        }
        if let Some(u) = user.as_ref() {
            params_vec.push(u);
        }
        params_vec.push(&limit_i64);
        let rows = stmt
            .query_map(params_vec.as_slice(), |row| {
                Ok(HistoryRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    artifact_id: row.get(2)?,
                    query: row.get(3)?,
                    comment_id: row.get(4)?,
                    scroll_y: row.get(5)?,
                    scroll_max: row.get(6)?,
                    scroll_y_max: row.get(7)?,
                    started_at_unix: row.get(8)?,
                    updated_at_unix: row.get(9)?,
                    source: row.get(10)?,
                    user: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // --- Reading progress (RP-track, V0014) ----------------------------

    /// UPSERT the per-section reading rows for one visit. The client sends
    /// CUMULATIVE per-visit dwell_ms/enters (seeded on a 30-min resume from
    /// `reading_state_for_visit`), so every numeric field is max()-merged —
    /// a re-sent beacon, or a remount that restored prior state, can never
    /// double-count or regress. Returns the number of section rows written.
    /// The FK on visit_id means a missing visit errors; the route gates with
    /// `reading_set_active` first.
    pub fn reading_upsert_sections(
        &mut self,
        visit_id: i64,
        artifact_id: &str,
        sections: &[SectionDwell],
        now_unix: i64,
    ) -> Result<usize> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO reading_sections
                   (visit_id, artifact_id, section_id, section_idx, section_text, level,
                    words, content_px, dwell_ms, enters, first_at, last_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
                 ON CONFLICT(visit_id, section_id) DO UPDATE SET
                   section_idx  = excluded.section_idx,
                   section_text = excluded.section_text,
                   level        = excluded.level,
                   words        = max(words, excluded.words),
                   content_px   = max(content_px, excluded.content_px),
                   dwell_ms     = max(dwell_ms, excluded.dwell_ms),
                   enters       = max(enters, excluded.enters),
                   last_at      = excluded.last_at",
            )?;
            for s in sections {
                stmt.execute(params![
                    visit_id,
                    artifact_id,
                    s.section_id,
                    s.section_idx,
                    s.section_text,
                    s.level,
                    s.words,
                    s.content_px,
                    s.dwell_ms,
                    s.enters,
                    now_unix,
                ])?;
            }
        }
        tx.commit()?;
        Ok(sections.len())
    }

    /// Set the per-visit active-reading roll-up. `active_ms` is max()-merged
    /// (the client value is cumulative-across-the-visit via seed-on-open, so
    /// max is correct); `last_section` (the stop-point) is updated when
    /// provided (COALESCE keeps a known stop-point when a beacon carries no
    /// active section). Returns rows-affected — 0 means the visit is unknown
    /// or not an open row. This is the visit-existence gate the reading
    /// endpoint calls BEFORE upserting sections.
    pub fn reading_set_active(
        &mut self,
        visit_id: i64,
        active_ms: i64,
        last_section: Option<&str>,
        now_unix: i64,
    ) -> Result<usize> {
        let rows = self.conn.execute(
            "UPDATE history SET active_ms = max(active_ms, ?1),
                                last_section = COALESCE(?2, last_section),
                                updated_at = ?3
             WHERE id = ?4 AND kind = 'open'",
            params![active_ms, last_section, now_unix, visit_id],
        )?;
        Ok(rows)
    }

    /// Resume baseline for a visit (seed-on-open, F6): its prior `active_ms`,
    /// stop-point, and per-section cumulative dwell/enters, so the iframe
    /// runtime restores its counters on a 30-min resume and its cumulative
    /// beacons never regress. Empty/zero for a brand-new visit.
    pub fn reading_state_for_visit(&self, visit_id: i64) -> Result<ReadingResume> {
        let head: Option<(i64, Option<String>)> = self
            .conn
            .query_row(
                "SELECT active_ms, last_section FROM history WHERE id = ?1 AND kind = 'open'",
                params![visit_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (active_ms, last_section) = head.unwrap_or((0, None));
        let mut stmt = self.conn.prepare_cached(
            "SELECT section_id, dwell_ms, enters FROM reading_sections WHERE visit_id = ?1",
        )?;
        let sections = stmt
            .query_map(params![visit_id], |row| {
                Ok(ReadingSeedSection {
                    section_id: row.get(0)?,
                    dwell_ms: row.get(1)?,
                    enters: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ReadingResume {
            active_ms,
            last_section,
            sections,
        })
    }

    /// All inputs for one artifact's reading summary: every section row
    /// (across visits) + the per-visit roll-ups. Fed straight into
    /// `crate::reading::summarize`.
    #[allow(clippy::type_complexity)]
    /// Section rows + visit roll-ups for an artifact's reading summary.
    /// When `user` is `Some`, only that user's open visits (and their
    /// section rows) are included — v0.34 Y1 per-user reading summary.
    /// `None` = all users (legacy / team-narration paths).
    pub fn reading_inputs_for_artifact(
        &self,
        artifact_id: &str,
        user: Option<&str>,
    ) -> Result<(
        Vec<crate::reading::ReadingSectionRow>,
        Vec<crate::reading::VisitRollup>,
    )> {
        let (ssql, vsql) = if user.is_some() {
            (
                "SELECT rs.visit_id, rs.section_id, rs.section_idx, rs.section_text, rs.level,
                        rs.words, rs.content_px, rs.dwell_ms, rs.enters, rs.first_at, rs.last_at
                 FROM reading_sections rs
                 INNER JOIN history h ON h.id = rs.visit_id
                 WHERE rs.artifact_id = ?1 AND h.kind = 'open' AND h.\"user\" = ?2
                   AND (h.source IS NULL OR h.source IN ('web', 'reader'))
                 ORDER BY rs.section_idx, rs.visit_id",
                "SELECT id, started_at, updated_at, scroll_y_max, scroll_max, active_ms, last_section,
                        CASE WHEN source = 'reader' THEN scroll_max END
                 FROM history WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
                   AND (source IS NULL OR source IN ('web', 'reader'))
                 ORDER BY started_at",
            )
        } else {
            (
                "SELECT visit_id, section_id, section_idx, section_text, level, words, content_px,
                        dwell_ms, enters, first_at, last_at
                 FROM reading_sections WHERE artifact_id = ?1 ORDER BY section_idx, visit_id",
                "SELECT id, started_at, updated_at, scroll_y_max, scroll_max, active_ms, last_section,
                        CASE WHEN source = 'reader' THEN scroll_max END
                 FROM history WHERE kind = 'open' AND artifact_id = ?1
                   AND (source IS NULL OR source IN ('web', 'reader'))
                 ORDER BY started_at",
            )
        };
        let mut sstmt = self.conn.prepare_cached(ssql)?;
        let sections = if let Some(u) = user {
            sstmt
                .query_map(params![artifact_id, u], |row| {
                    Ok(crate::reading::ReadingSectionRow {
                        visit_id: row.get(0)?,
                        section_id: row.get(1)?,
                        section_idx: row.get(2)?,
                        section_text: row.get(3)?,
                        level: row.get(4)?,
                        words: row.get(5)?,
                        content_px: row.get(6)?,
                        dwell_ms: row.get(7)?,
                        enters: row.get(8)?,
                        first_at: row.get(9)?,
                        last_at: row.get(10)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            sstmt
                .query_map(params![artifact_id], |row| {
                    Ok(crate::reading::ReadingSectionRow {
                        visit_id: row.get(0)?,
                        section_id: row.get(1)?,
                        section_idx: row.get(2)?,
                        section_text: row.get(3)?,
                        level: row.get(4)?,
                        words: row.get(5)?,
                        content_px: row.get(6)?,
                        dwell_ms: row.get(7)?,
                        enters: row.get(8)?,
                        first_at: row.get(9)?,
                        last_at: row.get(10)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut vstmt = self.conn.prepare_cached(vsql)?;
        let visits = if let Some(u) = user {
            vstmt
                .query_map(params![artifact_id, u], |row| {
                    Ok(crate::reading::VisitRollup {
                        visit_id: row.get(0)?,
                        started_at: row.get(1)?,
                        updated_at: row.get(2)?,
                        scroll_y_max: row.get(3)?,
                        scroll_max: row.get(4)?,
                        active_ms: row.get(5)?,
                        last_section: row.get(6)?,
                        words_total: row.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            vstmt
                .query_map(params![artifact_id], |row| {
                    Ok(crate::reading::VisitRollup {
                        visit_id: row.get(0)?,
                        started_at: row.get(1)?,
                        updated_at: row.get(2)?,
                        scroll_y_max: row.get(3)?,
                        scroll_max: row.get(4)?,
                        active_ms: row.get(5)?,
                        last_section: row.get(6)?,
                        words_total: row.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok((sections, visits))
    }

    /// Batched variant of [`Self::reading_inputs_for_artifact`]: the
    /// section rows + visit roll-ups for a SET of artifact ids in two
    /// grouped `IN (...)` queries (instead of two per id), keyed by
    /// artifact id. An id with no reading rows is simply absent — callers
    /// derive from empty (invariant #25: read-state stays DERIVED; only the
    /// fetch pattern batches). The per-artifact orderings match the
    /// single-id query (`section_idx, visit_id` for sections; `started_at`
    /// for visits) because the batched sort leads with `artifact_id`.
    #[allow(clippy::type_complexity)]
    /// Batched variant of [`Self::reading_inputs_for_artifact`]. When
    /// `user` is `Some`, only that user's visits/sections are returned
    /// (v0.34 Y1 — list enrichment is per-requester).
    pub fn reading_inputs_for_artifacts(
        &self,
        artifact_ids: &[String],
        user: Option<&str>,
    ) -> Result<
        std::collections::HashMap<
            String,
            (
                Vec<crate::reading::ReadingSectionRow>,
                Vec<crate::reading::VisitRollup>,
            ),
        >,
    > {
        let mut map: std::collections::HashMap<
            String,
            (
                Vec<crate::reading::ReadingSectionRow>,
                Vec<crate::reading::VisitRollup>,
            ),
        > = std::collections::HashMap::new();
        if artifact_ids.is_empty() {
            return Ok(map);
        }
        let placeholders = vec!["?"; artifact_ids.len()].join(",");
        let ssql = if user.is_some() {
            format!(
                "SELECT rs.artifact_id, rs.visit_id, rs.section_id, rs.section_idx, rs.section_text,
                        rs.level, rs.words, rs.content_px, rs.dwell_ms, rs.enters, rs.first_at, rs.last_at
                 FROM reading_sections rs
                 INNER JOIN history h ON h.id = rs.visit_id
                 WHERE rs.artifact_id IN ({placeholders}) AND h.kind = 'open' AND h.\"user\" = ?
                   AND (h.source IS NULL OR h.source IN ('web', 'reader'))
                 ORDER BY rs.artifact_id, rs.section_idx, rs.visit_id"
            )
        } else {
            format!(
                "SELECT artifact_id, visit_id, section_id, section_idx, section_text, level, words,
                        content_px, dwell_ms, enters, first_at, last_at
                 FROM reading_sections WHERE artifact_id IN ({placeholders})
                 ORDER BY artifact_id, section_idx, visit_id"
            )
        };
        let mut sstmt = self.conn.prepare(&ssql)?;
        let srows = {
            let mut binds: Vec<&dyn rusqlite::ToSql> = artifact_ids
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            if let Some(u) = user.as_ref() {
                binds.push(u);
            }
            sstmt.query_map(binds.as_slice(), |row| {
                let aid: String = row.get(0)?;
                Ok((
                    aid,
                    crate::reading::ReadingSectionRow {
                        visit_id: row.get(1)?,
                        section_id: row.get(2)?,
                        section_idx: row.get(3)?,
                        section_text: row.get(4)?,
                        level: row.get(5)?,
                        words: row.get(6)?,
                        content_px: row.get(7)?,
                        dwell_ms: row.get(8)?,
                        enters: row.get(9)?,
                        first_at: row.get(10)?,
                        last_at: row.get(11)?,
                    },
                ))
            })?
        };
        for r in srows {
            let (aid, sec) = r?;
            map.entry(aid).or_default().0.push(sec);
        }
        let vsql = if user.is_some() {
            format!(
                "SELECT artifact_id, id, started_at, updated_at, scroll_y_max, scroll_max,
                        active_ms, last_section,
                        CASE WHEN source = 'reader' THEN scroll_max END
                 FROM history WHERE kind = 'open' AND artifact_id IN ({placeholders})
                   AND \"user\" = ?
                   AND (source IS NULL OR source IN ('web', 'reader'))
                 ORDER BY artifact_id, started_at"
            )
        } else {
            format!(
                "SELECT artifact_id, id, started_at, updated_at, scroll_y_max, scroll_max,
                        active_ms, last_section,
                        CASE WHEN source = 'reader' THEN scroll_max END
                 FROM history WHERE kind = 'open' AND artifact_id IN ({placeholders})
                   AND (source IS NULL OR source IN ('web', 'reader'))
                 ORDER BY artifact_id, started_at"
            )
        };
        let mut vstmt = self.conn.prepare(&vsql)?;
        let vrows = {
            let mut binds: Vec<&dyn rusqlite::ToSql> = artifact_ids
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            if let Some(u) = user.as_ref() {
                binds.push(u);
            }
            vstmt.query_map(binds.as_slice(), |row| {
                let aid: String = row.get(0)?;
                Ok((
                    aid,
                    crate::reading::VisitRollup {
                        visit_id: row.get(1)?,
                        started_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        scroll_y_max: row.get(4)?,
                        scroll_max: row.get(5)?,
                        active_ms: row.get(6)?,
                        last_section: row.get(7)?,
                        words_total: row.get(8)?,
                    },
                ))
            })?
        };
        for r in vrows {
            let (aid, v) = r?;
            map.entry(aid).or_default().1.push(v);
        }
        Ok(map)
    }

    /// v0.34 Y1 — distinct non-empty `history.user` values observed in
    /// this kb (for `GET /api/users` observed set). Sorted ascending.
    pub fn history_distinct_users(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT \"user\" FROM history
             WHERE \"user\" IS NOT NULL AND \"user\" != ''
             ORDER BY \"user\" ASC",
        )?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Cheap reading state for recall enrichment:
    /// `(completion_pct, last_section, last_read_at_unix)`, or `None` if the
    /// artifact was never opened. The single-id form of
    /// [`Self::reading_latest_for_ids`].
    pub fn reading_latest_for_artifact(
        &self,
        artifact_id: &str,
        user: &str,
    ) -> Result<Option<(u8, Option<String>, i64)>> {
        let mut map = self.reading_latest_for_ids(&[artifact_id.to_string()], user)?;
        Ok(map.remove(artifact_id))
    }

    /// `(completion_pct, last_section, last_read_at_unix)` for a SET of
    /// artifact ids, keyed by artifact id: the percentage from
    /// [`crate::reading::doc_state`], the section from the person's place, else
    /// from their newest visit, whose end is the time. Used by recall
    /// enrichment, so a page of hits is one `ROW_NUMBER()` window pass per kb
    /// instead of one round-trip per hit. An id that was never opened is absent
    /// from the map (callers leave the fields unset). Empty input → empty map
    /// (no query). Ids are bound parameters; the recall limit keeps the set
    /// well under SQLite's cap.
    #[allow(clippy::type_complexity)]
    pub fn reading_latest_for_ids(
        &self,
        artifact_ids: &[String],
        user: &str,
    ) -> Result<std::collections::HashMap<String, (u8, Option<String>, i64)>> {
        use crate::reading::doc_state;
        // Per-user: recall enrichment is the requester's reading (v0.34 X1).
        let mut map: std::collections::HashMap<String, (u8, Option<String>, i64)> =
            std::collections::HashMap::new();
        if artifact_ids.is_empty() {
            return Ok(map);
        }
        let places = self.reading_places_inner(Some(artifact_ids), user)?;
        let placeholders = vec!["?"; artifact_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id, furthest, last_section, updated_at FROM (
                 SELECT artifact_id, last_section, updated_at,
                        MAX({SCROLL_PCT}) OVER (PARTITION BY artifact_id) AS furthest,
                        ROW_NUMBER() OVER (
                            PARTITION BY artifact_id
                            ORDER BY started_at DESC, id DESC) AS rn
                 FROM history
                 WHERE kind = 'open' AND \"user\" = ? AND artifact_id IN ({placeholders})
                   AND (source IS NULL OR source IN ('web', 'reader'))
             ) WHERE rn = 1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut binds: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(1 + artifact_ids.len());
        binds.push(&user);
        for id in artifact_ids {
            binds.push(id);
        }
        let rows = stmt.query_map(binds.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u8>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for r in rows {
            let (id, scrolled, visit_section, updated_at) = r?;
            let place = places.get(&id);
            let pct = doc_state(place, None, Some(scrolled)).pct;
            let section = match place {
                Some(p) if p.mark == Some(ReadMark::Unread) => None,
                Some(p) => p.section_id.clone().or(visit_section),
                None => visit_section,
            };
            map.insert(id, (pct, section, updated_at));
        }
        // Retention may have pruned the visits; the place stays.
        for (id, p) in places {
            if p.started() && !map.contains_key(&id) {
                let pct = doc_state(Some(&p), None, None).pct;
                map.insert(id, (pct, p.section_id, p.updated_at));
            }
        }
        Ok(map)
    }

    /// Batched read-state rollup: one entry per artifact this user has opened,
    /// read into, or marked (on the document or on a list entry of it). State
    /// and percentage come from [`crate::reading::doc_state`]. Backs the
    /// library, the search read-state facet, the `opened` / `progress` sorts
    /// (Q-track) and the reader surface. The visits are one grouped pass over
    /// the partial index `idx_history_artifact_open`. Pure reads: never
    /// mutates, so it can't bump the index generation (invariants #8 / #15 /
    /// #19).
    pub fn reading_rollup(
        &self,
        user: &str,
    ) -> Result<std::collections::HashMap<String, crate::reading::ReadRollup>> {
        self.reading_rollup_inner(None, user)
    }

    /// Q-track — [`Self::reading_rollup`] scoped to a candidate id set. The
    /// search page only consumes rollup entries for the surviving hits (≤ the
    /// filtered pool), so constraining the visits, the places and the list
    /// marks to those ids keeps the cost
    /// proportional to the page instead of the whole append-only
    /// (unboundedly-growing, invariant #8) `history` table. The output is
    /// byte-identical to filtering the full rollup down to `ids`: an id absent
    /// here reads as `Unread` at the call site, exactly as it would if omitted
    /// from the full map. An empty slice short-circuits to an empty map. Ids
    /// are bound parameters (like [`Self::reading_inputs_for_artifacts`]); the
    /// caller keeps the set within SQLite's variable cap (the search filtered
    /// pool does).
    pub fn reading_rollup_for_ids(
        &self,
        ids: &[String],
        user: &str,
    ) -> Result<std::collections::HashMap<String, crate::reading::ReadRollup>> {
        self.reading_rollup_inner(Some(ids), user)
    }

    /// The caller's own visits to one artifact, newest first by
    /// `(started_at DESC, id DESC)`, capped at `limit`: on the website (`source`
    /// NULL or `web`, V0022) and on the reader surface (`reader`). Agent CLI
    /// opens (`kb cat`/`get`/`read`) never appear. Per user (V0034).
    /// Pure read — no generation bump (#15). Input to
    /// [`crate::reading::since_visit_baseline`].
    pub fn history_web_visits(
        &self,
        artifact_id: &str,
        user: &str,
        limit: u32,
    ) -> Result<Vec<crate::reading::WebVisit>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, started_at, updated_at FROM history
             WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
               AND (source IS NULL OR source IN ('web', 'reader'))
             ORDER BY started_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![artifact_id, user, limit], |row| {
            Ok(crate::reading::WebVisit {
                id: row.get(0)?,
                started_at: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Per artifact, the end of the newest WEBSITE visit for `user`. Reader
    /// visits are left out on purpose: the reader surface asks this to decide
    /// which answers are new, and opening a document there does not show them.
    pub fn reading_last_website_open(
        &self,
        user: &str,
    ) -> Result<std::collections::HashMap<String, i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT artifact_id, MAX(updated_at) FROM history
             WHERE kind = 'open' AND artifact_id IS NOT NULL AND \"user\" = ?1
               AND (source IS NULL OR source = 'web')
             GROUP BY artifact_id",
        )?;
        let rows = stmt.query_map(params![user], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Per artifact, the newest `started_at` of a visit by `user` themselves,
    /// on the website or the reader surface (the `?read=changed` Library
    /// filter's input). Agent opens never count, as in
    /// [`Self::reading_rollup`] (READ3). Pure read — no generation bump (#15).
    pub fn reading_last_web_open(
        &self,
        user: &str,
    ) -> Result<std::collections::HashMap<String, i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT artifact_id, MAX(started_at) FROM history
             WHERE kind = 'open' AND artifact_id IS NOT NULL AND \"user\" = ?1
               AND (source IS NULL OR source IN ('web', 'reader'))
             GROUP BY artifact_id",
        )?;
        let rows = stmt.query_map(params![user], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for r in rows {
            let (id, ts) = r?;
            out.insert(id, ts);
        }
        Ok(out)
    }

    /// Shared body for [`Self::reading_rollup`] (`ids = None`, whole table) and
    /// [`Self::reading_rollup_for_ids`] (`ids = Some(&[…])`, scoped). When an
    /// id set is given, every query is constrained to it via a bound-parameter
    /// `IN (…)`; an empty set returns an empty map without querying.
    fn reading_rollup_inner(
        &self,
        ids: Option<&[String]>,
        user: &str,
    ) -> Result<std::collections::HashMap<String, crate::reading::ReadRollup>> {
        use crate::lists::ReadOverride;
        use crate::reading::{doc_state, ReadRollup};
        use std::collections::{HashMap, HashSet};
        if ids.is_some_and(<[String]>::is_empty) {
            return Ok(HashMap::new());
        }
        // Every query binds the user first, then the optional id set.
        let mut binds: Vec<&dyn rusqlite::ToSql> = vec![&user];
        for id in ids.unwrap_or_default() {
            binds.push(id);
        }
        let in_ids = |col: &str| match ids {
            Some(ids) => format!(" AND {col} IN ({})", vec!["?"; ids.len()].join(",")),
            None => String::new(),
        };

        // Newest open and furthest scroll depth per artifact.
        let mut visits: HashMap<String, (i64, u8)> = HashMap::new();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT artifact_id, MAX(started_at), MAX({SCROLL_PCT})
             FROM history
             WHERE kind = 'open' AND artifact_id IS NOT NULL AND \"user\" = ?
               AND (source IS NULL OR source IN ('web', 'reader')){}
             GROUP BY artifact_id",
            in_ids("artifact_id")
        ))?;
        let rows = stmt.query_map(binds.as_slice(), |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
        })?;
        for r in rows {
            let (id, visit) = r?;
            visits.insert(id, visit);
        }

        // Per-user marks from list_entry_user_state (NOT the frozen
        // list_entries.read_override column — load-bearing for ?read=). With
        // several entries of one artifact, `read` beats `unread`.
        let mut list_marks: HashMap<String, ReadOverride> = HashMap::new();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT le.artifact_id, us.read_override
             FROM list_entry_user_state us
             JOIN list_entries le ON le.id = us.entry_id
             WHERE us.\"user\" = ? AND us.read_override IS NOT NULL{}",
            in_ids("le.artifact_id")
        ))?;
        let rows = stmt.query_map(binds.as_slice(), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (id, ov) = r?;
            let Ok(ov) = ov.parse::<ReadOverride>() else {
                continue;
            };
            let slot = list_marks.entry(id).or_insert(ov);
            if ov == ReadOverride::Read {
                *slot = ov;
            }
        }

        let places = self.reading_places_inner(ids, user)?;

        let known: HashSet<&String> = visits
            .keys()
            .chain(list_marks.keys())
            .chain(
                places
                    .iter()
                    .filter(|(_, p)| p.started() || p.mark.is_some())
                    .map(|(id, _)| id),
            )
            .collect();
        Ok(known
            .into_iter()
            .map(|id| {
                let visit = visits.get(id);
                let place = places.get(id);
                let doc = doc_state(place, list_marks.get(id).copied(), visit.map(|v| v.1));
                let rollup = ReadRollup {
                    last_opened_unix: visit
                        .map(|v| v.0)
                        .or_else(|| place.filter(|p| p.started()).map(|p| p.updated_at)),
                    completion_pct: doc.pct,
                    state: doc.state,
                };
                (id.clone(), rollup)
            })
            .collect())
    }

    // --- Reading places (V0052) ------------------------------------------

    /// Does this corpus record reading (`[kb.*] reading_progress`)? Where it
    /// does not, no beacon moves a place any more, so every read leaves out the
    /// places that are stored: a percentage from before the switch, or from the
    /// migration's fill, would otherwise stand for ever. They stay stored for
    /// when it is switched on again. `true` until set.
    pub fn set_records_reading(&mut self, on: bool) {
        self.records_reading = on;
    }

    /// Record that a document was opened on the reader surface: a visit with
    /// source `reader`, resumed within the usual gap. Changes no place.
    pub fn reading_open(&mut self, artifact_id: &str, user: &str, now_unix: i64) -> Result<()> {
        self.history_record_open(artifact_id, now_unix, Some("reader"), user)?;
        Ok(())
    }

    /// Where `user` is in one document, as everybody but the store sees it
    /// ([`ReadingPlace::visible`]).
    pub fn reading_place(&self, artifact_id: &str, user: &str) -> Result<Option<ReadingPlace>> {
        if !self.records_reading {
            return Ok(None);
        }
        Ok(stored_place(&self.conn, artifact_id, user)?.map(ReadingPlace::visible))
    }

    /// Batched [`Self::reading_place`]; an artifact without a row is absent.
    pub fn reading_places(
        &self,
        ids: &[String],
        user: &str,
    ) -> Result<std::collections::HashMap<String, ReadingPlace>> {
        self.reading_places_inner(Some(ids), user)
    }

    fn reading_places_inner(
        &self,
        ids: Option<&[String]>,
        user: &str,
    ) -> Result<std::collections::HashMap<String, ReadingPlace>> {
        if !self.records_reading || ids.is_some_and(<[String]>::is_empty) {
            return Ok(Default::default());
        }
        let mut binds: Vec<&dyn rusqlite::ToSql> = vec![&user];
        let mut sql =
            format!("SELECT {PLACE_COLUMNS}, artifact_id FROM reading_places WHERE \"user\" = ?");
        if let Some(ids) = ids {
            sql.push_str(&format!(
                " AND artifact_id IN ({})",
                vec!["?"; ids.len()].join(",")
            ));
            for id in ids {
                binds.push(id);
            }
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(binds.as_slice(), |row| {
            Ok((row.get::<_, String>(6)?, place_from_row(row)?.visible()))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Record one page turn of the reader surface: the visit, its time and
    /// sections, and the place, in one transaction. Repeating a turn (a double
    /// tap, a resent form) finds the person already there and changes nothing.
    ///
    /// A turn reported late ([`ReadingTurn::at`]) belongs to the visit of its
    /// own time, a new row dated then when there is none, and never takes a
    /// visit or a place back from something newer.
    pub fn reading_turn(&mut self, turn: &ReadingTurn) -> Result<ReadingPlace> {
        use crate::reading::{turn_dwell, VISIT_GAP_SECS};
        let (words_done, words_total) = (i64::from(turn.words_done), i64::from(turn.words_total));
        let when = turn.when();
        let tx = self.conn.transaction()?;
        let old = stored_place(&tx, &turn.artifact_id, &turn.user)?.unwrap_or_default();
        let visit: Option<(i64, i64, i64, i64)> = tx
            .query_row(
                "SELECT id, scroll_y, scroll_max, updated_at FROM history
                 WHERE kind = 'open' AND artifact_id = ?1 AND \"user\" = ?2
                   AND source = 'reader' AND updated_at > ?3
                   AND (?4 IS NULL OR started_at <= ?4)
                 ORDER BY started_at DESC, id DESC LIMIT 1",
                params![
                    turn.artifact_id,
                    turn.user,
                    when.saturating_sub(VISIT_GAP_SECS),
                    turn.at
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let new = turn.place_after(&old);
        if let Some((_, done, total, _)) = visit {
            if (done, total) == (words_done, words_total)
                && old.mark == new.mark
                && old.pct == new.pct
                && old.max_pct == new.max_pct
                && old.section_id == new.section_id
            {
                return Ok(old.visible());
            }
        }
        // The visit went on after this turn: it keeps where it stopped.
        let went_on =
            turn.at.is_some() && visit.is_some_and(|(_, _, _, updated_at)| updated_at > when);
        let visit_id = match visit {
            Some((id, ..)) => id,
            None => {
                tx.execute(
                    "INSERT INTO history (kind, artifact_id, scroll_y, scroll_max, started_at, updated_at, source, \"user\")
                     VALUES ('open', ?1, 0, 0, ?2, ?2, 'reader', ?3)",
                    params![turn.artifact_id, when, turn.user],
                )?;
                tx.last_insert_rowid()
            }
        };

        let page_ms = turn.page_ms.clamp(0, MAX_PAGE_MS);
        // The stop-point names a section that has a row, so the summary can
        // show its title.
        let last_section = turn
            .sections
            .last()
            .map(|s| s.section_id.as_str())
            .or(turn.section_id.as_deref());
        tx.execute(
            "UPDATE history SET scroll_y = CASE WHEN ?7 THEN scroll_y ELSE ?1 END,
                                scroll_max = ?2,
                                scroll_y_max = max(scroll_y_max, ?1),
                                active_ms = active_ms + ?3,
                                last_section = CASE WHEN ?7 THEN last_section
                                                    ELSE COALESCE(?4, last_section) END,
                                updated_at = CASE WHEN ?7 THEN updated_at ELSE ?5 END
             WHERE id = ?6",
            params![
                words_done,
                words_total,
                page_ms,
                last_section,
                when,
                visit_id,
                went_on
            ],
        )?;
        // The page's time is shared out by section length.
        let weight = |s: &crate::reading::TurnSection| s.words.max(1);
        let page_weight: i64 = turn.sections.iter().map(weight).sum();
        for s in &turn.sections {
            let (dwell, enters): (i64, i64) = tx
                .query_row(
                    "SELECT dwell_ms, enters FROM reading_sections
                     WHERE visit_id = ?1 AND section_id = ?2",
                    params![visit_id, s.section_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .unwrap_or_default();
            let share = page_ms.saturating_mul(weight(s)) / page_weight;
            tx.execute(
                "INSERT INTO reading_sections
                   (visit_id, artifact_id, section_id, section_idx, section_text, level,
                    words, content_px, dwell_ms, enters, first_at, last_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, ?10)
                 ON CONFLICT(visit_id, section_id) DO UPDATE SET
                   section_idx  = excluded.section_idx,
                   section_text = excluded.section_text,
                   level        = excluded.level,
                   words        = excluded.words,
                   dwell_ms     = excluded.dwell_ms,
                   enters       = excluded.enters,
                   last_at      = max(last_at, excluded.last_at)",
                params![
                    visit_id,
                    turn.artifact_id,
                    s.section_id,
                    s.idx,
                    s.text,
                    s.level,
                    s.words,
                    turn_dwell(dwell, enters, share, s.words, s.ended),
                    enters + 1,
                    when,
                ],
            )?;
        }
        if turn.overtaken(&old) {
            // `source` and `moved_at` name the last move, which is another.
            tx.execute(
                "UPDATE reading_places SET max_pct = ?3
                 WHERE artifact_id = ?1 AND \"user\" = ?2",
                params![turn.artifact_id, turn.user, new.max_pct],
            )?;
        } else {
            store_place(&tx, &turn.artifact_id, &turn.user, &new, "reader", when)?;
        }
        tx.commit()?;
        Ok(new.visible())
    }

    /// Move the place after a website beacon was stored for `visit_id`
    /// ([`crate::reading::place_after_visit`]). The visit row names the
    /// document and the person. Writes only when something moved: a beacon
    /// comes every few seconds.
    pub fn reading_place_from_visit(
        &mut self,
        visit_id: i64,
        reached_end: bool,
        now_unix: i64,
    ) -> Result<()> {
        use crate::reading::{place_after_visit, VisitProgress, VisitSection};
        let depth = |y: i64, max: i64| {
            if max > 0 {
                (y.clamp(0, max) as f64 / max as f64 * 100.0).round() as u8
            } else {
                0
            }
        };
        let head = self
            .conn
            .query_row(
                "SELECT artifact_id, \"user\", started_at, last_section,
                        scroll_y, scroll_y_max, scroll_max
                 FROM history
                 WHERE id = ?1 AND kind = 'open' AND artifact_id IS NOT NULL
                   AND (source IS NULL OR source = 'web')",
                params![visit_id],
                |r| {
                    let max: i64 = r.get(6)?;
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        VisitProgress {
                            started_at: r.get(2)?,
                            last_section: r.get(3)?,
                            scroll_pct: depth(r.get(4)?, max),
                            scroll_max_pct: depth(r.get(5)?, max),
                            reached_end,
                            superseded: false,
                            sections: Vec::new(),
                        },
                    ))
                },
            )
            .optional()?;
        let Some((artifact_id, user, mut visit)) = head else {
            return Ok(());
        };
        visit.sections = self
            .conn
            .prepare_cached(
                "SELECT section_id, words, content_px, dwell_ms, enters
                 FROM reading_sections WHERE visit_id = ?1 ORDER BY section_idx, id",
            )?
            .query_map(params![visit_id], |r| {
                Ok(VisitSection {
                    section_id: r.get(0)?,
                    words: r.get(1)?,
                    content_px: r.get(2)?,
                    dwell_ms: r.get(3)?,
                    enters: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let old = stored_place(&self.conn, &artifact_id, &user)?.unwrap_or_default();
        let (source, moved_at): (String, i64) = self
            .conn
            .prepare_cached(
                "SELECT source, moved_at FROM reading_places
                 WHERE artifact_id = ?1 AND \"user\" = ?2",
            )?
            .query_row(params![artifact_id, user], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .unwrap_or_else(|| ("web".to_string(), 0));
        visit.superseded = source == "reader" && moved_at >= visit.started_at;
        if let Some(new) = place_after_visit(&old, &visit, now_unix) {
            // When only the furthest point grew, the last move is still the
            // one before.
            let stayed = (&new.section_id, new.pct) == (&old.section_id, old.pct);
            let (source, moved_at) = if stayed {
                (source.as_str(), moved_at)
            } else {
                ("web", now_unix)
            };
            store_place(&self.conn, &artifact_id, &user, &new, source, moved_at)?;
        }
        Ok(())
    }

    /// Set or clear (`None`) the mark on a document. The place itself stays
    /// stored, so clearing an unread mark brings it back. A mark is no move:
    /// `source` and `moved_at` stay.
    pub fn reading_mark(
        &mut self,
        artifact_id: &str,
        user: &str,
        mark: Option<ReadMark>,
        now_unix: i64,
    ) -> Result<ReadingPlace> {
        // 'web' only fills the column of a row that holds nothing but a mark.
        self.conn.execute(
            "INSERT INTO reading_places (artifact_id, \"user\", mark, source, updated_at)
             VALUES (?1, ?2, ?3, 'web', ?4)
             ON CONFLICT(artifact_id, \"user\") DO UPDATE SET
                mark = excluded.mark, updated_at = excluded.updated_at",
            params![artifact_id, user, mark.map(ReadMark::as_str), now_unix],
        )?;
        Ok(self.reading_place(artifact_id, user)?.unwrap_or_default())
    }

    /// Set a mark that was made at `at` and is reported only now, unless
    /// something newer decides (`ReadingPlace::takes_late_mark`).
    pub fn reading_mark_late(
        &mut self,
        artifact_id: &str,
        user: &str,
        mark: ReadMark,
        at: i64,
    ) -> Result<ReadingPlace> {
        let Some(old) = stored_place(&self.conn, artifact_id, user)? else {
            return self.reading_mark(artifact_id, user, Some(mark), at);
        };
        let moved_at: i64 = self.conn.query_row(
            "SELECT moved_at FROM reading_places WHERE artifact_id = ?1 AND \"user\" = ?2",
            params![artifact_id, user],
            |r| r.get(0),
        )?;
        if !old.takes_late_mark(mark, at, moved_at) {
            return Ok(old.visible());
        }
        // A newer move keeps its date.
        let dated = if old.newer_than(at) {
            old.updated_at
        } else {
            at
        };
        self.reading_mark(artifact_id, user, Some(mark), dated)
    }

    /// Note that the person has seen the replies in these documents up to
    /// `now_unix`. Leaves `updated_at` of an existing row alone: it dates the
    /// place and the mark.
    pub fn reading_answers_seen(
        &mut self,
        ids: &[String],
        user: &str,
        now_unix: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        for id in ids {
            tx.execute(
                "INSERT INTO reading_places
                    (artifact_id, \"user\", answers_seen_at, source, updated_at)
                 VALUES (?1, ?2, ?3, 'reader', ?3)
                 ON CONFLICT(artifact_id, \"user\") DO UPDATE SET
                    answers_seen_at = max(answers_seen_at, excluded.answers_seen_at)",
                params![id, user, now_unix],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// End of the person's newest visit that ended more than
    /// [`crate::reading::SESSION_GAP_SECS`] ago, i.e. of the reading session
    /// before the current one.
    pub fn reading_last_session(&self, user: &str, now_unix: i64) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(updated_at) FROM history
             WHERE kind = 'open' AND \"user\" = ?1 AND updated_at < ?2
               AND (source IS NULL OR source IN ('web', 'reader'))",
            params![
                user,
                now_unix.saturating_sub(crate::reading::SESSION_GAP_SECS)
            ],
            |r| r.get(0),
        )?)
    }

    /// Open-visits whose `started_at` falls in `[from_unix, to_unix]` —
    /// "what the human read during a session window" (session readings,
    /// the read-counterpart to transcript `touches`). Newest-first, capped.
    ///
    /// All-users by design (v0.34 X1): sessions readings narrate the whole
    /// team's reading of a window, not one requester's.
    pub fn history_opens_in_window(
        &self,
        from_unix: i64,
        to_unix: i64,
        limit: u32,
    ) -> Result<Vec<HistoryRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, artifact_id, query, comment_id, scroll_y, scroll_max,
                    scroll_y_max, started_at, updated_at, source, \"user\"
             FROM history WHERE kind = 'open' AND started_at >= ?1 AND started_at <= ?2
             ORDER BY started_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![from_unix, to_unix, limit as i64], |row| {
                Ok(HistoryRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    artifact_id: row.get(2)?,
                    query: row.get(3)?,
                    comment_id: row.get(4)?,
                    scroll_y: row.get(5)?,
                    scroll_max: row.get(6)?,
                    scroll_y_max: row.get(7)?,
                    started_at_unix: row.get(8)?,
                    updated_at_unix: row.get(9)?,
                    source: row.get(10)?,
                    user: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// R8 — comment-creation events whose `started_at` falls in
    /// `[from_unix, to_unix]`: "what comments were RAISED during this session's
    /// window". Backed by the `kind='comment'` rows `history_record_comment`
    /// writes on every new comment (so `artifact_id` + `comment_id` are
    /// populated). Newest-first, capped. kb-comments/1 has no resolved_at, so
    /// only *raised* is computable — never *resolved*.
    pub fn history_comments_in_window(
        &self,
        from_unix: i64,
        to_unix: i64,
        limit: u32,
    ) -> Result<Vec<HistoryRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, artifact_id, query, comment_id, scroll_y, scroll_max,
                    scroll_y_max, started_at, updated_at, source, \"user\"
             FROM history WHERE kind = 'comment' AND started_at >= ?1 AND started_at <= ?2
             ORDER BY started_at DESC, id DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![from_unix, to_unix, limit as i64], |row| {
                Ok(HistoryRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    artifact_id: row.get(2)?,
                    query: row.get(3)?,
                    comment_id: row.get(4)?,
                    scroll_y: row.get(5)?,
                    scroll_max: row.get(6)?,
                    scroll_y_max: row.get(7)?,
                    started_at_unix: row.get(8)?,
                    updated_at_unix: row.get(9)?,
                    source: row.get(10)?,
                    user: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// W2.10 — per-day, per-kind event counts in `[from_unix, to_unix]`, for
    /// the gallery's activity-calendar density grid. One `GROUP BY` over the
    /// existing `idx_history_started` index (bounded by the caller's window,
    /// same shape as `history_opens_in_window`/`history_comments_in_window`
    /// above). Days are UTC calendar days — sqlite's `unixepoch` modifier has
    /// no timezone concept, matching the `echoes` route's UTC convention; the
    /// route/SPA label the result as UTC rather than reinterpreting it
    /// locally. Ordered by day then kind so the route's pivot into
    /// `{day, opens, searches, comments}` is deterministic.
    pub fn history_counts_by_day(&self, from_unix: i64, to_unix: i64) -> Result<Vec<DayKindCount>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT strftime('%Y-%m-%d', started_at, 'unixepoch') AS day, kind, COUNT(*)
             FROM history WHERE started_at >= ?1 AND started_at <= ?2
             GROUP BY day, kind
             ORDER BY day ASC, kind ASC",
        )?;
        let rows = stmt
            .query_map(params![from_unix, to_unix], |row| {
                Ok(DayKindCount {
                    day: row.get(0)?,
                    kind: row.get(1)?,
                    count: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// S5 admin — wipe the history table (and its cascaded reading rows) and
    /// every person's reading places.
    /// Returns the number of rows deleted. This is the operator's
    /// unconditional "start over" button — it wipes ALL rows regardless of
    /// age. `kb.toml`-driven *age-based* retention (R3, `retention_prune`)
    /// is the complementary path that drops only rows OLDER than a window.
    /// The explicit reading_sections delete (vs relying on ON DELETE
    /// CASCADE) keeps the returned count correct and is robust if FK
    /// enforcement is ever opened without the pragma.
    pub fn history_purge(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let r = tx.execute("DELETE FROM reading_sections", [])?;
        let h = tx.execute("DELETE FROM history", [])?;
        let p = tx.execute("DELETE FROM reading_places", [])?;
        tx.commit()?;
        Ok(r + h + p)
    }

    /// R3 (v0.24) — opt-in age-based retention prune. Deletes rows OLDER
    /// than the configured windows and returns the total rows removed.
    /// Each window is `Option<seconds>`; `None` prunes nothing for that
    /// table, so an unset window is a no-op.
    ///
    /// History and reading deletes run in ONE transaction:
    ///   1. `reading_sections.last_at < now - reading_max_age` — prunes
    ///      section rows more aggressively than their parent visit (only
    ///      when a reading window is set); the parent history row survives.
    ///   2. `history.started_at < now - history_max_age` — prunes old
    ///      visits; its `ON DELETE CASCADE` removes any surviving child
    ///      sections. The child rows are deleted EXPLICITLY first (same as
    ///      `history_purge`) so the returned count includes them (cascade
    ///      rows aren't counted by `execute()`).
    ///
    /// When the history window is set, live-serve `memory_recalls` rows
    /// (`artifact_id` LIKE 'served-%') older than that same cutoff are
    /// deleted by [`Self::memory_recalls_prune_served`] and added to the
    /// count. The helper uses `self.conn`, so it runs after this
    /// transaction commits. Capture rows are not matched. An unset history
    /// window — including a reading-only window — does not touch served
    /// rows.
    ///
    /// This is invariant #8's documented retention exception: `history` is
    /// append-only EXCEPT this coarse delete of OLD rows — a delete, never
    /// an edit, and it never touches a live/recent row. `reading_places` is
    /// not pruned: where somebody is in a document does not age. It deliberately does
    /// NOT manage the R2-cascade tables (sessions/edges/…); those are pruned
    /// per-artifact on delete, not by age (and `edges` has no timestamp to
    /// prune on).
    pub fn retention_prune(
        &mut self,
        now_unix: i64,
        history_max_age_secs: Option<i64>,
        reading_max_age_secs: Option<i64>,
    ) -> Result<usize> {
        let enabled = history_max_age_secs.is_some() || reading_max_age_secs.is_some();
        // Guarded one-time upgrade FIRST — must run outside any transaction
        // (VACUUM errors inside one) and before the delete, so an existing
        // pre-retention database is on incremental auto-vacuum by the time
        // we ask it to reclaim space below.
        if enabled {
            self.ensure_incremental_auto_vacuum()?;
        }
        let tx = self.conn.transaction()?;
        let mut deleted = 0usize;
        // (1) Independent reading_sections window — keep the parent visit.
        if let Some(age) = reading_max_age_secs {
            let cutoff = now_unix.saturating_sub(age);
            deleted += tx.execute(
                "DELETE FROM reading_sections WHERE last_at < ?1",
                params![cutoff],
            )?;
        }
        // (2) History window — explicit child delete FIRST (correct count),
        // then the parent rows (whose cascade would drop any stragglers).
        // Served-recall rows share this cutoff. The helper uses `self.conn`,
        // so it cannot run on `tx`; call it after commit and add its count.
        let history_cutoff = history_max_age_secs.map(|age| now_unix.saturating_sub(age));
        if let Some(cutoff) = history_cutoff {
            deleted += tx.execute(
                "DELETE FROM reading_sections
                   WHERE visit_id IN (SELECT id FROM history WHERE started_at < ?1)",
                params![cutoff],
            )?;
            deleted += tx.execute("DELETE FROM history WHERE started_at < ?1", params![cutoff])?;
        }
        tx.commit()?;
        if let Some(cutoff) = history_cutoff {
            deleted += self.memory_recalls_prune_served(cutoff)?;
        }
        // Reclaim SOME of the freed pages right away, bounded so a huge
        // one-time backlog can't stall this prune tick indefinitely — see
        // `RetentionSection::INCREMENTAL_VACUUM_PAGES`. A no-op (per SQLite)
        // when auto_vacuum isn't INCREMENTAL/FULL, e.g. this db was skipped
        // by the size-gated upgrade above.
        if enabled {
            // NOTE: this must be `pragma()` (which drains every result row),
            // NOT `pragma_update()` (which is `execute_batch` — ONE
            // `sqlite3_step()`). `incremental_vacuum` frees exactly one page
            // per step, so `pragma_update` would silently reclaim only a
            // single page no matter how large `N` is.
            self.conn.pragma(
                None,
                "incremental_vacuum",
                RetentionSection::INCREMENTAL_VACUUM_PAGES,
                |_row| Ok(()),
            )?;
            // `incremental_vacuum` only shrinks the LOGICAL page count; under
            // WAL (every kb db — see `Db::open`) the OS-visible main file
            // doesn't actually truncate until a checkpoint runs, so without
            // this the freed pages sit invisible on disk until SQLite's own
            // opportunistic auto-checkpoint gets around to it. TRUNCATE mode
            // is best-effort (falls back to a partial checkpoint if a reader
            // holds an old snapshot open) — never errors the prune run.
            let _ = self
                .conn
                .pragma(None, "wal_checkpoint", "TRUNCATE", |_row| Ok(()));
        }
        Ok(deleted)
    }

    /// GC-B6 — one-time upgrade of an EXISTING database to incremental
    /// auto-vacuum, run at the top of every enabled `retention_prune` call.
    /// SQLite only honours an `auto_vacuum` change on an EMPTY database
    /// without a full `VACUUM` rewrite (`Db::open` already does the free
    /// no-VACUUM version for brand-new files) — so a database that already
    /// had a schema before retention was ever configured needs an explicit,
    /// one-time `VACUUM` to pick it up.
    ///
    /// A blind migration would run this on EVERY kb at EVERY startup
    /// (refinery migrations can't run `VACUUM` inside their transaction
    /// anyway); instead this only fires from the prune path, only when
    /// retention is actually enabled, only once (idempotent — a DB already
    /// in INCREMENTAL/FULL mode short-circuits on the first pragma read),
    /// and only once the file has grown past
    /// `RetentionSection::AUTO_VACUUM_UPGRADE_MIN_BYTES` — a brand-new or
    /// lightly used kb never pays for a `VACUUM` it doesn't need yet.
    fn ensure_incremental_auto_vacuum(&mut self) -> Result<()> {
        let mode: i64 = self
            .conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
        if mode != 0 {
            return Ok(()); // already FULL(1) or INCREMENTAL(2) — nothing to do.
        }
        let page_count: i64 = self
            .conn
            .pragma_query_value(None, "page_count", |row| row.get(0))?;
        let page_size: i64 = self
            .conn
            .pragma_query_value(None, "page_size", |row| row.get(0))?;
        let size_bytes = page_count.saturating_mul(page_size);
        if size_bytes < RetentionSection::AUTO_VACUUM_UPGRADE_MIN_BYTES {
            return Ok(());
        }
        tracing::info!(
            size_bytes,
            "retention: one-time VACUUM to upgrade sqlite db to incremental auto_vacuum"
        );
        self.conn
            .pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        self.conn.execute_batch("VACUUM")?;
        Ok(())
    }

    /// S5 admin — wipe every transient table for a kb drop. Lance is
    /// emptied separately via `Storage::delete_all_rows()`; this is
    /// the sqlite side. Intentionally LEAVES `shares` intact because
    /// those rows track external deployments (Cloudflare/GitHub) whose
    /// teardown requires the `kb share revoke` flow; orphaning the
    /// rows would lose track of live URLs. `.review/*.json` files are
    /// also untouched (they live on disk and re-attach on reindex).
    /// Returns the count of rows removed across tables.
    pub fn purge_kb_data(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        // reading_sections before history so the explicit count is right
        // (ON DELETE CASCADE rows aren't counted by execute()).
        let r = tx.execute("DELETE FROM reading_sections", [])?;
        let h = tx.execute("DELETE FROM history", [])?;
        let p = tx.execute("DELETE FROM reading_places", [])?;
        let e = tx.execute("DELETE FROM errors", [])?;
        let ed = tx.execute("DELETE FROM edges", [])?;
        // The documents are gone, so nothing is owed for them. Bookkeeping,
        // not data: left out of the count.
        tx.execute("DELETE FROM index_follow_ups", [])?;
        tx.commit()?;
        Ok(r + h + p + e + ed)
    }

    // --- Shares (kb share registry, V0004) ------------------------------

    /// Insert — or, on `--update`, upsert — a share row keyed by `name`.
    /// On conflict the mutable fields + `updated_at` are rewritten while
    /// `created_at` is preserved, so re-deploying to the same project
    /// keeps the original creation time.
    pub fn shares_insert(&mut self, row: &ShareRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO shares (name, target, host, deployed_url, gate, cf_account_id,
                                 pages_project, cf_deployment_id, access_app_id,
                                 access_policy_id, github_repo, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(name) DO UPDATE SET
                 target = excluded.target,
                 host = excluded.host,
                 deployed_url = excluded.deployed_url,
                 gate = excluded.gate,
                 cf_account_id = excluded.cf_account_id,
                 pages_project = excluded.pages_project,
                 cf_deployment_id = excluded.cf_deployment_id,
                 access_app_id = excluded.access_app_id,
                 access_policy_id = excluded.access_policy_id,
                 github_repo = excluded.github_repo,
                 updated_at = excluded.updated_at",
            params![
                row.name,
                row.target,
                row.host,
                row.deployed_url,
                row.gate,
                row.cf_account_id,
                row.pages_project,
                row.cf_deployment_id,
                row.access_app_id,
                row.access_policy_id,
                row.github_repo,
                row.created_at_unix,
                row.updated_at_unix,
            ],
        )?;
        Ok(())
    }

    /// All shares, newest-first.
    pub fn shares_list(&self) -> Result<Vec<ShareRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT name, target, host, deployed_url, gate, cf_account_id, pages_project,
                    cf_deployment_id, access_app_id, access_policy_id, github_repo,
                    created_at, updated_at
             FROM shares ORDER BY created_at DESC, name ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_share)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Look up a single share by `name` (the primary key).
    pub fn shares_get(&self, name: &str) -> Result<Option<ShareRow>> {
        let row = self
            .conn
            .query_row(
                "SELECT name, target, host, deployed_url, gate, cf_account_id, pages_project,
                        cf_deployment_id, access_app_id, access_policy_id, github_repo,
                        created_at, updated_at
                 FROM shares WHERE name = ?1",
                params![name],
                Self::row_to_share,
            )
            .optional()?;
        Ok(row)
    }

    /// Most-recent share for a given `target`. Drives `--update`, which
    /// re-deploys to the recorded project rather than creating a new one.
    pub fn shares_get_by_target(&self, target: &str) -> Result<Option<ShareRow>> {
        let row = self
            .conn
            .query_row(
                "SELECT name, target, host, deployed_url, gate, cf_account_id, pages_project,
                        cf_deployment_id, access_app_id, access_policy_id, github_repo,
                        created_at, updated_at
                 FROM shares WHERE target = ?1
                 ORDER BY created_at DESC LIMIT 1",
                params![target],
                Self::row_to_share,
            )
            .optional()?;
        Ok(row)
    }

    /// Delete a share row by `name` (revoke). Returns rows affected
    /// (0 = no such share).
    pub fn shares_delete(&mut self, name: &str) -> Result<usize> {
        let rows = self
            .conn
            .execute("DELETE FROM shares WHERE name = ?1", params![name])?;
        Ok(rows)
    }

    fn row_to_share(row: &rusqlite::Row) -> rusqlite::Result<ShareRow> {
        Ok(ShareRow {
            name: row.get(0)?,
            target: row.get(1)?,
            host: row.get(2)?,
            deployed_url: row.get(3)?,
            gate: row.get(4)?,
            cf_account_id: row.get(5)?,
            pages_project: row.get(6)?,
            cf_deployment_id: row.get(7)?,
            access_app_id: row.get(8)?,
            access_policy_id: row.get(9)?,
            github_repo: row.get(10)?,
            created_at_unix: row.get(11)?,
            updated_at_unix: row.get(12)?,
        })
    }

    // --- Corkboard (anchor bookmarks, V0005) ----------------------------
    //
    // Naming: external surface ("anchors") in the SPA + HTTP routes; the
    // internal table + functions use `corkboard` to avoid colliding with
    // the unrelated stale-comment-anchor sidecar (kb_core::anchors).

    // --- doc_first_seen (v0.33 X2) ---------------------------------------

    /// Record the first time kb indexed `artifact_id`. INSERT OR IGNORE —
    /// reindex never rewrites the timestamp. Returns true when a row was
    /// inserted.
    pub fn first_seen_insert_ignore(&mut self, artifact_id: &str, ts: i64) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO doc_first_seen (artifact_id, first_indexed_unix)
             VALUES (?1, ?2)",
            params![artifact_id, ts],
        )?;
        Ok(n > 0)
    }

    /// Batched lookup of first-indexed timestamps for a page of ids.
    /// Missing ids are simply absent from the map (caller treats as None).
    pub fn first_seen_for_ids(
        &self,
        ids: &[String],
    ) -> Result<std::collections::HashMap<String, i64>> {
        let mut map = std::collections::HashMap::new();
        if ids.is_empty() {
            return Ok(map);
        }
        let placeholders = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id, first_indexed_unix FROM doc_first_seen \
             WHERE artifact_id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (id, ts) = row?;
            map.insert(id, ts);
        }
        Ok(map)
    }

    /// v0.33 X2 — pure coalesce used by the bring-up seed: prefer fs btime
    /// (`created_unix`), else mtime, else last indexed_at. Mirrors the
    /// pre-X2 "created" sort's effective anchor so upgrading does not
    /// reshuffle existing corpora.
    pub fn first_seen_coalesce_ts(
        created_unix: Option<i64>,
        mtime_unix: Option<i64>,
        indexed_at_unix: Option<i64>,
    ) -> Option<i64> {
        created_unix.or(mtime_unix).or(indexed_at_unix)
    }

    /// Bring-up seed: bulk INSERT OR IGNORE of `(id, ts)` pairs in one
    /// transaction. Used when `doc_first_seen` is empty and the corpus
    /// already has lance rows (preserves current created-sort order via
    /// coalesce(created, mtime, indexed_at)).
    pub fn first_seen_seed(&mut self, rows: &[(String, i64)]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut n = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO doc_first_seen (artifact_id, first_indexed_unix)
                 VALUES (?1, ?2)",
            )?;
            for (id, ts) in rows {
                n += stmt.execute(params![id, ts])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// When the newest document arrived. `None` when there is none.
    pub fn first_seen_newest(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            "SELECT MAX(first_indexed_unix) FROM doc_first_seen",
            [],
            |r| r.get(0),
        )?)
    }

    /// True when `doc_first_seen` has zero rows (bring-up seed gate).
    pub fn first_seen_is_empty(&self) -> Result<bool> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM doc_first_seen", [], |r| r.get(0))?;
        Ok(n == 0)
    }

    // --- doc_embedding_model (v0.44 I1 / A3-7) ----------------------------

    /// The model that produced `artifact_id`'s stored vector, if recorded.
    pub fn embedding_model_get(&self, artifact_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT model FROM doc_embedding_model WHERE artifact_id = ?1",
                params![artifact_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    }

    /// How many vectors are recorded as made by `model`, and by any other.
    pub fn embedding_model_counts(&self, model: &str) -> Result<(u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(model = ?1), 0), COALESCE(SUM(model != ?1), 0)
             FROM doc_embedding_model",
            params![model],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?)
    }

    /// Record (`Some`) or clear (`None`) the producer model of each artifact's
    /// vector, in one transaction. A blank id or model is ignored on set.
    /// Idempotent: an unchanged value performs no write.
    pub fn embedding_models_set(&mut self, rows: &[(String, Option<String>)]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut set = tx.prepare_cached(
                "INSERT INTO doc_embedding_model (artifact_id, model) VALUES (?1, ?2)
                 ON CONFLICT(artifact_id) DO UPDATE SET model = excluded.model
                 WHERE model != excluded.model",
            )?;
            let mut clear =
                tx.prepare_cached("DELETE FROM doc_embedding_model WHERE artifact_id = ?1")?;
            for (artifact_id, model) in rows {
                match model.as_deref().map(str::trim) {
                    Some(m) if !artifact_id.is_empty() && !m.is_empty() => {
                        set.execute(params![artifact_id, m])?;
                    }
                    Some(_) => {}
                    None => {
                        clear.execute(params![artifact_id])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// One-shot import of the legacy JSON sidecar. `INSERT OR IGNORE`: a row
    /// already recorded in sqlite is newer than the sidecar and wins.
    pub fn embedding_model_import(&mut self, rows: &[(String, String)]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut n = 0usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO doc_embedding_model (artifact_id, model) VALUES (?1, ?2)",
            )?;
            for (id, model) in rows {
                n += stmt.execute(params![id, model])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    // --- v0.34 X1 — identity backfill + per-user list overrides ----------

    /// Idempotent, config-aware startup pass (V0034). Migrations cannot
    /// know the operator name, so they leave `history.user = ''` and keep
    /// legacy `list_entries.read_override` values in place. At boot
    /// (phase Y) the daemon calls this once config is in hand:
    ///
    /// 1. If `identity_backfill_done` marker row exists → return `Ok(0)`.
    /// 2. `UPDATE history SET user = operator WHERE user = ''`, and the same
    ///    for `reading_places`
    /// 3. Copy non-null legacy overrides into `list_entry_user_state`
    ///    for the operator (`INSERT OR IGNORE` — never overwrites a
    ///    fresher per-user row).
    /// 4. INSERT the marker row.
    ///
    /// Returns rows touched (history updates + override inserts). A second
    /// run touches 0 **via the marker** — not by re-deriving from the
    /// frozen legacy column (which would resurrect overrides a user has
    /// since CLEARED). Does NOT bump the index generation (sqlite
    /// side-channel only; invariants #8 / #15).
    pub fn identity_backfill(&mut self, operator: &str, now_unix: i64) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let done: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM identity_backfill_done WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if done.is_some() {
            return Ok(0);
        }
        let hist = tx.execute(
            "UPDATE history SET \"user\" = ?1 WHERE \"user\" = ''",
            params![operator],
        )? as u64;
        // The places V0052 filled from those rows; one the operator already
        // has wins.
        tx.execute(
            "UPDATE OR IGNORE reading_places SET \"user\" = ?1 WHERE \"user\" = ''",
            params![operator],
        )?;
        tx.execute("DELETE FROM reading_places WHERE \"user\" = ''", [])?;
        let ov = tx.execute(
            "INSERT OR IGNORE INTO list_entry_user_state
                (entry_id, \"user\", read_override, updated_at)
             SELECT id, ?1, read_override, updated_at
             FROM list_entries
             WHERE read_override IS NOT NULL",
            params![operator],
        )? as u64;
        tx.execute(
            "INSERT INTO identity_backfill_done (id, done_at) VALUES (1, ?1)",
            params![now_unix],
        )?;
        tx.commit()?;
        Ok(hist + ov)
    }

    /// Set (or clear) a per-user list-entry read override in
    /// `list_entry_user_state`. `override_ = None` deletes the row.
    /// Does NOT touch the frozen `list_entries.read_override` column.
    ///
    /// For an entry on the whole document, a contrary mark on the document
    /// itself is cleared too. That mark comes first in
    /// [`crate::reading::doc_state`], so the switch in the list would otherwise
    /// do nothing. Never bumps the index generation (invariant #25).
    pub fn list_entry_set_user_override(
        &mut self,
        entry_id: &str,
        user: &str,
        override_: Option<&str>,
        now_unix: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM list_entries WHERE id = ?1",
                params![entry_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(crate::Error::NotFound(format!("list entry {entry_id}")));
        }
        match override_ {
            None => {
                tx.execute(
                    "DELETE FROM list_entry_user_state
                     WHERE entry_id = ?1 AND \"user\" = ?2",
                    params![entry_id, user],
                )?;
            }
            Some(ov) => {
                tx.execute(
                    "INSERT INTO list_entry_user_state
                        (entry_id, \"user\", read_override, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(entry_id, \"user\") DO UPDATE SET
                        read_override = excluded.read_override,
                        updated_at = excluded.updated_at",
                    params![entry_id, user, ov, now_unix],
                )?;
                tx.execute(
                    "UPDATE reading_places SET mark = NULL
                     WHERE \"user\" = ?2 AND mark <> ?3
                       AND artifact_id = (SELECT artifact_id FROM list_entries
                                           WHERE id = ?1
                                             AND (anchor IS NULL OR anchor = '{\"kind\":\"file\"}'))",
                    params![entry_id, user, ov],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Per-user read overrides for every entry in `list_id`, keyed by
    /// entry id. Missing keys mean "no override for this user". Pure
    /// SELECT — safe on the read lane.
    pub fn list_entry_user_overrides_for_list(
        &self,
        list_id: &str,
        user: &str,
    ) -> Result<std::collections::HashMap<String, String>> {
        let mut map = std::collections::HashMap::new();
        let mut stmt = self.conn.prepare_cached(
            "SELECT us.entry_id, us.read_override
             FROM list_entry_user_state us
             JOIN list_entries le ON le.id = us.entry_id
             WHERE le.list_id = ?1 AND us.\"user\" = ?2
               AND us.read_override IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![list_id, user], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (id, ov) = r?;
            map.insert(id, ov);
        }
        Ok(map)
    }

    /// Pin an artifact to this kb's corkboard. Idempotent — returns
    /// `true` if a fresh row was inserted, `false` if the artifact was
    /// already on the corkboard (in which case `created_at` is left
    /// untouched, so the original pin time wins).
    pub fn corkboard_add(&mut self, artifact_id: &str, now_unix: i64) -> Result<bool> {
        let inserted = self.conn.execute(
            "INSERT INTO corkboard (artifact_id, created_at) VALUES (?1, ?2)
             ON CONFLICT(artifact_id) DO NOTHING",
            params![artifact_id, now_unix],
        )?;
        Ok(inserted > 0)
    }

    /// Remove an artifact from this kb's corkboard. Returns `true` if a
    /// row was deleted, `false` if it wasn't on the corkboard to begin
    /// with (idempotent).
    pub fn corkboard_remove(&mut self, artifact_id: &str) -> Result<bool> {
        let deleted = self.conn.execute(
            "DELETE FROM corkboard WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        Ok(deleted > 0)
    }

    /// True iff the artifact is on the corkboard. Used by `list_docs`'s
    /// `anchored` projection extension (K3+).
    pub fn corkboard_contains(&self, artifact_id: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM corkboard WHERE artifact_id = ?1",
            params![artifact_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// All corkboard entries, newest-first.
    pub fn corkboard_list(&self) -> Result<Vec<CorkboardRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, created_at FROM corkboard ORDER BY created_at DESC, artifact_id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CorkboardRow {
                    artifact_id: r.get(0)?,
                    created_at_unix: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Row count — cheap; used by the Header anchor-pill badge to skip
    /// a full list fetch.
    pub fn corkboard_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM corkboard", [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    // --- Pinned memories (V0006) ---------------------------------------
    //
    // Same shape as corkboard — pinned memories survive the recall
    // route's DecayPolicy floor at every level. SPA writes pin/unpin via
    // /api/kb/{kb}/memories/{id}/pin.

    pub fn pinned_memory_add(&mut self, artifact_id: &str, now_unix: i64) -> Result<bool> {
        let inserted = self.conn.execute(
            "INSERT INTO pinned_memories (artifact_id, pinned_at) VALUES (?1, ?2)
             ON CONFLICT(artifact_id) DO NOTHING",
            params![artifact_id, now_unix],
        )?;
        Ok(inserted > 0)
    }

    pub fn pinned_memory_remove(&mut self, artifact_id: &str) -> Result<bool> {
        let deleted = self.conn.execute(
            "DELETE FROM pinned_memories WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        Ok(deleted > 0)
    }

    /// All pinned ids — cheap fetch the recall route uses to decorate
    /// the kb's hits. Returns a HashSet for O(1) per-hit lookup.
    pub fn pinned_memories_set(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT artifact_id FROM pinned_memories")?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
        Ok(rows)
    }

    // --- Memory links (V0010 / V0011) -----------------------------------
    //
    // Many-to-many edges between memories (in this memory-scoped kb) and
    // the normal kbs that should recall them. Sentinel `linked_kb = '*'`
    // means "visible everywhere" (global). See V0010 + V0011 SQL
    // headers and the L-track plan for the full mental model.

    /// All `linked_kb` rows for a memory. Includes the `*` sentinel if
    /// the memory is global. Returns an empty Vec when the memory has
    /// no links at all (which only happens between seeding pass and
    /// first link, or for a memory whose user-driven UI ops cleared
    /// every link).
    pub fn memory_links_for(&self, artifact_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT linked_kb FROM memory_links WHERE artifact_id = ?1 ORDER BY linked_kb ASC",
        )?;
        let rows = stmt
            .query_map(params![artifact_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Add a single link. INSERT OR IGNORE — returns `true` if the row
    /// was new, `false` if it already existed. `linked_kb` is the
    /// target kb name (or the `*` sentinel for global).
    pub fn memory_link_add(
        &mut self,
        artifact_id: &str,
        linked_kb: &str,
        now_unix: i64,
    ) -> Result<bool> {
        let inserted = self.conn.execute(
            "INSERT INTO memory_links (artifact_id, linked_kb, created_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(artifact_id, linked_kb) DO NOTHING",
            params![artifact_id, linked_kb, now_unix],
        )?;
        Ok(inserted > 0)
    }

    /// Remove a single link. Returns `true` if a row was deleted.
    pub fn memory_link_remove(&mut self, artifact_id: &str, linked_kb: &str) -> Result<bool> {
        let deleted = self.conn.execute(
            "DELETE FROM memory_links WHERE artifact_id = ?1 AND linked_kb = ?2",
            params![artifact_id, linked_kb],
        )?;
        Ok(deleted > 0)
    }

    /// Atomic replace of the memory's link set. Drops every existing
    /// row for this `artifact_id` then inserts the new set. When
    /// `global` is true, the `*` sentinel is added regardless of
    /// `linked_kbs`. Empty `linked_kbs` + `global = false` means the
    /// memory becomes unlinked (invisible to recall).
    pub fn memory_links_replace(
        &mut self,
        artifact_id: &str,
        linked_kbs: &[String],
        global: bool,
        now_unix: i64,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM memory_links WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO memory_links (artifact_id, linked_kb, created_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(artifact_id, linked_kb) DO NOTHING",
            )?;
            if global {
                stmt.execute(params![artifact_id, "*", now_unix])?;
            }
            for kb in linked_kbs {
                stmt.execute(params![artifact_id, kb, now_unix])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drop every link row for this memory. Paired with the lance
    /// delete in `process_delete` so a removed memory file leaves no
    /// dangling edges. Also clears the seeded tombstone so a
    /// recreated artifact (same id) re-seeds on its next index.
    pub fn memory_links_remove_all(&mut self, artifact_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM memory_links WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        tx.execute(
            "DELETE FROM memory_links_seeded WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Bulk fetch — every (artifact_id → {linked_kb}) edge in this kb.
    /// Called once per recall fan-out (one extra sqlite scan per
    /// memory corpus) so the recall route can do the membership
    /// filter inline without per-hit roundtrips.
    pub fn memory_links_all(
        &self,
    ) -> Result<std::collections::HashMap<String, std::collections::HashSet<String>>> {
        use std::collections::{HashMap, HashSet};
        let mut stmt = self
            .conn
            .prepare_cached("SELECT artifact_id, linked_kb FROM memory_links")?;
        let mut out: HashMap<String, HashSet<String>> = HashMap::new();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, kb) = row?;
            out.entry(id).or_default().insert(kb);
        }
        Ok(out)
    }

    /// V0011 — has this memory ever been seeded? `true` means the
    /// indexer must NOT re-import metas; the existing rows in
    /// `memory_links` are authoritative.
    pub fn memory_links_seeded_has(&self, artifact_id: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_links_seeded WHERE artifact_id = ?1",
            params![artifact_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// V0011 — mark this memory as seeded. Called by the indexer
    /// after the first-time seed pass and by the L4 backfill.
    /// Idempotent.
    pub fn memory_links_seeded_mark(&mut self, artifact_id: &str, now_unix: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO memory_links_seeded (artifact_id, seeded_at) VALUES (?1, ?2)
             ON CONFLICT(artifact_id) DO NOTHING",
            params![artifact_id, now_unix],
        )?;
        Ok(())
    }

    // --- Memory verdicts (V0056) ------------------------------------------
    //
    // What the owner said about a memory. Only the verdict routes write here:
    // a flag, a note or a count never makes a row.

    /// Keep one verdict. A second press of the same one changes neither its
    /// time nor its place in a list; `note` replaces the kept words when it is
    /// given, and an empty one takes them away. `true` when something changed.
    pub fn memory_verdict_set(&mut self, row: &MemoryVerdictRow) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT INTO memory_verdicts (artifact_id, project, verdict, note, by_name, at)
             VALUES (?1, ?2, ?3, NULLIF(?4, ''), ?5, ?6)
             ON CONFLICT(artifact_id, project, verdict) DO UPDATE SET
                note = NULLIF(?4, ''),
                by_name = excluded.by_name
             WHERE ?4 IS NOT NULL AND note IS NOT NULLIF(?4, '')",
            params![
                row.artifact_id,
                row.project,
                row.verdict.as_str(),
                row.note,
                row.by_name,
                row.at,
            ],
        )?;
        Ok(n > 0)
    }

    /// Take one verdict back. `true` when there was one.
    pub fn memory_verdict_remove(
        &mut self,
        artifact_id: &str,
        project: &str,
        verdict: MemoryVerdictKind,
    ) -> Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM memory_verdicts
             WHERE artifact_id = ?1 AND project = ?2 AND verdict = ?3",
            params![artifact_id, project, verdict.as_str()],
        )?;
        Ok(n > 0)
    }

    /// Every verdict of this kb, the newest first. One small scan: a recall
    /// asks once per memory corpus.
    pub fn memory_verdicts_all(&self) -> Result<Vec<MemoryVerdictRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, project, verdict, note, by_name, at
             FROM memory_verdicts
             ORDER BY at DESC, artifact_id ASC, project ASC, verdict ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let said: String = r.get(2)?;
                Ok(MemoryVerdictRow {
                    artifact_id: r.get(0)?,
                    project: r.get(1)?,
                    // The CHECK of the table lets no other word in.
                    verdict: MemoryVerdictKind::parse(&said)
                        .ok_or(rusqlite::Error::InvalidQuery)?,
                    note: r.get(3)?,
                    by_name: r.get(4)?,
                    at: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    // --- Reading lists (V0015, RL-track) ---------------------------------
    //
    // Multiple named, ordered lists per kb; entries target a whole
    // artifact or an anchored section. Cross-kb listing via the HTTP
    // fan-out (bookmarks/sessions precedent). `position` is dense 0-based
    // and renumbered inside one transaction on every structural mutation —
    // race-free because all writes serialise through the storage actor.
    // User-curated state: the indexer delete pass and `purge_kb_data`
    // leave these tables alone (tombstones render at read time).

    fn row_to_list(row: &rusqlite::Row) -> rusqlite::Result<ListRow> {
        Ok(ListRow {
            id: row.get(0)?,
            title: row.get(1)?,
            description: row.get(2)?,
            pinned: row.get::<_, i64>(3)? != 0,
            archived: row.get::<_, i64>(4)? != 0,
            created_at_unix: row.get(5)?,
            updated_at_unix: row.get(6)?,
        })
    }

    fn row_to_list_entry(row: &rusqlite::Row) -> rusqlite::Result<ListEntryRow> {
        Ok(ListEntryRow {
            id: row.get(0)?,
            list_id: row.get(1)?,
            kb: row.get(2)?,
            artifact_id: row.get(3)?,
            anchor_json: row.get(4)?,
            note: row.get(5)?,
            position: row.get(6)?,
            read_override: row.get(7)?,
            words: row.get(8)?,
            anchor_stale: row.get::<_, i64>(9)? != 0,
            created_at_unix: row.get(10)?,
            updated_at_unix: row.get(11)?,
        })
    }

    const LIST_COLS: &'static str =
        "id, title, description, pinned, archived, created_at, updated_at";
    const LIST_ENTRY_COLS: &'static str = "id, list_id, kb, artifact_id, anchor, note, position, \
         read_override, words, anchor_stale, created_at, updated_at";

    /// Ordered entry ids of one list — the renumber input. Works on a
    /// `Transaction` too (it derefs to `Connection`).
    fn list_entry_ids_ordered(conn: &rusqlite::Connection, list_id: &str) -> Result<Vec<String>> {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM list_entries WHERE list_id = ?1 ORDER BY position, id",
        )?;
        let ids = stmt
            .query_map(params![list_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }

    /// Resolve a [`PositionSpec`] to an insert index into `existing`
    /// (which must NOT contain the entry being placed). `Before`/`After`
    /// referencing an unknown sibling is a `NotFound`.
    fn list_resolve_index(existing: &[String], pos: &PositionSpec) -> Result<usize> {
        Ok(match pos {
            PositionSpec::First => 0,
            PositionSpec::Last => existing.len(),
            PositionSpec::At(n) => (*n as usize).min(existing.len()),
            PositionSpec::Before(id) => existing
                .iter()
                .position(|e| e == id)
                .ok_or_else(|| crate::Error::NotFound(format!("list entry {id}")))?,
            PositionSpec::After(id) => {
                existing
                    .iter()
                    .position(|e| e == id)
                    .ok_or_else(|| crate::Error::NotFound(format!("list entry {id}")))?
                    + 1
            }
        })
    }

    /// Rewrite positions dense `0..n` to match `order`, and bump the
    /// parent list's `updated_at` (structural mutations are user actions).
    fn list_renumber_and_touch(
        conn: &rusqlite::Connection,
        list_id: &str,
        order: &[&str],
        now_unix: i64,
    ) -> Result<()> {
        let mut stmt =
            conn.prepare_cached("UPDATE list_entries SET position = ?1 WHERE id = ?2")?;
        for (i, eid) in order.iter().enumerate() {
            stmt.execute(params![i as i64, eid])?;
        }
        conn.execute(
            "UPDATE lists SET updated_at = ?1 WHERE id = ?2",
            params![now_unix, list_id],
        )?;
        Ok(())
    }

    /// Create a list. `Conflict` when another list already uses the title
    /// (case-insensitive — the column is COLLATE NOCASE) so the CLI can
    /// resolve lists by title unambiguously.
    pub fn list_create(
        &mut self,
        id: &str,
        title: &str,
        description: Option<&str>,
        pinned: bool,
        now_unix: i64,
    ) -> Result<ListRow> {
        let clash: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM lists WHERE title = ?1",
                params![title],
                |r| r.get(0),
            )
            .optional()?;
        if clash.is_some() {
            return Err(crate::Error::Conflict(format!(
                "a list titled {title:?} already exists"
            )));
        }
        self.conn.execute(
            "INSERT INTO lists (id, title, description, pinned, archived, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
            params![id, title, description, if pinned { 1 } else { 0 }, now_unix],
        )?;
        Ok(self
            .list_get(id)?
            .expect("list_create just inserted this id"))
    }

    pub fn list_get(&self, id: &str) -> Result<Option<ListRow>> {
        let row = self
            .conn
            .query_row(
                &format!("SELECT {} FROM lists WHERE id = ?1", Self::LIST_COLS),
                params![id],
                Self::row_to_list,
            )
            .optional()?;
        Ok(row)
    }

    /// All lists: pinned first, then newest-touched, id tiebreak.
    pub fn lists_all(&self) -> Result<Vec<ListRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {} FROM lists ORDER BY pinned DESC, updated_at DESC, id ASC",
            Self::LIST_COLS
        ))?;
        let rows = stmt
            .query_map([], Self::row_to_list)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Patch list header fields. `Ok(None)` when the list doesn't exist;
    /// `Conflict` when a title change collides with another list.
    pub fn list_update(
        &mut self,
        id: &str,
        title: Option<&str>,
        description: &Patch<String>,
        pinned: Option<bool>,
        archived: Option<bool>,
        now_unix: i64,
    ) -> Result<Option<ListRow>> {
        let Some(cur) = self.list_get(id)? else {
            return Ok(None);
        };
        if let Some(t) = title {
            let clash: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM lists WHERE title = ?1 AND id != ?2",
                    params![t, id],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_some() {
                return Err(crate::Error::Conflict(format!(
                    "a list titled {t:?} already exists"
                )));
            }
        }
        let new_title = title.unwrap_or(&cur.title);
        let new_desc = description.apply(cur.description);
        let new_pinned = pinned.unwrap_or(cur.pinned);
        let new_archived = archived.unwrap_or(cur.archived);
        self.conn.execute(
            "UPDATE lists SET title = ?1, description = ?2, pinned = ?3, archived = ?4,
                              updated_at = ?5
             WHERE id = ?6",
            params![
                new_title,
                new_desc,
                if new_pinned { 1 } else { 0 },
                if new_archived { 1 } else { 0 },
                now_unix,
                id
            ],
        )?;
        self.list_get(id)
    }

    /// Delete a list; entries cascade (FK ON). `true` if a row was deleted.
    pub fn list_delete(&mut self, id: &str) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM lists WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Insert one entry at `pos`. `NotFound` for an unknown list or an
    /// unknown `Before`/`After` sibling; `Conflict` when the exact target
    /// `(artifact_id, anchor)` is already in the list.
    ///
    /// v0.34 X1 — the legacy `list_entries.read_override` column is frozen
    /// (always written NULL). When `new.read_override` is set, the value
    /// lands in `list_entry_user_state` for `user` inside the same
    /// transaction.
    pub fn list_entry_add(
        &mut self,
        new: &NewListEntry,
        pos: &PositionSpec,
        user: &str,
        now_unix: i64,
    ) -> Result<ListEntryRow> {
        let tx = self.conn.transaction()?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM lists WHERE id = ?1",
                params![new.list_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(crate::Error::NotFound(format!("list {}", new.list_id)));
        }
        let dup: Option<String> = tx
            .query_row(
                "SELECT id FROM list_entries
                 WHERE list_id = ?1 AND artifact_id = ?2
                   AND ifnull(anchor, '') = ifnull(?3, '')",
                params![new.list_id, new.artifact_id, new.anchor_json],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(crate::Error::Conflict(
                "this target is already in the list (same artifact + anchor)".into(),
            ));
        }
        let ids = Self::list_entry_ids_ordered(&tx, &new.list_id)?;
        let idx = Self::list_resolve_index(&ids, pos)?;
        // Legacy column frozen: always NULL. Per-user override (if any)
        // goes into list_entry_user_state below.
        tx.execute(
            "INSERT INTO list_entries
               (id, list_id, kb, artifact_id, anchor, note, position,
                read_override, words, anchor_stale, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, 0, ?9, ?9)",
            params![
                new.id,
                new.list_id,
                new.kb,
                new.artifact_id,
                new.anchor_json,
                new.note,
                idx as i64, // provisional; renumber below makes it exact
                new.words,
                now_unix
            ],
        )?;
        if let Some(ref ov) = new.read_override {
            tx.execute(
                "INSERT INTO list_entry_user_state
                    (entry_id, \"user\", read_override, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(entry_id, \"user\") DO UPDATE SET
                    read_override = excluded.read_override,
                    updated_at = excluded.updated_at",
                params![new.id, user, ov, now_unix],
            )?;
        }
        let mut order: Vec<&str> = ids.iter().map(String::as_str).collect();
        order.insert(idx, &new.id);
        Self::list_renumber_and_touch(&tx, &new.list_id, &order, now_unix)?;
        tx.commit()?;
        Ok(self
            .list_entry_get(&new.id)?
            .expect("list_entry_add just inserted this id"))
    }

    pub fn list_entry_get(&self, entry_id: &str) -> Result<Option<ListEntryRow>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    "SELECT {} FROM list_entries WHERE id = ?1",
                    Self::LIST_ENTRY_COLS
                ),
                params![entry_id],
                Self::row_to_list_entry,
            )
            .optional()?;
        Ok(row)
    }

    /// One list's entries in display order.
    pub fn list_entries_for_list(&self, list_id: &str) -> Result<Vec<ListEntryRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {} FROM list_entries WHERE list_id = ?1 ORDER BY position, id",
            Self::LIST_ENTRY_COLS
        ))?;
        let rows = stmt
            .query_map(params![list_id], Self::row_to_list_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every entry in the kb — the cross-kb index roll-up input.
    pub fn list_entries_all(&self) -> Result<Vec<ListEntryRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {} FROM list_entries ORDER BY list_id, position, id",
            Self::LIST_ENTRY_COLS
        ))?;
        let rows = stmt
            .query_map([], Self::row_to_list_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Entries targeting one artifact, across all lists — the
    /// ListAnchorHook's per-reindex lookup (indexed, ~free when unused).
    pub fn list_entries_for_artifact(&self, artifact_id: &str) -> Result<Vec<ListEntryRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {} FROM list_entries WHERE artifact_id = ?1 ORDER BY list_id, position",
            Self::LIST_ENTRY_COLS
        ))?;
        let rows = stmt
            .query_map(params![artifact_id], Self::row_to_list_entry)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Patch one entry's content fields (note / anchor / read_override).
    /// Non-structural: positions and the parent list's `updated_at` stay.
    /// Setting or clearing the anchor resets `anchor_stale` and rewrites
    /// `words` (`Set` carries the fresh per-section estimate).
    ///
    /// v0.34 X1 — `read_override` routes to `list_entry_user_state` for
    /// `user` (never writes the frozen `list_entries.read_override`
    /// column). `Patch::Keep` leaves the per-user row alone.
    pub fn list_entry_update(
        &mut self,
        entry_id: &str,
        note: &Patch<String>,
        anchor: &Patch<(String, Option<i64>)>,
        read_override: &Patch<String>,
        user: &str,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        let Some(cur) = self.list_entry_get(entry_id)? else {
            return Ok(None);
        };
        let new_note = note.apply(cur.note.clone());
        let (new_anchor, new_words, new_stale) = match anchor {
            Patch::Keep => (cur.anchor_json.clone(), cur.words, cur.anchor_stale),
            Patch::Clear => (None, None, false),
            Patch::Set((json, words)) => (Some(json.clone()), *words, false),
        };
        if !anchor.is_keep() {
            // Re-anchoring can collide with an existing entry's target.
            let dup: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM list_entries
                     WHERE list_id = ?1 AND artifact_id = ?2
                       AND ifnull(anchor, '') = ifnull(?3, '') AND id != ?4",
                    params![cur.list_id, cur.artifact_id, new_anchor, entry_id],
                    |r| r.get(0),
                )
                .optional()?;
            if dup.is_some() {
                return Err(crate::Error::Conflict(
                    "another entry in this list already has that target".into(),
                ));
            }
        }
        // Note/anchor/updated_at only — never touch frozen read_override.
        self.conn.execute(
            "UPDATE list_entries
             SET note = ?1, anchor = ?2, words = ?3, anchor_stale = ?4,
                 updated_at = ?5
             WHERE id = ?6",
            params![
                new_note,
                new_anchor,
                new_words,
                if new_stale { 1 } else { 0 },
                now_unix,
                entry_id
            ],
        )?;
        // Per-user override lives in list_entry_user_state.
        match read_override {
            Patch::Keep => {}
            Patch::Clear => {
                self.list_entry_set_user_override(entry_id, user, None, now_unix)?;
            }
            Patch::Set(ov) => {
                self.list_entry_set_user_override(entry_id, user, Some(ov.as_str()), now_unix)?;
            }
        }
        self.list_entry_get(entry_id)
    }

    /// Move one entry within its list. `Ok(None)` when the entry isn't in
    /// `list_id`; `NotFound` for an unknown `Before`/`After` sibling.
    pub fn list_entry_move(
        &mut self,
        list_id: &str,
        entry_id: &str,
        pos: &PositionSpec,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        let tx = self.conn.transaction()?;
        let ids = Self::list_entry_ids_ordered(&tx, list_id)?;
        if !ids.iter().any(|i| i == entry_id) {
            return Ok(None);
        }
        let reduced: Vec<String> = ids.into_iter().filter(|i| i != entry_id).collect();
        let idx = Self::list_resolve_index(&reduced, pos)?;
        let mut order: Vec<&str> = reduced.iter().map(String::as_str).collect();
        order.insert(idx, entry_id);
        Self::list_renumber_and_touch(&tx, list_id, &order, now_unix)?;
        tx.execute(
            "UPDATE list_entries SET updated_at = ?1 WHERE id = ?2",
            params![now_unix, entry_id],
        )?;
        tx.commit()?;
        self.list_entry_get(entry_id)
    }

    /// Remove one entry, renumbering the remainder. Returns the removed
    /// row (`None` when it wasn't in `list_id` — idempotent for routes).
    pub fn list_entry_remove(
        &mut self,
        list_id: &str,
        entry_id: &str,
        now_unix: i64,
    ) -> Result<Option<ListEntryRow>> {
        let tx = self.conn.transaction()?;
        let row = tx
            .query_row(
                &format!(
                    "SELECT {} FROM list_entries WHERE id = ?1 AND list_id = ?2",
                    Self::LIST_ENTRY_COLS
                ),
                params![entry_id, list_id],
                Self::row_to_list_entry,
            )
            .optional()?;
        let Some(row) = row else {
            return Ok(None);
        };
        tx.execute("DELETE FROM list_entries WHERE id = ?1", params![entry_id])?;
        let remaining = Self::list_entry_ids_ordered(&tx, list_id)?;
        let order: Vec<&str> = remaining.iter().map(String::as_str).collect();
        Self::list_renumber_and_touch(&tx, list_id, &order, now_unix)?;
        tx.commit()?;
        Ok(Some(row))
    }

    /// v0.33 X3 — delete every entry in `entry_ids` that still belongs to
    /// `list_id`, renumber survivors, bump list `updated_at`. ONE
    /// transaction. Returns the removed rows (order undefined). Empty
    /// `entry_ids` is a no-op (Ok(vec![])). Unknown ids are skipped.
    pub fn list_entries_remove_many(
        &mut self,
        list_id: &str,
        entry_ids: &[String],
        now_unix: i64,
    ) -> Result<Vec<ListEntryRow>> {
        if entry_ids.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.conn.transaction()?;
        let mut removed = Vec::new();
        for eid in entry_ids {
            let row = tx
                .query_row(
                    &format!(
                        "SELECT {} FROM list_entries WHERE id = ?1 AND list_id = ?2",
                        Self::LIST_ENTRY_COLS
                    ),
                    params![eid, list_id],
                    Self::row_to_list_entry,
                )
                .optional()?;
            if let Some(row) = row {
                tx.execute("DELETE FROM list_entries WHERE id = ?1", params![eid])?;
                removed.push(row);
            }
        }
        if !removed.is_empty() {
            let remaining = Self::list_entry_ids_ordered(&tx, list_id)?;
            let order: Vec<&str> = remaining.iter().map(String::as_str).collect();
            Self::list_renumber_and_touch(&tx, list_id, &order, now_unix)?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Machine write from the indexer's ListAnchorHook: refreshed
    /// resolution state + word estimates after a reindex. Deliberately
    /// does NOT touch `updated_at` — a reindex must not churn the SPA's
    /// recency ordering. `words: None` keeps the prior estimate.
    pub fn list_entries_sync_resolution(&mut self, updates: &[ResolutionUpdate]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE list_entries
                 SET anchor_stale = ?1, words = COALESCE(?2, words)
                 WHERE id = ?3",
            )?;
            for u in updates {
                n += stmt.execute(params![
                    if u.anchor_stale { 1 } else { 0 },
                    u.words,
                    u.entry_id
                ])?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// Bulk-load entries from an import. `Replace` wipes the list first —
    /// the true round-trip mode — preserving `created_at` for incoming
    /// entries whose id matches a pre-import row (the `kb-entry` comment
    /// round-trip). `Append` keeps existing entries and skips incoming
    /// duplicates. One transaction; returns the number inserted.
    ///
    /// v0.34 X1 — the legacy `list_entries.read_override` column is frozen
    /// (always written NULL). Read markers on incoming entries land in
    /// `list_entry_user_state` for `user` inside the same transaction
    /// (invariant #25: one tx + one `list.updated`).
    pub fn list_import_entries(
        &mut self,
        list_id: &str,
        mode: ImportMode,
        entries: &[NewListEntry],
        user: &str,
        now_unix: i64,
    ) -> Result<usize> {
        use std::collections::{HashMap, HashSet};

        let tx = self.conn.transaction()?;
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM lists WHERE id = ?1",
                params![list_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(crate::Error::NotFound(format!("list {list_id}")));
        }

        // Pre-import created_at by id (Replace keeps them across the wipe).
        let mut created_by_id: HashMap<String, i64> = HashMap::new();
        {
            let mut stmt =
                tx.prepare_cached("SELECT id, created_at FROM list_entries WHERE list_id = ?1")?;
            for r in stmt.query_map(params![list_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })? {
                let (id, at) = r?;
                created_by_id.insert(id, at);
            }
        }

        // Existing targets + next position (Append dedupe baseline).
        let mut seen_targets: HashSet<(String, String)> = HashSet::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut next_pos: i64 = 0;
        match mode {
            ImportMode::Replace => {
                tx.execute(
                    "DELETE FROM list_entries WHERE list_id = ?1",
                    params![list_id],
                )?;
            }
            ImportMode::Append => {
                let mut stmt = tx.prepare_cached(
                    "SELECT id, artifact_id, ifnull(anchor, '') FROM list_entries
                     WHERE list_id = ?1",
                )?;
                for r in stmt.query_map(params![list_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })? {
                    let (id, art, anc) = r?;
                    seen_ids.insert(id);
                    seen_targets.insert((art, anc));
                    next_pos += 1;
                }
            }
        }

        let mut inserted = 0usize;
        // Collect (entry_id, override) pairs to upsert after the insert
        // loop (stmt borrows tx; user-state upserts run on the same tx
        // after the prepared statements drop).
        let mut pending_overrides: Vec<(String, String)> = Vec::new();
        {
            let mut exists_elsewhere =
                tx.prepare_cached("SELECT 1 FROM list_entries WHERE id = ?1 AND list_id != ?2")?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO list_entries
                   (id, list_id, kb, artifact_id, anchor, note, position,
                    read_override, words, anchor_stale, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, 0, ?9, ?10)",
            )?;
            for e in entries {
                let target = (
                    e.artifact_id.clone(),
                    e.anchor_json.clone().unwrap_or_default(),
                );
                // Defensive dedupe within the batch and (Append) against
                // existing rows — a malformed import must not 500 on the
                // unique index. Duplicate TARGETS are skipped; id problems
                // are repaired by reminting instead (below).
                if seen_targets.contains(&target) {
                    continue;
                }
                // The id is a TABLE-wide PK: a round-tripped id belonging
                // to THIS list (Replace just wiped it) is preserved so
                // `created_at` survives; an id living in another list —
                // a cross-list import — gets a fresh id rather than a
                // constraint failure. Same for an id repeated in-batch.
                let mut id = e.id.clone();
                let clashes_in_batch = seen_ids.contains(&id);
                let clashes_elsewhere = exists_elsewhere
                    .query_row(params![id, list_id], |_| Ok(()))
                    .optional()?
                    .is_some();
                if clashes_in_batch || clashes_elsewhere {
                    id = crate::lists::new_entry_id();
                }
                // created_at preservation keys on the ORIGINAL id — only
                // pre-import rows of this list populate the map.
                let created = created_by_id.get(&e.id).copied().unwrap_or(now_unix);
                // Legacy column frozen: always NULL. Per-user override
                // (if any) is staged for list_entry_user_state below.
                stmt.execute(params![
                    id,
                    list_id,
                    e.kb,
                    e.artifact_id,
                    e.anchor_json,
                    e.note,
                    next_pos,
                    e.words,
                    created,
                    now_unix
                ])?;
                if let Some(ref ov) = e.read_override {
                    pending_overrides.push((id.clone(), ov.clone()));
                }
                seen_targets.insert(target);
                seen_ids.insert(id);
                next_pos += 1;
                inserted += 1;
            }
        }
        for (entry_id, ov) in &pending_overrides {
            tx.execute(
                "INSERT INTO list_entry_user_state
                    (entry_id, \"user\", read_override, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(entry_id, \"user\") DO UPDATE SET
                    read_override = excluded.read_override,
                    updated_at = excluded.updated_at",
                params![entry_id, user, ov, now_unix],
            )?;
        }
        tx.execute(
            "UPDATE lists SET updated_at = ?1 WHERE id = ?2",
            params![now_unix, list_id],
        )?;
        tx.commit()?;
        Ok(inserted)
    }

    // --- Sessions enrichment (V0008) ------------------------------------
    //
    // One row per memory-session artifact in this kb. Populated by the
    // indexer (`kb_core::indexer`) when a doc lands with
    // `kb_category = "memory-session"`. Read by the HTTP /api/sessions
    // route via the storage actor.
    //
    // EVERY aggregate/list read here MUST scope to the newest capture per
    // session id via [`newest_capture_pred`] (invariant #11) — see that fn's
    // doc for why a bare `GROUP BY cwd` / `COUNT(*)` is a live double-count.

    /// Upsert a session enrichment row. Replaces on conflict — the
    /// indexer reruns on every reindex, so the latest parse wins.
    ///
    /// PF-R1 (V0040) — also maintains the materialized `is_newest` flag in
    /// the SAME transaction: this row's (post-upsert) session_id group is
    /// always re-derived, since a first-ever capture, an out-of-order
    /// capture, or a reindex that only touches other columns all fall out of
    /// the same recompute. A reindex can also REPAIR an existing
    /// artifact_id's `session_id` (the truncated-meta bug's fix path,
    /// invariant #11) — when that happens the OLD group loses a member and
    /// must be re-derived too, or it could be left with no flagged row at
    /// all (if this was its only capture) or a stale one (if not).
    pub fn sessions_upsert(&mut self, row: &SessionRow) -> Result<()> {
        let tx = self.conn.transaction()?;
        let prior_session_id: Option<String> = tx
            .query_row(
                "SELECT session_id FROM sessions WHERE artifact_id = ?1",
                params![row.artifact_id],
                |r| r.get(0),
            )
            .optional()?;
        // `is_newest` is deliberately absent from the ON CONFLICT SET list
        // below: it is a materialized derived flag, re-derived explicitly
        // after this statement via `recompute_is_newest`, never blindly
        // overwritten by the `excluded` value (which is always the literal
        // 0 placeholder a re-run through this same INSERT would otherwise
        // clobber it with).
        tx.execute(
            "INSERT INTO sessions
                (artifact_id, session_id, started_at, ended_at,
                 message_count, first_user_prompt, source_relative,
                 title, cwd, git_branch, files_read_count, files_edited_count,
                 token_total, tool_calls, model, error_count,
                 subagent_count, subagent_tokens, subagent_tool_calls,
                 subagent_files_edited, subagent_launched_unstatted,
                 project_key, repo_root, harness, cc_version,
                 last_assistant_text, all_cwds, commit_count, user_turns,
                 active_secs, substance, segment_of, segment_idx, evidence_json,
                 parent_session_id, root_session_id, project_slug,
                 continued_from_harness, continued_from_session_id, is_newest)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                     ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
                     ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, 0)
             ON CONFLICT(artifact_id) DO UPDATE SET
                session_id                  = excluded.session_id,
                started_at                  = excluded.started_at,
                ended_at                    = excluded.ended_at,
                message_count               = excluded.message_count,
                first_user_prompt           = excluded.first_user_prompt,
                source_relative             = excluded.source_relative,
                title                       = excluded.title,
                cwd                         = excluded.cwd,
                git_branch                  = excluded.git_branch,
                files_read_count            = excluded.files_read_count,
                files_edited_count          = excluded.files_edited_count,
                token_total                 = excluded.token_total,
                tool_calls                  = excluded.tool_calls,
                model                       = excluded.model,
                error_count                 = excluded.error_count,
                subagent_count              = excluded.subagent_count,
                subagent_tokens             = excluded.subagent_tokens,
                subagent_tool_calls         = excluded.subagent_tool_calls,
                subagent_files_edited       = excluded.subagent_files_edited,
                subagent_launched_unstatted = excluded.subagent_launched_unstatted,
                project_key                 = excluded.project_key,
                repo_root                   = excluded.repo_root,
                harness                     = excluded.harness,
                cc_version                  = excluded.cc_version,
                last_assistant_text         = excluded.last_assistant_text,
                all_cwds                    = excluded.all_cwds,
                commit_count                = excluded.commit_count,
                user_turns                  = excluded.user_turns,
                active_secs                 = excluded.active_secs,
                substance                   = excluded.substance,
                segment_of                  = excluded.segment_of,
                segment_idx                 = excluded.segment_idx,
                evidence_json               = excluded.evidence_json,
                parent_session_id           = COALESCE(excluded.parent_session_id, sessions.parent_session_id),
                root_session_id             = COALESCE(excluded.root_session_id, sessions.root_session_id),
                project_slug                = COALESCE(excluded.project_slug, sessions.project_slug),
                continued_from_harness      = COALESCE(excluded.continued_from_harness, sessions.continued_from_harness),
                continued_from_session_id   = COALESCE(excluded.continued_from_session_id, sessions.continued_from_session_id)",
            params![
                row.artifact_id,
                row.session_id,
                row.started_at,
                row.ended_at,
                row.message_count,
                row.first_user_prompt,
                row.source_relative,
                row.title,
                row.cwd,
                row.git_branch,
                row.files_read_count,
                row.files_edited_count,
                row.token_total as i64,
                row.tool_calls,
                row.model,
                row.error_count,
                row.subagent_count,
                row.subagent_tokens as i64,
                row.subagent_tool_calls,
                row.subagent_files_edited,
                row.subagent_launched_unstatted,
                row.project_key,
                row.repo_root,
                row.harness,
                row.cc_version,
                row.last_assistant_text,
                row.all_cwds,
                row.commit_count,
                row.user_turns,
                row.active_secs,
                row.substance,
                row.segment_of,
                row.segment_idx,
                row.evidence_json,
                row.parent_session_id,
                row.root_session_id,
                row.project_slug,
                row.continued_from_harness,
                row.continued_from_session_id,
            ],
        )?;
        recompute_is_newest(&tx, &row.session_id)?;
        if let Some(prior) = prior_session_id {
            if prior != row.session_id {
                recompute_is_newest(&tx, &prior)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove a session row by its artifact id. Returns the number of
    /// `sessions` rows deleted (0 or 1). Also drops the session's
    /// `session_files` edges (V0017) — they share the V0008 lifecycle and
    /// vanish with their parent. All six DELETEs run in one transaction so a
    /// mid-cascade failure never leaves orphan child rows.
    ///
    /// NOT the production unlink path (corrected, O3): the doc used to claim
    /// "Called by the indexer when the underlying memory-session file is
    /// unlinked", and that was false — `StorageHandle::sessions_delete`
    /// (actor.rs) has no caller anywhere in the tree, and the real path runs
    /// `cascade.rs` → [`Self::cascade_delete_doc`], whose table set is
    /// [`CASCADE_STEPS`]. That gap is how `memory_recalls` leaked on every
    /// delete: THIS function deleted its rows correctly and nothing called it.
    /// The invariant is now enforced where the real path lives — this doc no
    /// longer claims a guarantee only this dead code provided, and
    /// `every_artifact_id_keyed_table_is_in_a_lifecycle_registry` fails if a
    /// future table is added to `sessions_delete` but not to `CASCADE_STEPS`.
    pub fn sessions_delete(&mut self, artifact_id: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_files WHERE artifact_id_session = ?1",
            params![artifact_id],
        )?;
        tx.execute(
            "DELETE FROM session_decisions WHERE artifact_id_session = ?1",
            params![artifact_id],
        )?;
        tx.execute(
            "DELETE FROM session_commits WHERE artifact_id_session = ?1",
            params![artifact_id],
        )?;
        tx.execute(
            "DELETE FROM session_research WHERE artifact_id_session = ?1",
            params![artifact_id],
        )?;
        // MI-W1.1 (revised) — `memory_recalls` is keyed by THIS capture's
        // own `artifact_id` (see `memory_recalls_replace`'s doc comment),
        // exactly like `session_files`/`session_decisions`/etc above: this
        // cascade drops precisely the rows this one capture wrote, whether
        // it's the live capture or an already-superseded stale one — a
        // different capture (different `artifact_id`, same `session_id`)
        // is untouched, matching every other child table's cascade here.
        tx.execute(
            "DELETE FROM memory_recalls WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        // PF-R1 (V0040) — read the row's session_id BEFORE the delete so its
        // capture group's `is_newest` flag can be re-derived after: the
        // deleted row may have been the group's currently-flagged newest.
        let session_id: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT session_id, segment_of FROM sessions WHERE artifact_id = ?1",
                params![artifact_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let n = tx.execute(
            "DELETE FROM sessions WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        if let Some((sid, raw)) = session_id {
            recompute_is_newest(&tx, &sid)?;
            drop_served_recalls_if_no_capture(&tx, &sid)?;
            // V0045/seg1 — serve rows carry the chain's RAW id: deleting the
            // chain's last remaining part must reclaim them too.
            if let Some(raw) = raw {
                drop_served_recalls_if_no_capture(&tx, &raw)?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    /// Fill NULL `sessions.project_key` values from a path already on the row.
    ///
    /// Eligible rows are `project_key IS NULL` with a non-empty `repo_root`
    /// or `cwd`. The key source is `repo_root` when that is non-empty, else
    /// `cwd`. The written value is [`crate::session_bundle::project_key_of`]
    /// of that path. Rows that already have a `project_key` are left alone.
    /// SQLite only: no reindex, no Lance write.
    ///
    /// `apply = false` returns `(would_change, 0)` and writes nothing.
    /// `apply = true` returns `(would_change, changed)`. A second apply
    /// changes 0.
    pub fn sessions_backfill_project_key(&mut self, apply: bool) -> Result<(u64, u64)> {
        let candidates: Vec<(String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT artifact_id,
                        COALESCE(NULLIF(repo_root, ''), NULLIF(cwd, ''))
                 FROM sessions
                 WHERE project_key IS NULL
                   AND COALESCE(NULLIF(repo_root, ''), NULLIF(cwd, '')) IS NOT NULL",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let would_change = candidates.len() as u64;
        if !apply {
            return Ok((would_change, 0));
        }
        let tx = self.conn.transaction()?;
        let changed = {
            let mut upd = tx.prepare(
                "UPDATE sessions
                 SET project_key = ?1
                 WHERE artifact_id = ?2
                   AND project_key IS NULL",
            )?;
            let mut n = 0u64;
            for (artifact_id, path) in &candidates {
                let key = crate::session_bundle::project_key_of(path);
                n += upd.execute(params![key, artifact_id])? as u64;
            }
            n
        };
        tx.commit()?;
        Ok((would_change, changed))
    }

    /// V0047 — fill ONLY NULL `parent_session_id` / `root_session_id` /
    /// `project_slug` on omp rows matching `session_id` or `segment_of`.
    /// Returns `(would_change, changed, unmatched)`: `would_change` and
    /// `changed` count ROWS (one per row whose NULL columns an item
    /// would fill — an item can match several rows), while `unmatched`
    /// counts ITEMS (one per item with no matching row).
    /// `apply=false` writes nothing. Never overwrites a non-NULL value;
    /// never touches a non-omp row. A second apply reports `(0, 0)` once
    /// filled.
    pub fn sessions_backfill_tree(
        &mut self,
        apply: bool,
        items: &[BackfillTreeItem],
    ) -> Result<(u64, u64, u64)> {
        let mut would: u64 = 0;
        let mut matched: u64 = 0;
        let tx = self.conn.transaction()?;
        let mut changed: u64 = 0;
        {
            let mut count_stmt = tx.prepare(
                "SELECT COUNT(*) FROM sessions
                 WHERE harness = 'omp' AND (session_id = ?1 OR segment_of = ?1)
                   AND ((?2 IS NOT NULL AND parent_session_id IS NULL)
                     OR (?3 IS NOT NULL AND root_session_id IS NULL)
                     OR (?4 IS NOT NULL AND project_slug IS NULL))",
            )?;
            let mut exist_stmt = tx.prepare(
                "SELECT COUNT(*) FROM sessions
                 WHERE harness = 'omp' AND (session_id = ?1 OR segment_of = ?1)",
            )?;
            let mut upd_stmt = tx.prepare(
                "UPDATE sessions
                 SET parent_session_id = COALESCE(parent_session_id, ?2),
                     root_session_id = COALESCE(root_session_id, ?3),
                     project_slug = COALESCE(project_slug, ?4)
                 WHERE harness = 'omp' AND (session_id = ?1 OR segment_of = ?1)
                   AND ((?2 IS NOT NULL AND parent_session_id IS NULL)
                     OR (?3 IS NOT NULL AND root_session_id IS NULL)
                     OR (?4 IS NOT NULL AND project_slug IS NULL))",
            )?;
            for (sid, parent, root, slug) in items {
                let c: i64 =
                    count_stmt.query_row(params![sid, parent, root, slug], |r| r.get(0))?;
                if c > 0 {
                    would += c as u64;
                }
                let e: i64 = exist_stmt.query_row(params![sid], |r| r.get(0))?;
                if e == 0 {
                    matched += 1;
                }
                if apply {
                    changed += upd_stmt.execute(params![sid, parent, root, slug])? as u64;
                }
            }
        }
        tx.commit()?;
        Ok((would, changed, matched))
    }

    /// R4 — replace the full research list for one session artifact in one tx.
    pub fn session_research_replace(
        &mut self,
        artifact_id_session: &str,
        research: &[SessionResearchRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_research WHERE artifact_id_session = ?1",
            params![artifact_id_session],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO session_research
                    (artifact_id_session, session_id, seq, kind, query)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for r in research {
                stmt.execute(params![
                    r.artifact_id_session,
                    r.session_id,
                    r.seq,
                    r.kind,
                    r.query,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// R4 — the research signals one session produced, in order. Newest capture
    /// only (#11): older Stop-hook captures re-record the same session, so a
    /// `session_id` join would return them N times.
    pub fn session_research_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionResearchRow>> {
        let mut map = self.session_research_for_sessions(&[session_id.to_string()])?;
        Ok(map.remove(session_id).unwrap_or_default())
    }

    /// Batched form of [`Self::session_research_for_session`]: one `IN (...)`
    /// query + newest-capture pred (#11) per row, keyed by `session_id`.
    pub fn session_research_for_sessions(
        &self,
        session_ids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<SessionResearchRow>>> {
        if session_ids.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let placeholders = vec!["?"; session_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id_session, session_id, seq, kind, query
             FROM session_research
             WHERE session_id IN ({placeholders})
               AND {}
             ORDER BY session_id ASC, seq ASC",
            // The correlation target MUST be qualified by the outer table's
            // own name (`session_research.session_id`), never a bare
            // `session_id` — the subquery's own `sessions AS s2` range var
            // ALSO has a `session_id` column, and SQLite's (standard SQL)
            // name resolution binds an unqualified reference to the
            // INNERMOST matching scope silently, no ambiguity error. A bare
            // `session_id` here would self-correlate against `s2` and
            // degenerate into "pick whichever session in the ENTIRE
            // `sessions` table has the globally largest started_at", not
            // "this row's own session's newest capture" — same pre-existing
            // bug class as `memory_recalls_counts_for_ids`'s MI-W1.R fix,
            // caught here because this fn batches MANY session_ids at once.
            newest_capture_pred("artifact_id_session", "session_research.session_id")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(session_ids.iter()), |r| {
                Ok(SessionResearchRow {
                    artifact_id_session: r.get(0)?,
                    session_id: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    query: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out: std::collections::HashMap<String, Vec<SessionResearchRow>> =
            std::collections::HashMap::new();
        for row in rows {
            out.entry(row.session_id.clone()).or_default().push(row);
        }
        Ok(out)
    }

    /// W4/R8/ADD-2 — every `grok_job` research row across every session whose
    /// query is exactly `ulid` (the driver-side sniffer's join key), scoped
    /// to each matching session's OWN newest capture (#11 — the correlated
    /// form, same as `sessions_research_rollup`, since this scans across
    /// MANY sessions rather than one known `session_id`). Powers
    /// `GET /api/sessions/by-job/{ulid}` / `kb sessions by-job` — a Claude
    /// Code session that drove (or, from W5, was driven BY) a grokclaude job.
    pub fn session_research_by_job(&self, ulid: &str) -> Result<Vec<SessionResearchRow>> {
        let sql = format!(
            "SELECT artifact_id_session, session_id, seq, kind, query
             FROM session_research r
             WHERE r.kind = 'grok_job' AND r.query = ?1
               AND {}
             ORDER BY r.session_id ASC, r.seq ASC",
            newest_capture_pred("r.artifact_id_session", "r.session_id")
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![ulid], |r| {
                Ok(SessionResearchRow {
                    artifact_id_session: r.get(0)?,
                    session_id: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    query: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Replace the full commits list for one session artifact in one tx.
    /// Shas are stored lower-case, as git prints them: the prefix lookup
    /// ([`Self::session_commits_by_sha_prefix`]) is a case-sensitive range,
    /// and `sha` is lifted from tool output that could carry any case.
    pub fn session_commits_replace(
        &mut self,
        artifact_id_session: &str,
        commits: &[SessionCommitRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_commits WHERE artifact_id_session = ?1",
            params![artifact_id_session],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO session_commits
                    (artifact_id_session, session_id, seq, kind, sha, subject,
                     sha_full, repo_root, resolved, author, parents, trailers)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for c in commits {
                stmt.execute(params![
                    c.artifact_id_session,
                    c.session_id,
                    c.seq,
                    c.kind,
                    c.sha.as_deref().map(str::to_ascii_lowercase),
                    c.subject,
                    c.sha_full.as_deref().map(str::to_ascii_lowercase),
                    c.repo_root,
                    c.resolved,
                    c.author,
                    c.parents,
                    c.trailers,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The commits one session produced, in order. Newest capture only (#11).
    pub fn session_commits_for_session(&self, session_id: &str) -> Result<Vec<SessionCommitRow>> {
        let mut map = self.session_commits_for_sessions(&[session_id.to_string()])?;
        Ok(map.remove(session_id).unwrap_or_default())
    }

    /// Batched form of [`Self::session_commits_for_session`]: one `IN (...)`
    /// query + newest-capture pred (#11) per row, keyed by `session_id`.
    /// Empty input → empty map (no SQL). Missing sessions are simply absent.
    pub fn session_commits_for_sessions(
        &self,
        session_ids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<SessionCommitRow>>> {
        if session_ids.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let placeholders = vec!["?"; session_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id_session, session_id, seq, kind, sha, subject,
                    sha_full, repo_root, resolved, author, parents, trailers
             FROM session_commits
             WHERE session_id IN ({placeholders})
               AND {}
             ORDER BY session_id ASC, seq ASC",
            // Qualified by the outer table's own name — see the identical
            // rationale on `session_research_for_sessions` above (a bare
            // `session_id` here self-correlates against the subquery's own
            // `sessions AS s2` and collapses to the globally-newest session
            // across the WHOLE table, not each row's own session).
            newest_capture_pred("artifact_id_session", "session_commits.session_id")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(session_ids.iter()), |r| {
                Ok(SessionCommitRow {
                    artifact_id_session: r.get(0)?,
                    session_id: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    sha: r.get(4)?,
                    subject: r.get(5)?,
                    sha_full: r.get(6)?,
                    repo_root: r.get(7)?,
                    resolved: r.get(8)?,
                    author: r.get(9)?,
                    parents: r.get(10)?,
                    trailers: r.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out: std::collections::HashMap<String, Vec<SessionCommitRow>> =
            std::collections::HashMap::new();
        for row in rows {
            out.entry(row.session_id.clone()).or_default().push(row);
        }
        Ok(out)
    }

    /// `SELECT` column list shared by [`Self::session_commits_by_sha_prefix`]
    /// and [`Self::session_commits_page`] — the `session_commits` columns in
    /// [`SessionCommitRow`]'s canonical order, plus the owning session's
    /// `started_at` (both queries JOIN `sessions` directly rather than the
    /// `session_commits_for_session` correlated-subquery pattern, since here
    /// the caller doesn't already know which `session_id` it wants).
    const COMMIT_JOIN_COLS: &'static str =
        "sc.artifact_id_session, sc.session_id, sc.seq, sc.kind, \
         sc.sha, sc.subject, sc.sha_full, sc.repo_root, sc.resolved, sc.author, \
         sc.parents, sc.trailers, s.started_at";

    fn map_commit_join_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(SessionCommitRow, i64)> {
        Ok((
            SessionCommitRow {
                artifact_id_session: r.get(0)?,
                session_id: r.get(1)?,
                seq: r.get(2)?,
                kind: r.get(3)?,
                sha: r.get(4)?,
                subject: r.get(5)?,
                sha_full: r.get(6)?,
                repo_root: r.get(7)?,
                resolved: r.get(8)?,
                author: r.get(9)?,
                parents: r.get(10)?,
                trailers: r.get(11)?,
            },
            r.get(12)?,
        ))
    }

    /// kb-code Wave 0 (W0.6) — `GET /api/sessions/by-commit?sha=`:
    /// `session_commits` rows whose `sha` OR `sha_full` (V0025) starts with
    /// `prefix` in any case, scoped to each session's NEWEST capture
    /// (#11 — an older re-recorded capture would otherwise duplicate a
    /// match). `prefix` is expected pre-validated by the route (>=7 hex
    /// chars). Joined in the SAME query with the
    /// owning session's `started_at`/`title`/`first_user_prompt` (co-located
    /// in this kb's sqlite db) so the route needs no second round trip to
    /// compute a display name.
    pub fn session_commits_by_sha_prefix(&self, prefix: &str) -> Result<Vec<SessionCommitMatch>> {
        let prefix = prefix.to_ascii_lowercase();
        let Some(upper) = prefix_upper_bound(&prefix) else {
            return Ok(Vec::new());
        };
        let mut stmt = self
            .conn
            .prepare_cached(&Self::session_commits_by_sha_prefix_sql())?;
        let rows = stmt
            .query_map(params![prefix, upper], |r| {
                let (commit, started_at) = Self::map_commit_join_row(r)?;
                Ok(SessionCommitMatch {
                    commit,
                    started_at,
                    title: r.get(13)?,
                    first_user_prompt: r.get(14)?,
                    segment_of: r.get(15)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Half-open BINARY ranges `[?1, ?2)`, never a `LIKE`: it folds case, so
    /// neither V0031 sha index can serve it. The trailing rowid fixes the
    /// order of commits that share a start time and a `seq`.
    fn session_commits_by_sha_prefix_sql() -> String {
        format!(
            "SELECT {}, s.title, s.first_user_prompt, s.segment_of
             FROM session_commits sc
             JOIN sessions s ON s.artifact_id = sc.artifact_id_session
             WHERE ((sc.sha >= ?1 AND sc.sha < ?2)
                    OR (sc.sha_full >= ?1 AND sc.sha_full < ?2))
               AND {}
             ORDER BY s.started_at DESC, sc.seq ASC, sc.rowid ASC",
            Self::COMMIT_JOIN_COLS,
            newest_capture_pred("sc.artifact_id_session", "sc.session_id")
        )
    }

    /// kb-code Wave 0 (W0.6) — `GET /api/sessions/commit-map`: every
    /// `session_commits` row scoped to its session's NEWEST capture (#11),
    /// optionally floored by `since` (session `started_at`), newest-first
    /// with a deterministic tiebreak, offset-paginated. Flat and cheap on
    /// purpose (no title/lance resolution) — feeds kb-code's wave-3
    /// sha→session join precomputation, which wants the whole table, not a
    /// per-row-enriched view.
    pub fn session_commits_page(
        &self,
        since: Option<i64>,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<CommitMapRow>> {
        let sql = format!(
            "SELECT {}
             FROM session_commits sc
             JOIN sessions s ON s.artifact_id = sc.artifact_id_session
             WHERE (?1 IS NULL OR s.started_at >= ?1)
               AND {}
             ORDER BY s.started_at DESC, sc.session_id ASC, sc.seq ASC
             LIMIT ?2 OFFSET ?3",
            Self::COMMIT_JOIN_COLS,
            newest_capture_pred("sc.artifact_id_session", "sc.session_id")
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![since, limit, offset], |r| {
                let (commit, started_at) = Self::map_commit_join_row(r)?;
                Ok(CommitMapRow { commit, started_at })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Replace the full decisions log for one session artifact in one
    /// transaction (delete-then-insert; the indexer reruns on every reindex).
    pub fn session_decisions_replace(
        &mut self,
        artifact_id_session: &str,
        decisions: &[SessionDecisionRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_decisions WHERE artifact_id_session = ?1",
            params![artifact_id_session],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO session_decisions
                    (artifact_id_session, session_id, seq, kind, prompt, answer)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for d in decisions {
                stmt.execute(params![
                    d.artifact_id_session,
                    d.session_id,
                    d.seq,
                    d.kind,
                    d.prompt,
                    d.answer,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The decisions log for one session, in transcript order. Newest capture
    /// only (#11).
    pub fn session_decisions_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionDecisionRow>> {
        let mut map = self.session_decisions_for_sessions(&[session_id.to_string()])?;
        Ok(map.remove(session_id).unwrap_or_default())
    }

    /// Batched form of [`Self::session_decisions_for_session`]: one `IN (...)`
    /// query + newest-capture pred (#11) per row, keyed by `session_id`.
    pub fn session_decisions_for_sessions(
        &self,
        session_ids: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<SessionDecisionRow>>> {
        if session_ids.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let placeholders = vec!["?"; session_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id_session, session_id, seq, kind, prompt, answer
             FROM session_decisions
             WHERE session_id IN ({placeholders})
               AND {}
             ORDER BY session_id ASC, seq ASC",
            // Qualified by the outer table's own name — see the identical
            // rationale on `session_research_for_sessions` above (a bare
            // `session_id` here self-correlates against the subquery's own
            // `sessions AS s2` and collapses to the globally-newest session
            // across the WHOLE table, not each row's own session).
            newest_capture_pred("artifact_id_session", "session_decisions.session_id")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(session_ids.iter()), |r| {
                Ok(SessionDecisionRow {
                    artifact_id_session: r.get(0)?,
                    session_id: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    prompt: r.get(4)?,
                    answer: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out: std::collections::HashMap<String, Vec<SessionDecisionRow>> =
            std::collections::HashMap::new();
        for row in rows {
            out.entry(row.session_id.clone()).or_default().push(row);
        }
        Ok(out)
    }

    /// Replace the full `session_files` edge set for one session artifact in
    /// a single transaction (delete-then-insert): the indexer reruns the
    /// parse on every reindex, so the latest scan wins wholesale.
    pub fn session_files_replace(
        &mut self,
        artifact_id_session: &str,
        files: &[SessionFileRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_files WHERE artifact_id_session = ?1",
            params![artifact_id_session],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO session_files
                    (artifact_id_session, session_id, path, basename, action,
                     in_corpus, target_kb, target_artifact_id, via_subagent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for f in files {
                stmt.execute(params![
                    f.artifact_id_session,
                    f.session_id,
                    f.path,
                    f.basename,
                    f.action,
                    f.in_corpus as i64,
                    f.target_kb,
                    f.target_artifact_id,
                    f.via_subagent as i64,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// MI-W1.1 (revised, review-fix) — replace the full `memory_recalls` set
    /// for one CAPTURE (`artifact_id`) in one transaction (delete-then-
    /// insert), exactly like `session_files_replace`'s
    /// `artifact_id_session` scoping. The original version of this fn
    /// deleted by `session_id` directly on the claim that "a memory-session
    /// transcript is re-parsed in full on every capture, so the newest
    /// capture's derived set is always the superset and there is never more
    /// than one capture's rows alive for a given session id at once" — that
    /// claim assumed captures for one session always arrive in monotonic
    /// order and never interleave across artifact_ids, which nothing in the
    /// codebase guarantees (invariant #11's own multi-capture note is
    /// explicit that per-session reads must scope to the newest capture,
    /// not rely on write-time ordering). Scoping the delete+insert to THIS
    /// capture's own `artifact_id` means an out-of-order or concurrent
    /// capture can never delete a DIFFERENT capture's rows out from under
    /// it; every multi-row READ (`memory_recalls_for_session`,
    /// `memory_recalls_counts_for_ids`, the weekly and recalled-by
    /// siblings) still filters capture rows to the newest capture via
    /// `newest_capture_pred` at query time, and ORs in live-serve rows
    /// (`artifact_id` LIKE 'served-%') beside that filter. Those rows are
    /// not a capture, so the newest predicate alone would hide them. The
    /// capture's rows retire the serve rows they duplicate (M7, see the
    /// loop below), so an injection that was both served and captured
    /// counts once.
    pub fn memory_recalls_replace(
        &mut self,
        artifact_id: &str,
        rows: &[MemoryRecallRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM memory_recalls WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO memory_recalls
                    (memory_kb, memory_id, session_id, turn_id, recalled_at, artifact_id, used, pos)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            // M7 — one recall injection must be ONE ledger row. The live
            // serve (`memory_recalls_append`) and the Stop-hook capture of
            // the same injection both write a row, and every reader ORs
            // capture rows with `served-%` rows, so the census counted the
            // same injection twice. The capture is the authoritative record
            // (it carries `turn_id`/`used`), so it retires the serve rows it
            // covers, in the same transaction: same session, same memory,
            // same pos (a pre-MR1 capture row has no pos and matches on
            // memory alone) and a serve time within `SERVE_CAPTURE_SLACK_SECS`
            // of the capture row's turn ts (a capture row without a ts
            // matches on identity alone). V0045/seg1 — a live serve carries
            // the harness's RAW session id while a segmented session's
            // later turns are captured under part ids, so a part's capture
            // also retires the serves stamped with its chain's raw id.
            let mut retire = tx.prepare_cached(
                "DELETE FROM memory_recalls
                 WHERE artifact_id LIKE 'served-%'
                   AND (session_id = ?1
                        OR session_id IN (SELECT segment_of FROM sessions
                                           WHERE session_id = ?1
                                             AND segment_of IS NOT NULL))
                   AND memory_kb = ?6 AND memory_id = ?2
                   AND (?3 IS NULL OR pos = ?3)
                   AND (?4 IS NULL OR recalled_at IS NULL
                        OR ABS(recalled_at - ?4) <= ?5)",
            )?;
            for r in rows {
                retire.execute(params![
                    r.session_id,
                    r.memory_id,
                    r.pos,
                    r.recalled_at,
                    SERVE_CAPTURE_SLACK_SECS,
                    r.memory_kb,
                ])?;
                stmt.execute(params![
                    r.memory_kb,
                    r.memory_id,
                    r.session_id,
                    r.turn_id,
                    r.recalled_at,
                    r.artifact_id,
                    r.used as i64,
                    r.pos,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Append one `memory_recalls` row per live serve. INSERT only — this
    /// does not delete, and it does not call [`Self::memory_recalls_replace`].
    ///
    /// A live serve has no capture id, and `artifact_id` is `NOT NULL`
    /// (V0035; V0042 does not relax it). Each row is stamped
    /// `served-{session_id}-{served_at}-{pos}`, so a later capture replace
    /// or unlink (`DELETE WHERE artifact_id = <capture id>`) cannot remove
    /// it. `served_at` is stored as `recalled_at`. `turn_id` is NULL (the
    /// column allows it). `used` is 0. `title` and `injected_chars` are the
    /// V0042 columns; capture rows leave them NULL.
    ///
    /// These rows are not a `sessions` capture. Readers that are about a
    /// session's recalls OR in rows whose `artifact_id` starts with
    /// `served-` beside `newest_capture_pred`, so a serve is visible before
    /// (and after) the Stop-hook capture. Age them out with
    /// [`Self::memory_recalls_prune_served`]; capture replace and unlink
    /// cannot see this `artifact_id`.
    pub fn memory_recalls_append(
        &mut self,
        session_id: &str,
        rows: &[ServedRecallRow],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO memory_recalls
                    (memory_kb, memory_id, session_id, turn_id, recalled_at,
                     artifact_id, used, pos, title, injected_chars)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for r in rows {
                let artifact_id = format!("served-{session_id}-{}-{}", r.served_at, r.pos);
                let turn_id: Option<&str> = None;
                stmt.execute(params![
                    r.memory_kb,
                    r.memory_id,
                    session_id,
                    turn_id,
                    r.served_at,
                    artifact_id,
                    0_i64,
                    i64::from(r.pos),
                    r.title,
                    i64::from(r.injected_chars),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete live-serve rows (`artifact_id` starts with `served-`) whose
    /// `recalled_at` is strictly older than `cutoff_unix`. Capture rows are
    /// not matched. A NULL `recalled_at` is not older than any cutoff and
    /// is kept. Returns the number of rows deleted.
    ///
    /// [`Self::retention_prune`] calls this with the history window's
    /// cutoff when that window is set, and adds the returned count.
    /// [`Self::sessions_delete`] deletes by capture `artifact_id`, which
    /// never equals a serve id.
    pub fn memory_recalls_prune_served(&mut self, cutoff_unix: i64) -> Result<usize> {
        let sql = format!(
            "DELETE FROM memory_recalls WHERE {} AND recalled_at < ?1",
            served_artifact_pred("artifact_id"),
        );
        let n = self.conn.execute(&sql, params![cutoff_unix])?;
        Ok(n)
    }

    /// MI-W1.1 (revised) — every recalled hit for one session id. Capture
    /// rows stay scoped to its NEWEST capture (#11 — a stale capture's
    /// rows can coexist until that capture is unlinked). Live-serve rows
    /// for this `session_id` (`artifact_id` starts with `served-`) are
    /// included beside that filter; they are not a capture, so the newest
    /// predicate alone would hide them. Ordered by `recalled_at` (nulls
    /// last), then insertion order.
    pub fn memory_recalls_for_session(&self, session_id: &str) -> Result<Vec<MemoryRecallRow>> {
        let sql = format!(
            "SELECT memory_kb, memory_id, session_id, turn_id, recalled_at, artifact_id, used, pos
             FROM memory_recalls
             WHERE ({} OR (session_id = ?1 AND {}))
             ORDER BY (recalled_at IS NULL) ASC, recalled_at ASC, rowid ASC",
            newest_capture_pred("artifact_id", "?1"),
            served_uncovered_pred("memory_recalls"),
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![session_id], Self::memory_recall_row_from_query)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// SG-Q3 — the distinct `(memory_kb, memory_id)` pairs already served to
    /// ONE logical session (`COALESCE(segment_of, session_id) = logical_sid`)
    /// at or after `since_unix`.
    ///
    /// A NULL `recalled_at` only occurs on CAPTURE rows (the enclosing Turn
    /// carried no `ts`; V0035); live-serve rows always carry `served_at`.
    /// With `since_unix <= 0` every row counts, NULL included (unchanged).
    /// With `since_unix > 0` a NULL row is judged by its owning capture's
    /// `sessions.ended_at` (joined on `artifact_id`), and when no such
    /// session row exists it is treated as BEFORE the cutoff (not served),
    /// so a /compact or /clear reset is never defeated by timestamp-less
    /// rows. `ended_at` can overestimate a turn's time (it is the capture's
    /// last activity), so a capture spanning the cutoff keeps its NULL rows
    /// as served. (A capture row with no sessions row never matches the
    /// newest-capture predicate at all.)
    ///
    /// Two row classes, each through the EXISTING predicates (no re-derived
    /// coverage rule): capture rows of the newest capture of any session in
    /// the chain ([`newest_capture_pred`]), and live-serve rows stamped with
    /// the chain's raw id that [`served_uncovered_pred`] keeps visible.
    /// Surfaced-never-scored (#10): the caller uses this only as an
    /// exclusion set, after scoring.
    pub fn memory_recalls_served_to_session(
        &self,
        logical_sid: &str,
        since_unix: i64,
    ) -> Result<Vec<(String, String)>> {
        let chain = "SELECT sg.session_id FROM sessions sg \
                     WHERE sg.is_newest = 1 \
                       AND (sg.session_id = ?1 OR sg.segment_of = ?1)";
        let sql = format!(
            "SELECT DISTINCT memory_kb, memory_id FROM memory_recalls \
             WHERE (?2 <= 0 \
                    OR COALESCE(recalled_at, \
                         (SELECT sx.ended_at FROM sessions sx \
                          WHERE sx.artifact_id = memory_recalls.artifact_id \
                          LIMIT 1)) >= ?2) \
               AND ( (artifact_id NOT LIKE 'served-%' \
                      AND session_id IN ({chain}) AND {cap}) \
                  OR (session_id IN (SELECT ?1 UNION \
                                     SELECT sp.session_id FROM sessions sp \
                                     WHERE sp.segment_of = ?1) \
                      AND {served}) ) \
             ORDER BY memory_kb, memory_id",
            cap = newest_capture_pred("artifact_id", "memory_recalls.session_id"),
            served = served_uncovered_pred("memory_recalls"),
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![logical_sid, since_unix], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Shared row-mapper for the 8-column `memory_recalls` SELECT shape
    /// `memory_recalls_for_session` uses (same `used` INTEGER→bool
    /// convention as `via_subagent`/`truncated` elsewhere in this file).
    fn memory_recall_row_from_query(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecallRow> {
        Ok(MemoryRecallRow {
            memory_kb: r.get(0)?,
            memory_id: r.get(1)?,
            session_id: r.get(2)?,
            turn_id: r.get(3)?,
            recalled_at: r.get(4)?,
            artifact_id: r.get(5)?,
            used: r.get::<_, i64>(6)? != 0,
            pos: r.get::<_, Option<i64>>(7)?.map(i64_as_u32_sat),
        })
    }

    /// MI-W1.2/W1.3 (revised, review-fix) — aggregate recall stats for a
    /// batch of memory ids within THIS kb's `memory_recalls` table (most kbs
    /// have none — only a kb that captures `memory-session` transcripts
    /// populates it). A caller wanting the true corpus-wide count fans out
    /// across every kb (invariant #28) and sums `count` / takes the max
    /// `last_recalled_at` per memory id across the per-kb partials.
    /// `memory_kb` narrows to hits recalled FROM that one memory corpus —
    /// the census route's `?kb=` scope; pass `None` to count a recall
    /// regardless of which corpus it named (defensive against a
    /// stale/mismatched `memory_kb` string in the ledger).
    ///
    /// Scoped to each matching row's OWN session's newest capture via the
    /// CORRELATED form of `newest_capture_pred` (same shape as
    /// `session_research_by_job` — this scans across MANY different
    /// recalling sessions, not one known `session_id`, so the predicate must
    /// re-resolve "newest" per row rather than once for a single bound id).
    /// Without this a memory recalled by a session that has since been
    /// re-captured (Stop-hook fires again, new `artifact_id`, stale rows
    /// left behind until THAT capture is unlinked — see
    /// `memory_recalls_replace`) would double-count: both the stale and the
    /// live capture's rows would otherwise satisfy `memory_id IN (...)`.
    /// Live-serve rows (`artifact_id` LIKE 'served-%') are OR'd in beside
    /// that filter so a hit recorded at serve time counts; the newest
    /// predicate on capture rows is unchanged.
    ///
    /// `until_unix` leaves out recalls after that instant, so a list ordered
    /// by them keeps its order while it is read page by page. An undated
    /// recall always counts.
    pub fn memory_recalls_counts_for_ids(
        &self,
        memory_kb: Option<&str>,
        memory_ids: &[String],
        until_unix: Option<i64>,
    ) -> Result<Vec<MemoryRecallCount>> {
        if memory_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; memory_ids.len()].join(",");
        let checked_since =
            chrono::Utc::now().timestamp() - crate::triage::NEVER_USED_WINDOW_DAYS * 86_400;
        let sql = format!(
            "SELECT memory_id, COUNT(*), MAX(recalled_at), SUM(used),
                    SUM(NOT ({}) AND COALESCE(recalled_at, 0) >= {checked_since})
             FROM memory_recalls
             WHERE memory_id IN ({placeholders})
               AND ({} OR {}){}{}
             GROUP BY memory_id",
            served_artifact_pred("artifact_id"),
            // The correlation target MUST be qualified by the outer table's
            // own name (`memory_recalls.session_id`), never a bare
            // `session_id` — the subquery's own `sessions AS s2` range var
            // ALSO has a `session_id` column, and SQLite's (standard SQL)
            // name resolution binds an unqualified reference to the
            // INNERMOST matching scope silently, no ambiguity error. A bare
            // `session_id` here would self-correlate against `s2` and
            // degenerate into "pick whichever session in the ENTIRE
            // `sessions` table has the globally largest started_at", not
            // "this row's own session's newest capture" — verified via a
            // failing unit test before this fix (a two-different-sessions
            // scenario collapsed to a single row).
            newest_capture_pred("artifact_id", "memory_recalls.session_id"),
            served_uncovered_pred("memory_recalls"),
            if memory_kb.is_some() {
                " AND memory_kb = ?"
            } else {
                ""
            },
            if until_unix.is_some() {
                " AND (recalled_at IS NULL OR recalled_at <= ?)"
            } else {
                ""
            }
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut binds: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(memory_ids.len() + 2);
        for id in memory_ids {
            binds.push(id);
        }
        // Push a reference to the PARAMETER itself (not a copied local) so
        // the borrow outlives `query_map` below — `Option<&str>: ToSql`
        // (rusqlite's blanket `Option<T: ToSql>` impl) serialises `Some` as
        // the value; the `is_some()` guard keeps the bind COUNT matching
        // the conditional `AND memory_kb = ?` clause in `sql` above. Same for
        // `until_unix`, whose clause comes last.
        if memory_kb.is_some() {
            binds.push(&memory_kb);
        }
        if until_unix.is_some() {
            binds.push(&until_unix);
        }
        let rows = stmt
            .query_map(binds.as_slice(), |r| {
                Ok(MemoryRecallCount {
                    memory_id: r.get(0)?,
                    count: i64_as_u32_sat(r.get(1)?),
                    last_recalled_at: r.get(2)?,
                    used_count: i64_as_u32_sat(r.get(3)?),
                    checked_recent_count: i64_as_u32_sat(r.get(4)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// MI-W4.2a — a coarse per-week injection HISTOGRAM (NOT a full
    /// per-event timeline — the design brief's own fallback for when
    /// per-injection timestamps aren't practical to expose in full:
    /// "add a server-side aggregate rather than faking it") for the
    /// `/memory` row's injection sparkline. Buckets by `(now_unix -
    /// recalled_at) / 1 week`, clamped in SQL (via `MIN(...,
    /// MEMORY_RECALL_WEEKLY_BUCKETS-1)`) so a row from years ago collapses
    /// into the LAST bucket ("N+ weeks ago") rather than growing the result
    /// set — the histogram width is fixed regardless of how far back the
    /// ledger goes. A `recalled_at IS NULL` row (the Turn's own timestamp
    /// didn't parse — see `derive_memory_recalls`) lands in bucket 0 rather
    /// than being dropped: the injection still happened, "sometime very
    /// recently" is a safer default than silently uncounting it. Same
    /// newest-capture scoping (plus live-serve rows, same OR as
    /// `memory_recalls_counts_for_ids`) and optional `memory_kb` filter
    /// (this is its per-week sibling); a
    /// caller wanting the true corpus-wide histogram fans out across every
    /// kb and sums same-bucket counts (invariant #28), exactly like that
    /// function's own doc comment describes for its aggregate.
    pub fn memory_recalls_weekly_for_ids(
        &self,
        memory_kb: Option<&str>,
        memory_ids: &[String],
        now_unix: i64,
    ) -> Result<Vec<MemoryRecallWeeklyRow>> {
        if memory_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; memory_ids.len()].join(",");
        let sql = format!(
            "SELECT memory_id,
                    MIN(MAX(CAST((?  - COALESCE(recalled_at, ?)) / 604800 AS INTEGER), 0), {max_bucket}) AS wk,
                    COUNT(*)
             FROM memory_recalls
             WHERE memory_id IN ({placeholders})
               AND ({} OR {}){}
             GROUP BY memory_id, wk",
            newest_capture_pred("artifact_id", "memory_recalls.session_id"),
            served_uncovered_pred("memory_recalls"),
            if memory_kb.is_some() {
                " AND memory_kb = ?"
            } else {
                ""
            },
            max_bucket = MEMORY_RECALL_WEEKLY_BUCKETS - 1,
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut binds: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(memory_ids.len() + 3);
        // The two `?` in the bucket expression bind to the SAME `now_unix`
        // value (once for the subtraction, once as the `COALESCE` fallback
        // for a null `recalled_at` — which then makes the subtraction
        // collapse to exactly `0`, landing that row in bucket 0).
        binds.push(&now_unix);
        binds.push(&now_unix);
        for id in memory_ids {
            binds.push(id);
        }
        if memory_kb.is_some() {
            binds.push(&memory_kb);
        }
        let rows = stmt
            .query_map(binds.as_slice(), |r| {
                Ok(MemoryRecallWeeklyRow {
                    memory_id: r.get(0)?,
                    weeks_ago: r.get(1)?,
                    count: i64_as_u32_sat(r.get(2)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// CT-B2 — the memory-side reverse of `memory_recalls_for_session`:
    /// every session that recalled ONE memory (`memory_kb`/`memory_id`),
    /// newest-`recalled_at`-first, each row enriched with its recalling
    /// session's own `title`/`first_user_prompt` (co-located in this kb's
    /// sqlite — the same zero-round-trip join `session_commits_by_sha_prefix`
    /// uses, so the caller needs no second lookup to build a display name).
    ///
    /// Scoped to each row's OWN session's newest capture via the
    /// CORRELATED form of `newest_capture_pred` (same shape/reasoning as
    /// `memory_recalls_counts_for_ids` — this scans across MANY different
    /// recalling sessions, not one bound `session_id`, so the predicate must
    /// re-resolve "newest" per row rather than once for a single session).
    /// The correlation target is qualified `mr.session_id` for the exact
    /// reason documented on `memory_recalls_counts_for_ids`: the subquery's
    /// own `sessions AS s2` range var also has a `session_id` column, so an
    /// unqualified reference would silently self-correlate. Capture rows
    /// join `sessions` on `mr.artifact_id` (pinned to the newest capture by
    /// the predicate below). Live-serve rows are not a capture id, so the
    /// join follows the session's newest capture for title/prompt and is a
    /// LEFT JOIN: a serve with no capture yet still counts, with NULL
    /// display fields and `started_at` falling back to `recalled_at`.
    ///
    /// `limit` caps the result set (the route enforces its own cross-kb
    /// total cap on top of this per-kb one).
    pub fn memory_recalls_for_memory(
        &self,
        memory_kb: &str,
        memory_id: &str,
        limit: u32,
    ) -> Result<Vec<MemoryRecalledByRow>> {
        let served = served_artifact_pred("mr.artifact_id");
        let uncovered = served_uncovered_pred("mr");
        let sql = format!(
            "SELECT mr.session_id, mr.turn_id, mr.recalled_at, s.title, s.first_user_prompt,
                    COALESCE(s.started_at, mr.recalled_at, 0), mr.used, mr.pos, s.segment_of
             FROM memory_recalls mr
             LEFT JOIN sessions s ON s.artifact_id = (
                 CASE WHEN {served} THEN (
                     SELECT artifact_id FROM sessions s3
                     WHERE s3.session_id = mr.session_id AND s3.is_newest = 1
                     LIMIT 1
                 ) ELSE mr.artifact_id END
             )
             WHERE mr.memory_kb = ?1 AND mr.memory_id = ?2
               AND ({} OR {uncovered})
             ORDER BY (mr.recalled_at IS NULL) ASC, mr.recalled_at DESC, mr.rowid ASC
             LIMIT ?3",
            newest_capture_pred("mr.artifact_id", "mr.session_id"),
            served = served,
            uncovered = uncovered,
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![memory_kb, memory_id, limit], |r| {
                Ok(MemoryRecalledByRow {
                    session_id: r.get(0)?,
                    turn_id: r.get(1)?,
                    recalled_at: r.get(2)?,
                    title: r.get(3)?,
                    first_user_prompt: r.get(4)?,
                    started_at: r.get(5)?,
                    used: r.get::<_, i64>(6)? != 0,
                    pos: r.get::<_, Option<i64>>(7)?.map(i64_as_u32_sat),
                    segment_of: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// CT-F1 — replace THIS CAPTURE's `memory_commits` claims (V0038) in one
    /// transaction. Two halves, and the asymmetry is deliberate:
    ///
    /// - the DELETE is scoped to this capture's own `artifact_id` (the same
    ///   per-capture scoping `memory_recalls_replace` settled on, so an
    ///   out-of-order capture can never drop a sibling capture's rows), and
    /// - the INSERT is `OR REPLACE`, because the PK is the FACT
    ///   `(memory_id, sha_full)`, not the capture. Re-capturing the same
    ///   session simply rewrites the same row with the newer capture's
    ///   provenance, so the multi-capture fan-out (#11) can never
    ///   double-count here and every READ is free of `newest_capture_pred`
    ///   — duplicates are structurally impossible rather than filtered out.
    ///
    /// The one behaviour that follows from that: a row a PREVIOUS capture
    /// wrote and this one no longer derives survives under the older
    /// capture's `artifact_id` until that capture is unlinked. That is the
    /// honest outcome — the commit trailer really did exist in git history;
    /// git's history is the record, not this capture's re-reading of it.
    pub fn memory_commits_replace(
        &mut self,
        artifact_id: &str,
        rows: &[MemoryCommitRow],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM memory_commits WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO memory_commits
                    (memory_id, sha_full, sha, subject, repo_root,
                     session_id, artifact_id, recorded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for r in rows {
                stmt.execute(params![
                    r.memory_id,
                    r.sha_full,
                    r.sha,
                    r.subject,
                    r.repo_root,
                    r.session_id,
                    r.artifact_id,
                    r.recorded_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// CT-F1 — every commit that CITED one memory, newest-`recorded_at`
    /// first, within THIS kb's `memory_commits` table. The memory-side
    /// sibling of [`Self::memory_recalls_for_memory`] and, like it, fanned
    /// out across every kb by its route (invariant #28): the rows live with
    /// the RECORDING session's corpus, which is typically the sessions kb,
    /// not the memory's own.
    ///
    /// Deliberately NOT scoped by `newest_capture_pred` — see
    /// [`Self::memory_commits_replace`]: the `(memory_id, sha_full)` PK
    /// already collapses the multi-capture fan-out, so the predicate would
    /// only ever drop a row whose capture is stale but whose FACT (this
    /// commit cites this memory) is not.
    ///
    /// There is no `memory_kb` filter because the trailer grammar carries no
    /// kb (`Kb-Memory: <hex12>`); the caller is already scoped to one `{kb}`
    /// and the result is labelled a citation, never a proof.
    pub fn memory_commits_for_memory(
        &self,
        memory_id: &str,
        limit: u32,
    ) -> Result<Vec<MemoryCommitRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT memory_id, sha_full, sha, subject, repo_root,
                    session_id, artifact_id, recorded_at
             FROM memory_commits
             WHERE memory_id = ?1
             ORDER BY recorded_at DESC, sha_full ASC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![memory_id, limit], |r| {
                Ok(MemoryCommitRow {
                    memory_id: r.get(0)?,
                    sha_full: r.get(1)?,
                    sha: r.get(2)?,
                    subject: r.get(3)?,
                    repo_root: r.get(4)?,
                    session_id: r.get(5)?,
                    artifact_id: r.get(6)?,
                    recorded_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every file one session touched, ordered edits-before-reads then by
    /// basename, for the per-session file manifest (`GET /sessions/{sid}/files`).
    /// Newest capture only (#11): a multi-capture session would otherwise list
    /// each file once per capture (the "repeated edited/created" inflation).
    pub fn session_files_for_session(&self, session_id: &str) -> Result<Vec<SessionFileRow>> {
        let sql = format!(
            "SELECT artifact_id_session, session_id, path, basename, action,
                    in_corpus, target_kb, target_artifact_id, via_subagent
             FROM session_files
             WHERE {}
             ORDER BY (action = 'read') ASC, basename ASC, path ASC",
            newest_capture_pred("artifact_id_session", "?1")
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![session_id], Self::map_session_file)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every session edge pointing at one artifact, for the reverse
    /// "sessions that touched this file" lookup (A7). Filters to in-corpus
    /// rows resolved to this `target_artifact_id` in `target_kb`: an id is a
    /// hash of the source-relative path, so `README.md` has the same one in
    /// every corpus. Newest capture only (#11) — multi-capture re-records the
    /// same edges, so without the pred a reverse lookup returns each touch
    /// once per Stop.
    pub fn session_files_for_artifact(
        &self,
        target_kb: &str,
        target_artifact_id: &str,
    ) -> Result<Vec<SessionFileRow>> {
        let mut stmt = self
            .conn
            .prepare_cached(&Self::session_files_for_artifact_sql())?;
        let rows = stmt
            .query_map(
                params![target_artifact_id, target_kb],
                Self::map_session_file,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// `in_corpus = 1` must stay a literal term: it is what lets SQLite use
    /// the partial `idx_session_files_target_artifact`. The `+` keeps
    /// `target_kb` a filter on the few rows that index finds.
    fn session_files_for_artifact_sql() -> String {
        format!(
            "SELECT artifact_id_session, session_id, path, basename, action,
                    in_corpus, target_kb, target_artifact_id, via_subagent
             FROM session_files
             WHERE target_artifact_id = ?1 AND in_corpus = 1
               AND +target_kb = ?2
               AND {}",
            // Qualified by the outer table's own name — see the identical
            // rationale on `session_research_for_sessions` above. This scan
            // is a reverse lookup across every session that ever touched
            // `target_artifact_id`, so it can legitimately span MANY
            // different session_ids at once — exactly the trigger condition
            // for the bare-`session_id` self-correlation bug.
            newest_capture_pred("artifact_id_session", "session_files.session_id")
        )
    }

    /// The distinct corpus files of `target_kb` that each of these sessions
    /// wrote or edited, as `(logical session id, target_artifact_id)`: the
    /// parts of a segmented session count as one, under its first part's id.
    /// `session_ids` are logical ids. Newest captures only (#11).
    pub fn session_files_changed_in_kb(
        &self,
        target_kb: &str,
        session_ids: &[String],
    ) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        for ids in session_ids.chunks(400) {
            let marks = vec!["?"; ids.len()].join(",");
            // Two arms, so that each seeks its own index; `+` keeps it that way.
            let arm = |who: &str| {
                format!(
                    "SELECT COALESCE(s.segment_of, s.session_id), f.target_artifact_id
                     FROM sessions s
                     JOIN session_files f ON f.artifact_id_session = s.artifact_id
                     WHERE s.is_newest = 1 AND {who} IN ({marks})
                       AND f.in_corpus = 1 AND +f.target_kb = ?
                       AND f.target_artifact_id IS NOT NULL
                       AND f.action IN ('write', 'edit')"
                )
            };
            let sql = format!(
                "{} AND s.segment_of IS NULL UNION {} ORDER BY 1, 2",
                arm("s.session_id"),
                arm("s.segment_of")
            );
            let kb = [target_kb.to_string()];
            let binds = ids.iter().chain(&kb).chain(ids).chain(&kb);
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(binds), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// One page of stored touches for the relink pass, in primary-key order
    /// from just after `after`. Every capture is included, not only the newest:
    /// a delete can make an older one the newest again.
    pub fn session_files_page(
        &self,
        after: Option<&SessionFileKey>,
        limit: u32,
    ) -> Result<Vec<StoredFileLink>> {
        let first = SessionFileKey::default();
        let after = after.unwrap_or(&first);
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.artifact_id_session, f.path, f.action, s.cwd,
                    f.in_corpus, f.target_kb, f.target_artifact_id
             FROM (SELECT * FROM session_files
                   WHERE (artifact_id_session, path, action) > (?1, ?2, ?3)
                   ORDER BY artifact_id_session, path, action LIMIT ?4) f
             LEFT JOIN sessions s ON s.artifact_id = f.artifact_id_session
             ORDER BY f.artifact_id_session, f.path, f.action",
        )?;
        let rows = stmt
            .query_map(
                params![after.artifact_id_session, after.path, after.action, limit],
                |r| {
                    Ok(StoredFileLink {
                        key: SessionFileKey {
                            artifact_id_session: r.get(0)?,
                            path: r.get(1)?,
                            action: r.get(2)?,
                        },
                        cwd: r.get(3)?,
                        link: FileLink {
                            in_corpus: r.get::<_, i64>(4)? != 0,
                            target_kb: r.get(5)?,
                            target_artifact_id: r.get(6)?,
                        },
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Store recomputed links, one transaction per call; returns how many rows
    /// changed. A row is named by its full primary key and its session's cwd,
    /// the two things its link was computed from: a capture may have replaced
    /// the rows since the page was read, and then this writes nothing. `path`
    /// is never touched.
    pub fn session_files_relink(&mut self, rows: &[StoredFileLink]) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let mut changed = 0u64;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE session_files
                 SET in_corpus = ?4, target_kb = ?5, target_artifact_id = ?6
                 WHERE artifact_id_session = ?1 AND path = ?2 AND action = ?3
                   AND (in_corpus IS NOT ?4 OR target_kb IS NOT ?5
                        OR target_artifact_id IS NOT ?6)
                   AND NOT EXISTS (SELECT 1 FROM sessions s
                                   WHERE s.artifact_id = ?1 AND s.cwd IS NOT ?7)",
            )?;
            for r in rows {
                changed += stmt.execute(params![
                    r.key.artifact_id_session,
                    r.key.path,
                    r.key.action,
                    r.link.in_corpus as i64,
                    r.link.target_kb,
                    r.link.target_artifact_id,
                    r.cwd,
                ])? as u64;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// R2 (`kb why`) — every session edge whose file BASENAME matches. The
    /// robust key for "which sessions touched this file": most touched files
    /// are NOT kb artifacts (they're code), and the verbatim-stored `path`
    /// may be absolute while the caller has a source-relative one (or vice
    /// versa), so basename is the stable join. The route refines each row to
    /// Exact vs Fuzzy by aligning the full paths (TouchesConfidence).
    /// Newest capture only (#11) — same multi-capture inflation as the
    /// reverse-artifact lookup.
    pub fn session_files_for_basename(&self, basename: &str) -> Result<Vec<SessionFileRow>> {
        let sql = format!(
            "SELECT artifact_id_session, session_id, path, basename, action,
                    in_corpus, target_kb, target_artifact_id, via_subagent
             FROM session_files
             WHERE basename = ?1
               AND {}",
            // Qualified by the outer table's own name — see the identical
            // rationale on `session_research_for_sessions` above. This scan
            // is a reverse lookup across every session that ever touched a
            // file with this basename, so it can legitimately span MANY
            // different session_ids at once — exactly the trigger condition
            // for the bare-`session_id` self-correlation bug.
            newest_capture_pred("artifact_id_session", "session_files.session_id")
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![basename], Self::map_session_file)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// R2 (`kb why`) — batched session-metadata lookup for a SET of session
    /// ids: one `IN (...)` query instead of a per-session fan-out, bounding
    /// the WHY assembler's cost on a hot file. Returns the newest row per
    /// session id (same tie-break as `sessions_get`).
    pub fn sessions_get_many(&self, session_ids: &[String]) -> Result<Vec<SessionRow>> {
        if session_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; session_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id, session_id, started_at, ended_at,
                    message_count, first_user_prompt, source_relative,
                    title, cwd, git_branch, files_read_count, files_edited_count,
                    token_total, tool_calls, model, error_count,
                    subagent_count, subagent_tokens, subagent_tool_calls,
                    subagent_files_edited, subagent_launched_unstatted,
                    project_key, repo_root, harness, cc_version,
                    last_assistant_text, all_cwds, commit_count, user_turns,
                    active_secs, substance, segment_of, segment_idx, evidence_json,
                    parent_session_id, root_session_id, project_slug,
                    continued_from_harness, continued_from_session_id
             FROM sessions
             WHERE session_id IN ({placeholders})
             ORDER BY started_at DESC, artifact_id ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(session_ids.iter()),
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        // Keep the first (newest) row per session id — handles multi-capture.
        let mut seen = std::collections::BTreeSet::new();
        Ok(rows
            .into_iter()
            .filter(|r| seen.insert(r.session_id.clone()))
            .collect())
    }

    /// #11/recollect-R3 — resolve lance artifact ids to their sqlite session
    /// rows. `artifact_id` is the `sessions` table's PRIMARY KEY (the
    /// `ON CONFLICT(artifact_id)` in `sessions_upsert`), so this is a direct
    /// `IN (...)` lookup — no tie-break needed, unlike `sessions_get_many`'s
    /// session_id join (one artifact_id names exactly one capture). Callers
    /// join on `.session_id`, the JSONL-recovered CANONICAL id — never the
    /// lance `kb_session` meta value, which is a dirty capture-hook hint
    /// (trailing dash / truncation) and must not be used as a join key.
    pub fn sessions_get_by_artifact_ids(&self, artifact_ids: &[String]) -> Result<Vec<SessionRow>> {
        if artifact_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; artifact_ids.len()].join(",");
        let sql = format!(
            "SELECT artifact_id, session_id, started_at, ended_at,
                    message_count, first_user_prompt, source_relative,
                    title, cwd, git_branch, files_read_count, files_edited_count,
                    token_total, tool_calls, model, error_count,
                    subagent_count, subagent_tokens, subagent_tool_calls,
                    subagent_files_edited, subagent_launched_unstatted,
                    project_key, repo_root, harness, cc_version,
                    last_assistant_text, all_cwds, commit_count, user_turns,
                    active_secs, substance, segment_of, segment_idx, evidence_json,
                    parent_session_id, root_session_id, project_slug,
                    continued_from_harness, continued_from_session_id
             FROM sessions
             WHERE artifact_id IN ({placeholders})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(artifact_ids.iter()),
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    fn map_session_file(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionFileRow> {
        Ok(SessionFileRow {
            artifact_id_session: r.get(0)?,
            session_id: r.get(1)?,
            path: r.get(2)?,
            basename: r.get(3)?,
            action: r.get(4)?,
            in_corpus: r.get::<_, i64>(5)? != 0,
            target_kb: r.get(6)?,
            target_artifact_id: r.get(7)?,
            via_subagent: r.get::<_, i64>(8)? != 0,
        })
    }

    /// List enrichment rows newest-first under the
    /// `(started_at DESC, artifact_id ASC)` order. `limit` caps the
    /// result; callers asking for "everything" pass `u32::MAX`.
    ///
    /// T5/X1 — keyset pagination. The cursor is the FULL sort key of the
    /// last surfaced row (`before` = its `started_at`, `before_id` = its
    /// `artifact_id`), so a page boundary that lands inside a same-
    /// `started_at` group (common when many sessions share a unix second,
    /// or across the cross-kb merge) neither drops nor duplicates rows:
    /// the next page is `started_at < before OR (started_at = before AND
    /// artifact_id > before_id)`. A bare `before` without `before_id`
    /// (legacy clients) degrades to the old strict `started_at < before`.
    /// `before = None` is page 1 (no upper bound).
    /// W3.A — `project`/`substance` are threaded in SQL WHERE (before LIMIT),
    /// exactly like `folder`/`q` above — adversary S-S1(b): a route-side
    /// post-filter here would desync the keyset cursor (a page could drop or
    /// duplicate rows depending on how many matches land on each side of the
    /// filtered-out boundary). `project` is `None`/empty for "no filter";
    /// `substance` is a csv-parsed set — empty means "no filter" (every
    /// session shown, including `NULL` — un-backfilled rows are NEVER
    /// hidden). A `NULL substance` row always passes a non-empty filter too
    /// (S1/R4: treat `NULL` as `"substantive"`).
    // W3.A pushed this to 7 params (8 incl. `&self`) — one over clippy's
    // threshold. Every param is a distinct, independently-optional filter
    // axis (cursor pair, folder, q, project, substance); a synthetic
    // `SessionsListFilter` bag would just move the sprawl into a type no
    // other caller needs — an allow is the more honest signal here (the
    // kb-server boot path takes the same call on an 8-input fn, see its
    // "Eight inputs" comment).
    #[allow(clippy::too_many_arguments)]
    pub fn sessions_list_with(
        &self,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<&str>,
        q: Option<&str>,
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
        harness: &[String],
        collapse_logical: bool,
        // A3 — `tree=collapsed` (the `GET /api/sessions` default): keep
        // only rows with no tree root (`root_session_id IS NULL`), so
        // subagent children hide and trees read as their roots. A pure
        // WHERE term with no bind params — like `collapse_logical` —
        // so the keyset cursor stays coherent. `false` (every caller of
        // the `sessions_list` wrapper, funnels, digests) means flat: no
        // hidden row changes their byte output.
        tree_collapsed: bool,
    ) -> Result<Vec<SessionRow>> {
        self.sessions_list_of(
            None,
            limit,
            before,
            before_id,
            folder,
            q,
            &[],
            project,
            substance,
            harness,
            collapse_logical,
            tree_collapsed,
        )
    }

    /// [`Self::sessions_list_with`] over only the sessions `only` names, by raw
    /// session id: a row stays when the conversation it is a part of, or its tree
    /// root, is one of them. It filters; the order is that of the whole list. An
    /// empty slice lists nothing, `None` is no such filter. `named`: the sessions
    /// that `q` finds by a name kb keeps outside this table (all parts of each).
    #[allow(clippy::too_many_arguments)]
    pub fn sessions_list_of(
        &self,
        only: Option<&[String]>,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<&str>,
        q: Option<&str>,
        named: &[String],
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
        harness: &[String],
        collapse_logical: bool,
        tree_collapsed: bool,
    ) -> Result<Vec<SessionRow>> {
        let (sql, binds) = Self::sessions_list_sql(
            only,
            limit,
            before,
            before_id,
            folder,
            q,
            named,
            project,
            substance,
            harness,
            collapse_logical,
            tree_collapsed,
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The statement and its binds, in placeholder order, for
    /// [`Self::sessions_list_with`]. The unfiltered forms (tree, flat, and
    /// both with a cursor) walk `idx_sessions_newest_started` in order.
    #[allow(clippy::too_many_arguments)]
    fn sessions_list_sql(
        only: Option<&[String]>,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<&str>,
        q: Option<&str>,
        named: &[String],
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
        harness: &[String],
        collapse_logical: bool,
        tree_collapsed: bool,
    ) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        // Build the WHERE dynamically: the optional keyset cursor and the
        // optional folder (A1) filter are ANDed; placeholder indices are
        // assigned in bind order so the two stay in lockstep. The folder
        // filter must be IN the SQL (before LIMIT) so keyset pagination
        // within a folder neither drops nor duplicates rows.
        let mut conds: Vec<String> = Vec::new();
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        // #11 — collapse multi-capture: a long session is captured at every
        // Stop, so one `session_id` accrues many `sessions` rows (one per
        // capture). Keep only the NEWEST capture per session_id — the same row
        // `sessions_get`/`sessions_get_many` return — so the list shows each
        // session once. No bind params, so the placeholder numbering below is
        // unaffected; the keyset cursor then paginates over the deduped set.
        // PF-R1 (V0040) — self-referential (unaliased `sessions` compared
        // against its own session_id group), so this reads the materialized
        // flag directly rather than going through `newest_capture_pred`'s
        // subquery.
        conds.push("is_newest = 1".to_string());
        // V0045/seg1 — opt-in `?collapse=logical`: keep only the LAST part of
        // each segmented session (the chain's highest `segment_idx`; part 1's
        // NULL idx reads as 1). A pure WHERE term with no bind params, so the
        // keyset cursor stays coherent. OFF by default: nothing is hidden
        // silently, every part is its own row.
        if collapse_logical {
            conds.push(
                "NOT EXISTS (SELECT 1 FROM sessions sx \
                  WHERE sx.is_newest = 1 \
                    AND sx.segment_of = COALESCE(sessions.segment_of, sessions.session_id) \
                    AND sx.segment_idx > COALESCE(sessions.segment_idx, 1))"
                    .to_string(),
            );
        }
        // A3 — `tree=collapsed`: subagent children (rows with a tree
        // root) are hidden here, in SQL BEFORE LIMIT, so the keyset
        // cursor stays coherent. NULL-root rows — including unresolved
        // parents — stay visible (an unknown parent never hides a row).
        if tree_collapsed {
            conds.push("root_session_id IS NULL".to_string());
        }
        match (before, before_id) {
            (Some(b), Some(id)) => {
                binds.push(Box::new(b));
                let p = binds.len();
                binds.push(Box::new(id));
                let pid = binds.len();
                conds.push(format!(
                    "(started_at < ?{p} OR (started_at = ?{p} AND artifact_id > ?{pid}))"
                ));
            }
            (Some(b), None) => {
                binds.push(Box::new(b));
                let p = binds.len();
                conds.push(format!("started_at < ?{p}"));
            }
            (None, _) => {}
        }
        if let Some(f) = folder {
            binds.push(Box::new(f.to_string()));
            let p = binds.len();
            conds.push(format!("cwd = ?{p}"));
        }
        // P6 — sessions-scoped keyword search: case-insensitive substring over
        // the title, first prompt, and cwd. In SQL (before LIMIT) so it
        // composes with the keyset cursor + folder filter.
        if let Some(query) = q.filter(|s| !s.trim().is_empty()) {
            let like = format!("%{}%", query.trim().replace('%', "\\%").replace('_', "\\_"));
            binds.push(Box::new(like));
            let p = binds.len();
            let mut any = format!(
                "title LIKE ?{p} ESCAPE '\\' OR first_user_prompt LIKE ?{p} ESCAPE '\\' \
                  OR cwd LIKE ?{p} ESCAPE '\\'"
            );
            if !named.is_empty() {
                binds.push(Box::new(
                    serde_json::Value::from(named.to_vec()).to_string(),
                ));
                let p = binds.len();
                any.push_str(&format!(
                    " OR COALESCE(segment_of, session_id) IN (SELECT value FROM json_each(?{p}))"
                ));
            }
            conds.push(format!("({any})"));
        }
        // `project=`: the SQL form of the one rule (`ProjectFilter::matches`).
        let mut bind = |v: &str| {
            binds.push(Box::new(v.to_string()));
            binds.len()
        };
        conds.extend(project.sql("", &mut bind));
        // W3.A/S1 — `substance=`: csv set over the triage enum. `NULL`
        // (un-backfilled) rows pass whenever `"substantive"` is in the
        // requested set (R4: never hide un-backfilled history behind a husk
        // filter). An empty `substance` slice means "no filter" (handled by
        // simply not adding a condition).
        if !substance.is_empty() {
            let wants_substantive = substance.iter().any(|s| s == "substantive");
            let placeholders: Vec<String> = substance
                .iter()
                .map(|s| {
                    binds.push(Box::new(s.clone()));
                    format!("?{}", binds.len())
                })
                .collect();
            if wants_substantive {
                conds.push(format!(
                    "(substance IN ({}) OR substance IS NULL)",
                    placeholders.join(",")
                ));
            } else {
                conds.push(format!("substance IN ({})", placeholders.join(",")));
            }
        }
        // W5/I — `harness=`: csv set, closed-set validated at the route
        // (`routes::sessions::parse_harness_csv`) so every value here is
        // already a real `kb_core::sessions::HARNESSES` member — no NULL
        // special-casing needed, `harness` is `NOT NULL DEFAULT 'claude'`.
        if !harness.is_empty() {
            let placeholders: Vec<String> = harness
                .iter()
                .map(|h| {
                    binds.push(Box::new(h.clone()));
                    format!("?{}", binds.len())
                })
                .collect();
            conds.push(format!("harness IN ({})", placeholders.join(",")));
        }
        // One bind for the whole set, however many it names.
        if let Some(only) = only {
            binds.push(Box::new(serde_json::Value::from(only.to_vec()).to_string()));
            let p = binds.len();
            conds.push(format!(
                "(COALESCE(segment_of, session_id) IN (SELECT value FROM json_each(?{p})) \
                  OR root_session_id IN (SELECT value FROM json_each(?{p})))"
            ));
        }
        binds.push(Box::new(limit as i64));
        let lim = binds.len();
        let where_clause = if conds.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conds.join(" AND "))
        };
        let sql = format!(
            "SELECT {SESSION_ROW_COLS} FROM sessions {where_clause} \
             ORDER BY started_at DESC, artifact_id ASC LIMIT ?{lim}"
        );
        (sql, binds)
    }

    /// OL IDEA5 — sessions with ACTIVITY after `since_unix`, newest activity
    /// first. Activity is `MAX(ended_at, started_at)`, so a session that began
    /// before the watermark and kept working after it is included (a
    /// `started_at` floor would miss it). Newest capture only (#11); parts of
    /// a segmented session are separate rows (V0045). Bounded by `limit`.
    pub fn sessions_active_since(&self, since_unix: i64, limit: u32) -> Result<Vec<SessionRow>> {
        let mut stmt = self
            .conn
            .prepare_cached(&Self::sessions_active_since_sql())?;
        let rows = stmt
            .query_map(
                rusqlite::params![since_unix, limit as i64],
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// [`Self::sessions_active_since`] for a window with an end: also only
    /// sessions that had started before `until_unix`. One that went on after
    /// the end is included, because its last activity says nothing about when
    /// it was at work before. The end is in the SQL and not a filter over the
    /// rows, so what came later cannot use up `limit`.
    pub fn sessions_active_between(
        &self,
        since_unix: i64,
        until_unix: i64,
        limit: u32,
    ) -> Result<Vec<SessionRow>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SESSION_ROW_COLS} FROM sessions \
             WHERE is_newest = 1 AND MAX(ended_at, started_at) > ?1 AND started_at < ?2 \
             ORDER BY MAX(ended_at, started_at) DESC, session_id ASC, artifact_id ASC \
             LIMIT ?3"
        ))?;
        let rows = stmt
            .query_map(
                rusqlite::params![since_unix, until_unix, limit as i64],
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The captures `scope` keeps, by artifact id: what a search may answer
    /// with. The newest capture of each session only.
    pub fn sessions_in_scope(&self, scope: &SessionScope) -> Result<Vec<String>> {
        let (sql, binds) = Self::sessions_in_scope_sql(scope);
        let mut stmt = self.conn.prepare(&sql)?;
        let mut ids = stmt
            .query_map(
                rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        // Sorted here: asked for in SQL, the order can cost the index on the activity.
        ids.sort_unstable();
        Ok(ids)
    }

    fn sessions_in_scope_sql(scope: &SessionScope) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let mut conds: Vec<String> = vec!["is_newest = 1".to_string()];
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        // The activity expression is the one of `idx_sessions_newest_activity`.
        if let Some(from) = scope.from {
            binds.push(Box::new(from));
            conds.push(format!("MAX(ended_at, started_at) >= ?{}", binds.len()));
        }
        if let Some(until) = scope.until {
            binds.push(Box::new(until));
            conds.push(format!("started_at < ?{}", binds.len()));
        }
        if let Some(folder) = &scope.folder {
            binds.push(Box::new(folder.clone()));
            let f = binds.len();
            // A name is the last part of the path; a path is the whole of it.
            conds.push(format!(
                "(cwd = ?{f} OR (instr(?{f}, '/') = 0 AND (rtrim(cwd, '/') = ?{f} \
                  OR substr(rtrim(cwd, '/'), -(length(?{f}) + 1)) = '/' || ?{f})))"
            ));
        }
        let mut bind = |v: &str| {
            binds.push(Box::new(v.to_string()));
            binds.len()
        };
        conds.extend(scope.project.sql("", &mut bind));
        if !scope.harness.is_empty() {
            let places: Vec<String> = scope
                .harness
                .iter()
                .map(|h| format!("?{}", bind(h)))
                .collect();
            conds.push(format!("harness IN ({})", places.join(",")));
        }
        let sql = format!(
            "SELECT artifact_id FROM sessions WHERE {}",
            conds.join(" AND ")
        );
        (sql, binds)
    }

    /// `MAX(ended_at, started_at)` must match the expression
    /// `idx_sessions_newest_activity` (V0049) is built on, argument order
    /// included, or SQLite falls back to a scan and a sort.
    fn sessions_active_since_sql() -> String {
        format!(
            "SELECT {SESSION_ROW_COLS} FROM sessions \
             WHERE is_newest = 1 AND MAX(ended_at, started_at) > ?1 \
             ORDER BY MAX(ended_at, started_at) DESC, session_id ASC, artifact_id ASC \
             LIMIT ?2"
        )
    }

    /// V0053 — store what a capture used by time (the text of
    /// `usage_time::SessionUsage::to_column`). Not in `SessionRow`'s upsert,
    /// like the recall census: a list read has no use for it. `only_missing`
    /// leaves a row that has it alone, so the background count never puts an
    /// older reading over a capture that landed meanwhile. Returns the rows
    /// written.
    pub fn sessions_set_usage(
        &mut self,
        artifact_id: &str,
        usage_json: &str,
        only_missing: bool,
    ) -> Result<usize> {
        let n = self.conn.execute(
            "UPDATE sessions SET usage_json = ?2 \
             WHERE artifact_id = ?1 AND (NOT ?3 OR usage_json IS NULL)",
            params![artifact_id, usage_json, only_missing],
        )?;
        Ok(n)
    }

    /// V0054 — store what a capture's transcript says of the session it was
    /// copied from. Not in `SessionRow`'s upsert, like the usage: only the
    /// links read it. What is absent leaves the stored value alone, so a later
    /// capture that lost the fact never erases it; a point that is not known
    /// does not erase one that was found for the same origin. Returns the rows
    /// written.
    pub fn sessions_set_origin(&mut self, artifact_id: &str, facts: &OriginFacts) -> Result<usize> {
        let o = facts.origin.as_ref();
        let n = self.conn.execute(
            "UPDATE sessions SET
                origin_at_key = CASE
                    WHEN ?4 IS NULL OR (?5 IS NULL AND origin_session_id IS ?4)
                    THEN origin_at_key ELSE ?5 END,
                origin_at_n = CASE
                    WHEN ?4 IS NULL OR (?6 IS NULL AND origin_session_id IS ?4)
                    THEN origin_at_n ELSE ?6 END,
                origin_kind = COALESCE(?2, origin_kind),
                origin_harness = COALESCE(?3, origin_harness),
                origin_session_id = COALESCE(?4, origin_session_id),
                origin_proof = COALESCE(?7, origin_proof),
                first_message_key = COALESCE(?8, first_message_key),
                own_from_line = COALESCE(?9, own_from_line)
             WHERE artifact_id = ?1",
            params![
                artifact_id,
                o.map(|o| o.kind.as_str()),
                o.map(|o| o.harness.as_str()),
                o.map(|o| o.session_id.as_str()),
                o.and_then(|o| o.left_at.message_key.as_deref()),
                o.and_then(|o| o.left_at.n),
                o.map(|o| o.proof.as_str()),
                facts.first_message_key,
                facts.own_from_line,
            ],
        )?;
        Ok(n)
    }

    /// V0054 — every capture of a session that has a link of any kind, of one
    /// that is linked to, and of `ids`: the newest capture of a session first.
    /// Over the partial indexes, because the columns lie behind the large ones
    /// of the row. For `links::fold_rows`; the order is only which capture wins.
    pub fn sessions_link_rows(&self, ids: &[String]) -> Result<Vec<LinkRow>> {
        let ids = serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string());
        let mut stmt = self.conn.prepare_cached(SESSIONS_LINK_ROWS_SQL)?;
        let rows = stmt
            .query_map(params![ids], |r| {
                let text = |i: usize| r.get::<_, Option<String>>(i);
                let kind = text(5)?.and_then(|k| LinkKind::parse(&k));
                let proof = text(10)?.and_then(|p| LinkProof::parse(&p));
                let origin = match (kind, text(6)?, text(7)?, proof) {
                    (Some(kind), Some(harness), Some(session_id), Some(proof)) => {
                        Some(FileOrigin {
                            kind,
                            harness,
                            session_id,
                            left_at: LeftAt {
                                message_key: text(8)?,
                                n: r.get(9)?,
                            },
                            proof,
                        })
                    }
                    _ => None,
                };
                Ok(LinkRow {
                    session_id: r.get(0)?,
                    harness: r.get(1)?,
                    title: text(2)?,
                    first_user_prompt: text(3)?,
                    started_at: r.get(4)?,
                    marker: text(13)?.zip(text(14)?),
                    facts: OriginFacts {
                        origin,
                        first_message_key: text(11)?,
                        own_from_line: r.get(12)?,
                    },
                    segment_of: text(15)?,
                    segment_idx: r.get(16)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0055 — store what a capture has in common with the others of its family
    /// (the text of `shared::SharedPart::to_column`). Beside the upsert, like the
    /// origin. Returns the rows written.
    pub fn sessions_set_shared(&mut self, artifact_id: &str, shared_json: &str) -> Result<usize> {
        let n = self.conn.execute(
            "UPDATE sessions SET shared_json = ?2 WHERE artifact_id = ?1",
            params![artifact_id, shared_json],
        )?;
        Ok(n)
    }

    /// V0055 — `(session_id, is_newest, shared_json)` of every capture that was
    /// compared, the newest of a session first: until the new capture of a
    /// session is compared, what the one before it said still holds.
    pub fn sessions_shared_parts(&self) -> Result<Vec<(String, bool, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, is_newest, shared_json FROM sessions
             INDEXED BY idx_sessions_shared
             WHERE shared_json IS NOT NULL
             ORDER BY session_id ASC, is_newest DESC, ended_at DESC, artifact_id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0054 — `(artifact_id, session_id, source_relative)` of the newest
    /// captures after `after` in the order of their ids, at most `limit`: one
    /// page of the walk over every capture.
    pub fn sessions_link_captures(
        &self,
        after: &str,
        limit: u32,
    ) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, session_id, source_relative FROM sessions
             WHERE is_newest = 1 AND artifact_id > ?1
             ORDER BY artifact_id ASC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![after, i64::from(limit)], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0054 — the other sessions of the same tool in the folder of `session_id`
    /// that were active at or after `since_unix`, each by its whole id, at most
    /// `limit`: where a copy without a pointer is looked for. First those that
    /// begin with the same message, then those that ended nearest in time, as a
    /// session and its copy do. A helper is no copy of anything.
    pub fn sessions_link_neighbours(
        &self,
        session_id: &str,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS_LINK_NEIGHBOURS_SQL)?;
        let rows = stmt
            .query_map(params![session_id, since_unix, i64::from(limit)], |r| {
                r.get(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0053 — the newest captures active at or after `since_unix` with their
    /// usage by time, latest activity first, at most `limit`. The order is only
    /// which rows a cut list keeps.
    pub fn sessions_usage_since(
        &self,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<SessionUsageRow>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS_USAGE_SQL)?;
        let rows = stmt
            .query_map(params![since_unix, i64::from(limit)], |r| {
                Ok(SessionUsageRow {
                    session_id: r.get(0)?,
                    root_id: r.get(1)?,
                    title: r.get(2)?,
                    first_user_prompt: r.get(3)?,
                    harness: r.get(4)?,
                    project_key: r.get(5)?,
                    repo_root: r.get(6)?,
                    cwd: r.get(7)?,
                    active_at: r.get(8)?,
                    usage_json: r.get(9)?,
                    project_slug: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0053 — `(artifact_id, source_relative)` of the newest captures active
    /// at or after `since_unix` whose usage was never counted, latest activity
    /// first, at most `limit`.
    pub fn sessions_usage_missing(
        &self,
        since_unix: i64,
        limit: u32,
    ) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS_USAGE_MISSING_SQL)?;
        let rows = stmt
            .query_map(params![since_unix, i64::from(limit)], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// [`Self::sessions_list_with`] with the default (show every part)
    /// segment posture — the signature every pre-V0045 caller uses.
    #[allow(clippy::too_many_arguments)]
    pub fn sessions_list(
        &self,
        limit: u32,
        before: Option<i64>,
        before_id: Option<String>,
        folder: Option<&str>,
        q: Option<&str>,
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
        harness: &[String],
    ) -> Result<Vec<SessionRow>> {
        self.sessions_list_with(
            limit, before, before_id, folder, q, project, substance, harness, false, false,
        )
    }

    /// Distinct working directories (the A1 folder facet) for this kb, with
    /// per-folder rollups (count, activity span, files edited, tokens) — the
    /// P6 per-project timeline header stats. Newest-active first. Rows with no
    /// `cwd` (old un-reindexed sessions) are excluded.
    ///
    /// Each session is scoped to its NEWEST capture (#11) via
    /// [`newest_capture_pred`]: without it a multi-capture session inflated
    /// `count` (and `SUM(files_edited_count)` / `SUM(token_total)`) once per
    /// Stop — the folder facet's long-standing double-count.
    ///
    /// `twice`: what a session only repeats of an older one, by session id; the
    /// sums leave it out ([`crate::sessions::shared`]). The counts of sessions do
    /// not change.
    pub fn sessions_folders(&self, twice: &HashMap<String, Twice>) -> Result<Vec<FolderStats>> {
        // PF-R1 (V0040) — self-referential, reads the materialized flag
        // directly (see `sessions_list`'s identical note).
        let sql = "SELECT cwd, COUNT(DISTINCT COALESCE(segment_of, session_id)), MAX(started_at), MIN(started_at),
                    COALESCE(SUM(files_edited_count), 0), COALESCE(SUM(token_total), 0)
             FROM sessions
             WHERE cwd IS NOT NULL AND cwd <> ''
               AND is_newest = 1
             GROUP BY cwd
             ORDER BY MAX(started_at) DESC";
        let mut stmt = self.conn.prepare_cached(sql)?;
        let mut rows = stmt
            .query_map([], |r| {
                Ok(FolderStats {
                    cwd: r.get(0)?,
                    count: r.get(1)?,
                    latest: r.get(2)?,
                    earliest: r.get(3)?,
                    edited_total: r.get(4)?,
                    token_total: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut of = self.conn.prepare_cached(
            "SELECT cwd, files_edited_count, token_total FROM sessions
             WHERE session_id = ?1 AND is_newest = 1",
        )?;
        for (session, twice) in twice {
            let row = of.query_row(params![session], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            });
            let Some((Some(cwd), files, tokens)) = row.optional()? else {
                continue;
            };
            if let Some(sum) = rows.iter_mut().find(|f: &&mut FolderStats| f.cwd == cwd) {
                sum.edited_total -= twice.files.min(files);
                sum.token_total -= twice.tokens.min(tokens);
            }
        }
        Ok(rows)
    }

    /// v0.44 F10 — per-session inputs of the recall-coverage report.
    ///
    /// One row per session whose NEWEST capture started at or after
    /// `since_unix`. `landed_turns` = distinct `turn_id`s the capture parse
    /// found a memory injection on (the harness really injected). `lost_turns`
    /// = distinct serve instants of live-serve rows that NO landed capture row
    /// covers ([`served_uncovered_pred`], the same read-time rule every other
    /// reader uses): the hook answered, but the capture never saw the
    /// injection. Serves a capture covers are one fact with that capture row
    /// (M7), so they are not a second count: landed turns are the canonical
    /// recall, served rows only feed this diagnostic. Derived per call from
    /// V0035/V0042 columns; nothing is stored.
    ///
    /// Subagent transcripts are returned too, marked `is_subagent` by the
    /// list's own `tree=collapsed` predicate (`root_session_id` set), so the
    /// caller can keep them out of the headline and still count them.
    pub fn sessions_recall_coverage(&self, since_unix: i64) -> Result<Vec<RecallCoverageRow>> {
        let sql = format!(
            "SELECT s.session_id, s.harness, s.user_turns,
                    (SELECT COUNT(DISTINCT mr.turn_id) FROM memory_recalls mr
                      WHERE mr.artifact_id = s.artifact_id AND mr.turn_id IS NOT NULL),
                    (SELECT COUNT(DISTINCT mr.recalled_at) FROM memory_recalls mr
                      WHERE mr.session_id = s.session_id AND {served}),
                    COALESCE(s.segment_of, s.session_id),
                    s.root_session_id IS NOT NULL
               FROM sessions s
              WHERE s.is_newest = 1 AND s.started_at >= ?1
              ORDER BY s.started_at DESC, s.artifact_id ASC",
            served = served_uncovered_pred("mr"),
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt
            .query_map(params![since_unix], |r| {
                Ok(RecallCoverageRow {
                    session_id: r.get(0)?,
                    harness: r.get(1)?,
                    user_turns: r.get::<_, i64>(2)?.max(0) as u64,
                    landed_turns: r.get::<_, i64>(3)?.max(0) as u64,
                    lost_turns: r.get::<_, i64>(4)?.max(0) as u64,
                    logical_id: r.get(5)?,
                    is_subagent: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Every combination of derived key, directory, repository and slug the captures of
    /// this corpus have, the latest active first
    /// ([`crate::sessions::CorpusProjects`]).
    pub fn sessions_project_rows(&self) -> Result<Vec<crate::sessions::ProjectRow>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS_PROJECT_ROWS_SQL)?;
        let rows = stmt
            .query_map(params![PROJECT_ROWS_MAX], |r| {
                Ok(crate::sessions::ProjectRow {
                    key: r.get(0)?,
                    cwd: r.get(1)?,
                    root: r.get(2)?,
                    slug: r.get(3)?,
                    latest: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The sessions a person was at, the newest started first, for
    /// [`crate::sessions::starts`]: the newest captures (#11) with two or more
    /// user turns that no other session started.
    pub fn sessions_start_rows(&self) -> Result<Vec<crate::sessions::starts::StartRow>> {
        let mut stmt = self.conn.prepare_cached(SESSIONS_START_ROWS_SQL)?;
        let rows = stmt
            .query_map(params![START_ROWS_MAX], |r| {
                Ok(crate::sessions::starts::StartRow {
                    session_id: r.get(0)?,
                    started_at: r.get(1)?,
                    ended_at: r.get(2)?,
                    harness: r.get(3)?,
                    cwd: r.get(4)?,
                    project_key: r.get(5)?,
                    repo_root: r.get(6)?,
                    project_slug: r.get(7)?,
                    model: r.get(8)?,
                    title: r.get(9)?,
                    first_user_prompt: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The `/api/sessions/projects` facet of this corpus: the newest captures
    /// (#11) summed per project of `rule`, the latest started first. The rows
    /// are folded here and not in SQL because the rule groups them, and a
    /// session captured in parts counts once in its project although its parts
    /// can have run in two working copies. `twice` is left out of the sums, as in
    /// [`Self::sessions_folders`].
    pub fn sessions_projects_stats(
        &self,
        rule: &crate::sessions::ProjectRule,
        twice: &HashMap<String, Twice>,
    ) -> Result<Vec<ProjectStatsRow>> {
        use std::collections::{BTreeMap, HashSet};
        /// The logical sessions behind the counts of one project.
        #[derive(Default)]
        struct Counted {
            all: HashSet<String>,
            failed: HashSet<String>,
            by_harness: BTreeMap<String, HashSet<String>>,
        }
        let mut stmt = self.conn.prepare_cached(SESSIONS_PROJECTS_STATS_SQL)?;
        let mut rows = stmt.query([])?;
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<(ProjectStatsRow, Counted)> = Vec::new();
        while let Some(r) = rows.next()? {
            let texts: [Option<String>; 4] = [r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?];
            let [key, repo_root, cwd, slug] = &texts;
            let project = rule.project_of(crate::sessions::ProjectFacts {
                key: key.as_deref(),
                repo_root: repo_root.as_deref(),
                cwd: cwd.as_deref(),
                slug: slug.as_deref(),
            });
            let Some(project) = project else {
                continue;
            };
            let logical: String = r.get(4)?;
            let harness: String = r.get(5)?;
            let started: i64 = r.get(6)?;
            let i = *at.entry(project.id.clone()).or_insert_with(|| {
                out.push((ProjectStatsRow::empty(project, started), Counted::default()));
                out.len() - 1
            });
            let (sum, counted) = &mut out[i];
            sum.latest = sum.latest.max(started);
            sum.earliest = sum.earliest.min(started);
            let session: String = r.get(12)?;
            let less = twice.get(&session).copied().unwrap_or_default();
            // What it has itself, never less than nothing.
            let own = |i: usize, less: i64| r.get::<_, i64>(i).map(|n| n - less.min(n));
            sum.edited_total += own(8, less.files)?;
            sum.token_total += own(9, less.tokens)?;
            sum.commit_total += own(10, less.commits)?;
            sum.active_secs_total += own(11, less.active_secs)?;
            if r.get::<_, i64>(7)? > 0 {
                counted.failed.insert(logical.clone());
            }
            let of_harness = counted.by_harness.entry(harness).or_default();
            of_harness.insert(logical.clone());
            counted.all.insert(logical);
        }
        let done = out.into_iter().map(|(mut sum, counted)| {
            sum.count = counted.all.len() as i64;
            sum.error_sessions = counted.failed.len() as i64;
            let by_harness = counted.by_harness.into_iter();
            sum.harness_mix = by_harness.map(|(h, s)| (h, s.len() as i64)).collect();
            sum
        });
        Ok(done.collect())
    }

    /// R9 — research queries aggregated by `(cwd, kind, query)`: count, distinct
    /// sessions, and latest activity, for the per-project research rollup.
    /// Scopes each session to its NEWEST capture (#11) — a multi-capture session
    /// re-records the same research rows under every capture, so a bare
    /// `COUNT(*)` would inflate the per-query count N×. Folder-less rows are
    /// excluded (same rule as `sessions_folders`). Deterministic order; the
    /// route does cross-kb merge + per-folder top-N.
    pub fn sessions_research_rollup(
        &self,
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
    ) -> Result<Vec<ResearchRollupRow>> {
        let mut conds: Vec<String> = Vec::new();
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        conds.push(newest_capture_pred("r.artifact_id_session", "r.session_id"));
        let mut bind = |v: &str| {
            binds.push(Box::new(v.to_string()));
            binds.len()
        };
        conds.extend(project.sql("s.", &mut bind));
        // L1/F1 — substance filter: mirrors sessions_list (NULL treated as substantive).
        if !substance.is_empty() {
            let wants_substantive = substance.iter().any(|s| s == "substantive");
            let placeholders: Vec<String> = substance
                .iter()
                .map(|s| {
                    binds.push(Box::new(s.clone()));
                    format!("?{}", binds.len())
                })
                .collect();
            if wants_substantive {
                conds.push(format!(
                    "(s.substance IN ({}) OR s.substance IS NULL)",
                    placeholders.join(",")
                ));
            } else {
                conds.push(format!("s.substance IN ({})", placeholders.join(",")));
            }
        }
        let where_clause = format!(
            "s.cwd IS NOT NULL AND s.cwd <> '' AND r.query <> '' AND ({})",
            conds.join(" AND ")
        );
        let sql = format!(
            "SELECT s.cwd, r.kind, r.query,
                    COUNT(*), COUNT(DISTINCT COALESCE(s.segment_of, r.session_id)), MAX(s.started_at)
             FROM session_research r
             JOIN sessions s ON s.artifact_id = r.artifact_id_session
             WHERE {where_clause}
             GROUP BY s.cwd, r.kind, r.query
             ORDER BY s.cwd ASC, COUNT(*) DESC, r.query ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
                |r| {
                    Ok(ResearchRollupRow {
                        cwd: r.get(0)?,
                        kind: r.get(1)?,
                        query: r.get(2)?,
                        count: r.get(3)?,
                        sessions: r.get(4)?,
                        latest: r.get(5)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// R9 — the activity-funnel stage counts from the session_* tables (the
    /// `commented` stage is added route-side from review files, #6). `folder`
    /// filters on `sessions.cwd`; `None` aggregates across every project. Each
    /// stage reports total events + distinct sessions reaching it. Each session
    /// is scoped to its NEWEST capture (#11) so the `COUNT(*)` event totals
    /// aren't inflated N× by the re-recorded child rows of older captures.
    /// "Detected, not ground truth" (#10): `opened` mixes research artifact_open
    /// events with file reads — a coarse signal, surfaced honestly.
    /// W3.A — `project` is threaded into the SAME dynamic-WHERE approach
    /// `sessions_list` uses (SQL, not a post-fetch filter): funnel counts are
    /// per-child-table `COUNT`s, not raw session rows, so there's nothing to
    /// post-filter after the fact. PF-R1: one query per CHILD TABLE (three
    /// total), each folding its own several metrics into a single
    /// conditional-aggregation pass — not 9 separate round trips.
    pub fn sessions_funnel_counts(
        &self,
        folder: Option<&str>,
        project: &crate::sessions::ProjectFilter,
        substance: &[String],
    ) -> Result<FunnelCounts> {
        // The project predicate is built ONCE (placeholders start at `?2`,
        // since `?1` is always `folder`) and reused by every CTE below.
        let mut project_binds: Vec<String> = Vec::new();
        let mut bind = |v: &str| {
            project_binds.push(v.to_string());
            1 + project_binds.len()
        };
        let project_pred = project
            .sql("s.", &mut bind)
            .unwrap_or_else(|| "1=1".to_string());
        let project_binds = &project_binds;
        // Build substance filter (same pattern as sessions_list).
        let mut substance_binds: Vec<String> = Vec::new();
        let substance_pred = if substance.is_empty() {
            "1=1".to_string()
        } else {
            let wants_substantive = substance.iter().any(|s| s == "substantive");
            let placeholders: Vec<String> = substance
                .iter()
                .map(|s| {
                    substance_binds.push(s.clone());
                    format!("?{}", 1 + project_binds.len() + substance_binds.len())
                })
                .collect();
            if wants_substantive {
                format!(
                    "(s.substance IN ({}) OR s.substance IS NULL)",
                    placeholders.join(",")
                )
            } else {
                format!("s.substance IN ({})", placeholders.join(","))
            }
        };
        let substance_binds = &substance_binds;
        // PF-R1 — the original shape here was 9 separate `count()` round
        // trips (one SELECT each), all sharing this same `?1`/project/
        // substance/newest WHERE fragment but scanning THREE different
        // child tables (session_research ×3 metrics, session_files ×4,
        // session_commits ×2). Collapsed to THREE conditional-aggregation
        // passes — one per child table, each folding its own metrics into a
        // single `SUM(CASE WHEN …)`/`COUNT(DISTINCT CASE WHEN …)` scan —
        // combined via a final cross join of their single-row CTEs (SQLite
        // numbered placeholders like `?1`/`{project_pred}`/`{substance_pred}`
        // may be referenced more than once in one statement and are bound
        // only once, exactly like the old `count()`'s per-call reuse of
        // `?1` for `folder`). `session_commits` genuinely has no per-metric
        // condition to fold (`committed_events`/`committed_sessions` were
        // already an unconditional `1=1` scan), so its CTE needs no CASE at
        // all.
        //
        // `SUM(CASE WHEN … THEN 1 ELSE 0 END)` returns SQL NULL — not 0 —
        // when a CTE's own FROM/JOIN/WHERE matches literally zero rows (a
        // folder/project/substance combination with no session_research or
        // session_files rows at all); `COUNT(*)`/`COUNT(DISTINCT …)` never
        // has this problem (they return 0 over an empty input). Every SUM
        // below is wrapped in `COALESCE(…, 0)` so this collapsed form
        // answers exactly what the original per-metric `COUNT`-filtered-by-
        // WHERE statements did in every case, not just the non-empty one
        // (`sessions_funnel_counts_overall_and_per_folder`'s
        // `b.edited_events == 0` case pins the empty one).
        let newest = newest_capture_pred("c.artifact_id_session", "c.session_id");
        let sql = format!(
            "WITH research_agg AS (
                SELECT
                    COALESCE(SUM(CASE WHEN c.kind IN ('kb_search','web') THEN 1 ELSE 0 END), 0)
                        AS searched_events,
                    COUNT(DISTINCT CASE WHEN c.kind IN ('kb_search','web') THEN COALESCE(s.segment_of, c.session_id) END)
                        AS searched_sessions,
                    COALESCE(SUM(CASE WHEN c.kind = 'artifact_open' THEN 1 ELSE 0 END), 0)
                        AS opened_events_research
                FROM session_research c
                JOIN sessions s ON s.artifact_id = c.artifact_id_session
                WHERE (?1 IS NULL OR s.cwd = ?1) AND {project_pred}
                  AND {substance_pred} AND {newest}
             ),
             files_agg AS (
                SELECT
                    COALESCE(SUM(CASE WHEN c.action = 'read' THEN 1 ELSE 0 END), 0)
                        AS opened_events_files,
                    COUNT(DISTINCT CASE WHEN c.action = 'read' THEN COALESCE(s.segment_of, c.session_id) END)
                        AS opened_sessions,
                    COUNT(DISTINCT CASE WHEN c.action IN ('edit','write') THEN c.path END)
                        AS edited_events,
                    COUNT(DISTINCT CASE WHEN c.action IN ('edit','write') THEN COALESCE(s.segment_of, c.session_id) END)
                        AS edited_sessions
                FROM session_files c
                JOIN sessions s ON s.artifact_id = c.artifact_id_session
                WHERE (?1 IS NULL OR s.cwd = ?1) AND {project_pred}
                  AND {substance_pred} AND {newest}
             ),
             commits_agg AS (
                SELECT
                    COUNT(*) AS committed_events,
                    COUNT(DISTINCT COALESCE(s.segment_of, c.session_id)) AS committed_sessions
                FROM session_commits c
                JOIN sessions s ON s.artifact_id = c.artifact_id_session
                WHERE (?1 IS NULL OR s.cwd = ?1) AND {project_pred}
                  AND {substance_pred} AND {newest}
             )
             SELECT
                research_agg.searched_events, research_agg.searched_sessions,
                research_agg.opened_events_research + files_agg.opened_events_files,
                files_agg.opened_sessions, files_agg.edited_events, files_agg.edited_sessions,
                commits_agg.committed_events, commits_agg.committed_sessions
             FROM research_agg, files_agg, commits_agg"
        );
        let mut st = self.conn.prepare(&sql)?;
        let mut binds: Vec<&dyn rusqlite::ToSql> = vec![&folder];
        for b in project_binds.iter() {
            binds.push(b);
        }
        for b in substance_binds.iter() {
            binds.push(b);
        }
        let counts = st.query_row(rusqlite::params_from_iter(binds), |r| {
            Ok(FunnelCounts {
                searched_events: r.get(0)?,
                searched_sessions: r.get(1)?,
                opened_events: r.get(2)?,
                opened_sessions: r.get(3)?,
                edited_events: r.get(4)?,
                edited_sessions: r.get(5)?,
                committed_events: r.get(6)?,
                committed_sessions: r.get(7)?,
            })
        })?;
        Ok(counts)
    }

    /// R9 — distinct in-corpus `(session_id, target_kb, target_artifact_id)`
    /// triples a folder's sessions touched, for the funnel's `commented` stage
    /// (the route loads each artifact's review file — comments live in
    /// `.review/*`, not sqlite, #6). `folder = None` spans every project.
    /// Newest capture only (#11) — multi-capture re-records the same edges.
    /// V0045/seg1 — the first column is the LOGICAL session id
    /// (`COALESCE(segment_of, session_id)`), so a segmented session that
    /// touched one artifact in several parts counts as one commenting session.
    #[allow(clippy::type_complexity)]
    pub fn session_files_in_folder(
        &self,
        folder: Option<&str>,
    ) -> Result<Vec<(String, String, String)>> {
        let sql = format!(
            "SELECT DISTINCT COALESCE(s.segment_of, f.session_id), f.target_kb, f.target_artifact_id
             FROM session_files f
             JOIN sessions s ON s.artifact_id = f.artifact_id_session
             WHERE f.in_corpus = 1 AND f.target_kb IS NOT NULL
               AND f.target_artifact_id IS NOT NULL
               AND (?1 IS NULL OR s.cwd = ?1)
               AND {}",
            newest_capture_pred("f.artifact_id_session", "f.session_id")
        );
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st
            .query_map(params![folder], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Fetch a single enrichment row by its Claude Code session id.
    /// Returns the most recent row when multiple artifacts in this kb
    /// share a session id (rare — only one capture per session
    /// normally, but the indexer doesn't enforce uniqueness on
    /// session_id since artifact_id is the natural primary key).
    pub fn sessions_get(&self, session_id: &str) -> Result<Option<SessionRow>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT artifact_id, session_id, started_at, ended_at,
                    message_count, first_user_prompt, source_relative,
                    title, cwd, git_branch, files_read_count, files_edited_count,
                    token_total, tool_calls, model, error_count,
                    subagent_count, subagent_tokens, subagent_tool_calls,
                    subagent_files_edited, subagent_launched_unstatted,
                    project_key, repo_root, harness, cc_version,
                    last_assistant_text, all_cwds, commit_count, user_turns,
                    active_secs, substance, segment_of, segment_idx, evidence_json,
                    parent_session_id, root_session_id, project_slug,
                    continued_from_harness, continued_from_session_id
             FROM sessions
             WHERE session_id = ?1
             ORDER BY started_at DESC, artifact_id ASC
             LIMIT 1",
        )?;
        let row = stmt
            .query_row(params![session_id], Self::map_session_row)
            .optional()?;
        Ok(row)
    }

    /// V0045/seg1 — every NEWEST-capture part of the logical session that
    /// `session_id` belongs to, in chain order (part 1 first, then by
    /// `segment_idx`, then id). `session_id` may be the raw id (part 1 or an
    /// ordinary session) OR any part id. Empty when no capture of that id
    /// exists. Derived at read time from `segment_of`/`is_newest`; nothing
    /// about the chain is stored beyond the two columns. For an ordinary
    /// session this is a one-element vec.
    pub fn sessions_chain(&self, session_id: &str) -> Result<Vec<SegmentPart>> {
        let key: String = self
            .conn
            .query_row(
                "SELECT COALESCE(segment_of, session_id) FROM sessions \
                 WHERE session_id = ?1 AND is_newest = 1",
                params![session_id],
                |r| r.get(0),
            )
            .optional()?
            // No capture of this id: it can still be the RAW id of a chain
            // whose part 1 was never captured/was deleted — look for parts.
            .unwrap_or_else(|| session_id.to_string());
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, artifact_id, 1 AS idx, started_at, ended_at, segment_of
               FROM sessions
              WHERE is_newest = 1 AND segment_of IS NULL AND session_id = ?1
             UNION ALL
             SELECT session_id, artifact_id, COALESCE(segment_idx, 1), started_at, ended_at,
                    segment_of
               FROM sessions
              WHERE is_newest = 1 AND segment_of = ?1
             ORDER BY 3 ASC, 1 ASC",
        )?;
        let rows = stmt
            .query_map(params![key], |r| {
                Ok(SegmentPart {
                    session_id: r.get(0)?,
                    artifact_id: r.get(1)?,
                    idx: r.get(2)?,
                    started_at: r.get(3)?,
                    ended_at: r.get(4)?,
                    segment_of: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// V0045/seg1 — how many NEWEST-capture parts each logical session key
    /// has. `keys` are `COALESCE(segment_of, session_id)` values; the answer
    /// omits a key with no capture. A plain session answers 1. Two indexed
    /// lookups (the partial unique `is_newest` index and
    /// `idx_sessions_segment_of`), one round trip.
    pub fn sessions_segment_counts(&self, keys: &[String]) -> Result<Vec<(String, u32)>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let ph = vec!["?"; keys.len()].join(",");
        let sql = format!(
            "SELECT k, COUNT(*) FROM (
                 SELECT session_id AS k FROM sessions
                  WHERE is_newest = 1 AND segment_of IS NULL AND session_id IN ({ph})
                 UNION ALL
                 SELECT segment_of AS k FROM sessions
                  WHERE is_newest = 1 AND segment_of IN ({ph})
             ) GROUP BY k ORDER BY k"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(keys.iter().chain(keys.iter())),
                |r| Ok((r.get::<_, String>(0)?, i64_as_u32_sat(r.get(1)?))),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    /// A3 — the newest-capture CHILDREN of one session, paged by
    /// `(started_at ASC, session_id ASC)`. The caller supplies exactly one
    /// of `root_of` / `parent_of`:
    ///
    /// - `root_of`: every newest-capture row with `root_session_id =
    ///   root_of` — the whole subagent flood under that tree, any depth;
    /// - `parent_of`: rows with `parent_session_id = parent_of` — a
    ///   non-root session's direct children.
    ///
    /// Either way `is_newest = 1` keeps one row per child (a child is
    /// captured repeatedly at every Stop, too). `after` is the opaque
    /// `"<started_at>:<session_id>"` cursor: rows strictly after
    /// `(started_at, session_id)` in the page order. Fetch `limit + 1` to
    /// detect a next page. Callers merge per-kb results by the same key.
    pub fn sessions_children_page(
        &self,
        root_of: Option<&str>,
        parent_of: Option<&str>,
        after: Option<(i64, &str)>,
        limit: u32,
    ) -> Result<Vec<SessionRow>> {
        debug_assert!(
            root_of.is_some() != parent_of.is_some(),
            "sessions_children_page requires exactly one of root_of/parent_of"
        );
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let pred = match (root_of, parent_of) {
            (Some(r), None) => {
                binds.push(Box::new(r.to_string()));
                let p = binds.len();
                format!("root_session_id = ?{p}")
            }
            (None, Some(p)) => {
                binds.push(Box::new(p.to_string()));
                let p = binds.len();
                format!("parent_session_id = ?{p}")
            }
            _ => unreachable!("exactly one of root_of/parent_of must be Some"),
        };
        let mut conds = vec!["is_newest = 1".to_string(), pred];
        if let Some((at, sid)) = after {
            binds.push(Box::new(at));
            let pa = binds.len();
            binds.push(Box::new(sid.to_string()));
            let pid = binds.len();
            conds.push(format!(
                "(started_at > ?{pa} OR (started_at = ?{pa} AND session_id > ?{pid}))"
            ));
        }
        binds.push(Box::new(limit as i64));
        let lim = binds.len();
        let where_clause = format!("WHERE {}", conds.join(" AND "));
        let sql = format!(
            "SELECT {SESSION_ROW_COLS} FROM sessions {where_clause} \
             ORDER BY started_at ASC, session_id ASC LIMIT ?{lim}"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(binds.iter().map(|b| b.as_ref())),
                Self::map_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// A3 — the total number of newest-capture children of `root_of` /
    /// `parent_of` (the same predicate as
    /// [`Self::sessions_children_page`]).
    pub fn sessions_children_count(
        &self,
        root_of: Option<&str>,
        parent_of: Option<&str>,
    ) -> Result<u64> {
        debug_assert!(
            root_of.is_some() != parent_of.is_some(),
            "sessions_children_count requires exactly one of root_of/parent_of"
        );
        let row = self.conn.query_row(
            SESSIONS_CHILDREN_COUNT_SQL,
            params![root_of, parent_of],
            |r| r.get::<_, i64>(0),
        )?;
        Ok(u64::try_from(row).unwrap_or(0))
    }

    /// A3 — the resume target of each requested session id, as
    /// `(session_id, target)`: the tree root's id, else the segment
    /// chain head, else the row's own id — the same value
    /// `SessionOut::from_row` feeds `resume_command`. Resolved from each
    /// id's NEWEST capture (invariant #11). Ids with no capture are
    /// absent (drop-on-error: the caller falls back to the id itself).
    pub fn sessions_root_of(&self, ids: &[String]) -> Result<Vec<(String, String)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ph = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT session_id, COALESCE(root_session_id, segment_of, session_id) \
             FROM sessions WHERE is_newest = 1 AND session_id IN ({ph})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(ids.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// A3 — the session ids of a session's children (the id-only form of
    /// [`Self::sessions_children_page`], for unions that need no row
    /// payload). Same predicate, same `is_newest = 1` scoping.
    pub fn sessions_children_ids(
        &self,
        root_of: Option<&str>,
        parent_of: Option<&str>,
    ) -> Result<Vec<String>> {
        debug_assert!(
            root_of.is_some() != parent_of.is_some(),
            "sessions_children_ids requires exactly one of root_of/parent_of"
        );
        let row = match (root_of, parent_of) {
            (Some(_), None) => self.conn.prepare_cached(
                "SELECT session_id FROM sessions
                 WHERE is_newest = 1 AND root_session_id = ?1
                 ORDER BY started_at ASC, session_id ASC",
            )?,
            (None, Some(_)) => self.conn.prepare_cached(
                "SELECT session_id FROM sessions
                 WHERE is_newest = 1 AND parent_session_id = ?1
                 ORDER BY started_at ASC, session_id ASC",
            )?,
            _ => unreachable!("exactly one of root_of/parent_of must be Some"),
        };
        let arg = root_of.or(parent_of).expect("exactly one is Some");
        let mut stmt = row;
        let rows = stmt
            .query_map(params![arg], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// BRIEF13 — the newest-capture session ids that start with `prefix`
    /// (a plain `[0-9a-zA-Z-]` string, validated by the caller), as
    /// `(session_id, harness, title)` sorted by session id, at most `limit`.
    /// A half-open BINARY range over the `session_id` partial unique index
    /// (`is_newest = 1`), never a `LIKE` (which would be case-folded and
    /// unindexed). The upper bound is the prefix with its last byte bumped.
    pub fn sessions_ids_with_prefix(
        &self,
        prefix: &str,
        limit: u32,
    ) -> Result<Vec<SessionIdPrefixRow>> {
        let Some(upper) = prefix_upper_bound(prefix) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT session_id, harness, title FROM sessions
             WHERE is_newest = 1 AND session_id >= ?1 AND session_id < ?2
             ORDER BY session_id ASC
             LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![prefix, upper, i64::from(limit)], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// A3 — for each requested session id, the number of newest-capture
    /// rows that are THAT row's children by the card predicate — the ONE
    /// definition both surfaces use (`GET /api/sessions` `child_count`
    /// and the card's `summary.child_total` / `children.total`): a root
    /// (`root_session_id IS NULL`) counts its whole flood
    /// (`root_session_id = id`, any depth); a non-root counts its direct
    /// children (`parent_session_id = id`). Each requested id's OWN root
    /// status decides which branch counts it — a row with
    /// `parent_session_id` set but `root_session_id` NULL is a root by the
    /// card predicate, so its parent-branch rows are NOT its children.
    /// Ids with no newest capture count their direct children (the only
    /// branch a card could ever have matched for them; the card itself
    /// 404s for those). Zero counts are omitted (callers read a missing
    /// id as 0).
    pub fn sessions_child_counts(&self, ids: &[String]) -> Result<Vec<(String, u32)>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        // Resolve each requested id's own root status first, mirroring
        // `children_predicate`: `root_session_id IS NULL` on the id's own
        // newest capture means it counts its flood; anything else (a
        // rooted capture, or no capture at all) counts direct children.
        // Counting both branches for every id (the old UNION) double-counts
        // a root whose parent is set but whose root is NULL.
        let ph = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT session_id, root_session_id IS NULL FROM sessions \
             WHERE is_newest = 1 AND session_id IN ({ph})"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let status = stmt
            .query_map(rusqlite::params_from_iter(ids.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let is_root: std::collections::HashMap<&str, bool> = status
            .iter()
            .map(|(id, root)| (id.as_str(), *root))
            .collect();
        let mut root_ids: Vec<&str> = Vec::new();
        let mut parent_ids: Vec<&str> = Vec::new();
        for id in ids {
            if is_root.get(id.as_str()).copied().unwrap_or(false) {
                root_ids.push(id.as_str());
            } else {
                parent_ids.push(id.as_str());
            }
        }
        let mut out: Vec<(String, u32)> = Vec::new();
        for (branch, members) in [
            ("root_session_id", root_ids),
            ("parent_session_id", parent_ids),
        ] {
            if members.is_empty() {
                continue;
            }
            let mut stmt = self
                .conn
                .prepare(&Self::sessions_child_counts_sql(branch, members.len()))?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(members.iter()), |r| {
                    Ok((r.get::<_, String>(0)?, i64_as_u32_sat(r.get(1)?)))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.extend(rows);
        }
        Ok(out)
    }

    /// `branch` is the lineage column; its `IS NOT NULL` term is what admits
    /// that column's partial index.
    fn sessions_child_counts_sql(branch: &str, ids: usize) -> String {
        let ph = vec!["?"; ids].join(",");
        format!(
            "SELECT {branch}, COUNT(*) FROM sessions \
             WHERE is_newest = 1 AND {branch} IS NOT NULL \
               AND {branch} IN ({ph}) \
             GROUP BY {branch}"
        )
    }

    /// Map a `sessions` row in the canonical column order shared by
    /// `sessions_list`/`sessions_get`/`sessions_get_many`/
    /// `sessions_get_by_artifact_ids` (V0008 + V0017 + V0029). The
    /// positional `get(N)` order MUST match the SELECT column list in every
    /// caller — a drift silently corrupts the mapping.
    fn map_session_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
        Ok(SessionRow {
            artifact_id: r.get(0)?,
            session_id: r.get(1)?,
            started_at: r.get(2)?,
            ended_at: r.get(3)?,
            message_count: i64_as_u32_sat(r.get::<_, i64>(4)?),
            first_user_prompt: r.get(5)?,
            source_relative: r.get(6)?,
            title: r.get(7)?,
            cwd: r.get(8)?,
            git_branch: r.get(9)?,
            files_read_count: i64_as_u32_sat(r.get::<_, i64>(10)?),
            files_edited_count: i64_as_u32_sat(r.get::<_, i64>(11)?),
            token_total: i64_as_u64_sat(r.get::<_, i64>(12)?),
            tool_calls: i64_as_u32_sat(r.get::<_, i64>(13)?),
            model: r.get(14)?,
            error_count: i64_as_u32_sat(r.get::<_, i64>(15)?),
            subagent_count: i64_as_u32_sat(r.get::<_, i64>(16)?),
            subagent_tokens: i64_as_u64_sat(r.get::<_, i64>(17)?),
            subagent_tool_calls: i64_as_u32_sat(r.get::<_, i64>(18)?),
            subagent_files_edited: i64_as_u32_sat(r.get::<_, i64>(19)?),
            subagent_launched_unstatted: i64_as_u32_sat(r.get::<_, i64>(20)?),
            project_key: r.get(21)?,
            repo_root: r.get(22)?,
            harness: r.get(23)?,
            cc_version: r.get(24)?,
            last_assistant_text: r.get(25)?,
            all_cwds: r.get(26)?,
            commit_count: i64_as_u32_sat(r.get::<_, i64>(27)?),
            user_turns: i64_as_u32_sat(r.get::<_, i64>(28)?),
            active_secs: r.get(29)?,
            substance: r.get(30)?,
            segment_of: r.get(31)?,
            segment_idx: r.get(32)?,
            evidence_json: r.get(33)?,
            parent_session_id: r.get(34)?,
            root_session_id: r.get(35)?,
            project_slug: r.get(36)?,
            continued_from_harness: r.get(37)?,
            continued_from_session_id: r.get(38)?,
        })
    }

    // --- Artifact snapshots (V0013, Track V) ----------------------------
    //
    // One row per *distinct* indexed revision of an artifact's source.
    // Appended by the indexer's `SnapshotCaptureHook` when the content hash
    // changes, then pruned to the newest N per artifact. Backs the
    // Versions/Diff timeline for corpora not under git (and the auto-mode
    // fallback for untracked files).

    /// The most recent snapshot's content hash for an artifact, or `None`
    /// when it has none yet. The capture hook short-circuits when this
    /// equals the incoming hash (a byte-identical reindex).
    pub fn snapshot_latest_hash(&self, artifact_id: &str) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT content_hash FROM artifact_snapshots
             WHERE artifact_id = ?1
             ORDER BY captured_at DESC, id DESC
             LIMIT 1",
        )?;
        let h = stmt
            .query_row(params![artifact_id], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(h)
    }

    /// Append a snapshot row for one revision.
    pub fn snapshot_insert(
        &mut self,
        artifact_id: &str,
        content_hash: &str,
        raw_source: &str,
        captured_at: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO artifact_snapshots
                (artifact_id, content_hash, raw_source, captured_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![artifact_id, content_hash, raw_source, captured_at],
        )?;
        Ok(())
    }

    /// Newest-first snapshot metadata (no `raw_source` body — the timeline
    /// list stays cheap) for an artifact, capped at `limit`.
    pub fn snapshot_list(&self, artifact_id: &str, limit: u32) -> Result<Vec<SnapshotMeta>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, content_hash, captured_at FROM artifact_snapshots
             WHERE artifact_id = ?1
             ORDER BY captured_at DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![artifact_id, limit as i64], |r| {
                Ok(SnapshotMeta {
                    id: r.get(0)?,
                    content_hash: r.get(1)?,
                    captured_at: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Verbatim source of one of `artifact_id`'s snapshots (`None` for another's row).
    pub fn snapshot_raw(&self, artifact_id: &str, id: i64) -> Result<Option<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT raw_source FROM artifact_snapshots WHERE id = ?1 AND artifact_id = ?2",
        )?;
        let raw = stmt
            .query_row(params![id, artifact_id], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(raw)
    }

    /// Prune all but the newest `keep` snapshots for an artifact. Returns
    /// the number of rows deleted.
    pub fn snapshot_prune(&mut self, artifact_id: &str, keep: u32) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM artifact_snapshots
             WHERE artifact_id = ?1
               AND id NOT IN (
                 SELECT id FROM artifact_snapshots
                 WHERE artifact_id = ?1
                 ORDER BY captured_at DESC, id DESC
                 LIMIT ?2
               )",
            params![artifact_id, keep as i64],
        )?;
        Ok(n)
    }

    /// Drop every snapshot for an artifact — called by the indexer's delete
    /// pass when the source file is unlinked. Returns rows deleted.
    pub fn snapshots_delete_for_artifact(&mut self, artifact_id: &str) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM artifact_snapshots WHERE artifact_id = ?1",
            params![artifact_id],
        )?;
        Ok(n)
    }

    // --- F3a relocate: moves intent log + id rekey ----------------------

    /// Append a moves INTENT row (`completed_at` NULL). Call BEFORE any FS
    /// rename or storage mutation so a crash mid-relocate still leaves a
    /// durable suppress signal for the old path.
    pub fn moves_insert_intent(
        &mut self,
        old_id: &str,
        new_id: &str,
        old_rel: &str,
        new_rel: &str,
        moved_at: i64,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO moves (old_id, new_id, old_rel, new_rel, moved_at, completed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
            params![old_id, new_id, old_rel, new_rel, moved_at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Stamp `completed_at` on one moves row (also done inside
    /// [`Self::cascade_relocate_doc`]; exposed for the abandon path).
    pub fn moves_mark_completed(&mut self, row_id: i64, completed_at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE moves SET completed_at = ?1 WHERE id = ?2",
            params![completed_at, row_id],
        )?;
        Ok(())
    }

    /// F3a — resolve a prior path or id through the moves log. Newest row
    /// wins, so a chain A→B then B→C is followed to completion (walk the
    /// chain, not just the latest single hop). Accepts either an old_id or
    /// an old_rel as `key`.
    ///
    /// Callers consult `moves` only after a live miss — the seed is a stale
    /// id/rel, and the walk aims for the live endpoint of the chain. Abandoned
    /// moves never took place and are skipped.
    pub fn moves_lookup(&self, key: &str) -> Result<Option<(String, String)>> {
        // Walk the chain (bounded) so A→B→C resolves A to C.
        // Seed: match either old_id or old_rel on the newest row.
        // Return seed's old_id so the cycle guard can treat the hop origin
        // as already visited (A→B then B→A must not ping-pong).
        let seed: Option<(String, String, String)> = self
            .conn
            .query_row(
                "SELECT old_id, new_id, new_rel FROM moves
                 WHERE (old_id = ?1 OR old_rel = ?1) AND completed_at IS NOT ?2
                 ORDER BY id DESC LIMIT 1",
                params![key, crate::relocate::MOVE_ABANDONED_AT],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((seed_old_id, mut cur_id, mut cur_rel)) = seed else {
            return Ok(None);
        };
        // Visited = hop origins we've already left (incl. the seed old_id).
        // When the next hop lands on a visited id, STOP at the CURRENT id
        // (breaks A↔B cycles without spinning 64 hops on the wrong end).
        let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
        visited.insert(seed_old_id);
        // Follow new_id → further moves (newest first per hop).
        for _ in 0..64 {
            let next: Option<(String, String)> = self
                .conn
                .query_row(
                    "SELECT new_id, new_rel FROM moves
                     WHERE old_id = ?1 AND completed_at IS NOT ?2
                     ORDER BY id DESC LIMIT 1",
                    params![cur_id, crate::relocate::MOVE_ABANDONED_AT],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match next {
                Some((nid, nrel)) if nid != cur_id => {
                    if visited.contains(&nid) {
                        break; // cycle — stay at current
                    }
                    visited.insert(cur_id.clone());
                    cur_id = nid;
                    cur_rel = nrel;
                }
                _ => break,
            }
        }
        Ok(Some((cur_id, cur_rel)))
    }

    /// Which documents each of these ids named between `from` and `until`, as
    /// `(asked id, id now)`. The inverse of [`Self::moves_names_of`], under the
    /// same rule: a name can be used again, so an id that is a document today
    /// may have been another one then. An id that never moved leads to itself.
    pub fn moves_named_between(
        &self,
        ids: &[String],
        from: i64,
        until: i64,
    ) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, new_id, moved_at FROM moves
             WHERE old_id = ?1 AND id > ?2 AND moved_at >= ?3 AND completed_at IS NOT ?4
             ORDER BY id LIMIT 1",
        )?;
        let mut leaves = |id: &str, after: i64, since: i64| {
            stmt.query_row(
                params![id, after, since, crate::relocate::MOVE_ABANDONED_AT],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
        };
        let mut out = Vec::new();
        for id in ids {
            let mut after = 0;
            for _ in 0..64 {
                let Some((row, mut now, moved_at)) = leaves(id, after, from)? else {
                    // Nothing left this name since: what has it now is meant.
                    out.push((id.clone(), id.clone()));
                    break;
                };
                // Row ids only go up, so a cycle ends by itself.
                let mut hop = row;
                for _ in 0..64 {
                    let Some((next, new_id, _)) = leaves(&now, hop, i64::MIN)? else {
                        break;
                    };
                    (hop, now) = (next, new_id);
                }
                out.push((id.clone(), now));
                if moved_at > until {
                    break;
                }
                after = row;
            }
        }
        Ok(out)
    }

    /// Every id the document that is now `id` has had, newest first, `id`
    /// itself included, each with the time in which it named THIS document. A
    /// name can be used again: `a` moves to `b`, then a new file is written at
    /// `a`. Only the row ids decide the order, and they only go down, so a
    /// cycle ends by itself. Abandoned moves never took place.
    pub fn moves_names_of(&self, id: &str) -> Result<Vec<DocName>> {
        // `new_id` has no index: the table has one row per move ever made.
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, old_id, new_id, moved_at FROM moves
             WHERE (old_id = ?1 OR new_id = ?1) AND id < ?2 AND completed_at IS NOT ?3
             ORDER BY id DESC LIMIT 1",
        )?;
        let mut left_before = self.conn.prepare_cached(
            "SELECT moved_at FROM moves
             WHERE old_id = ?1 AND id < ?2 AND completed_at IS NOT ?3
             ORDER BY id DESC LIMIT 1",
        )?;
        let mut out = Vec::new();
        let mut name = DocName {
            id: id.to_string(),
            from: None,
            until: None,
        };
        let mut before = i64::MAX;
        for _ in 0..64 {
            let last: Option<(i64, String, String, i64)> = stmt
                .query_row(
                    params![name.id, before, crate::relocate::MOVE_ABANDONED_AT],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            match last {
                // The document came here from another name.
                Some((row, old_id, new_id, moved_at)) if new_id == name.id && old_id != new_id => {
                    // Another document may have had this name before it came.
                    name.from = left_before
                        .query_row(
                            params![name.id, row, crate::relocate::MOVE_ABANDONED_AT],
                            |r| r.get(0),
                        )
                        .optional()?;
                    out.push(std::mem::replace(
                        &mut name,
                        DocName {
                            id: old_id,
                            from: None,
                            until: Some(moved_at),
                        },
                    ));
                    before = row;
                }
                // Another document left this name; this one was made after.
                Some((_, _, _, moved_at)) => {
                    name.from = Some(moved_at);
                    break;
                }
                None => break,
            }
        }
        out.push(name);
        Ok(out)
    }

    /// True when a delete of `old_rel` should be suppressed: an incomplete
    /// intent row, or a row completed within `grace_secs` (covers the
    /// watcher debounce window after a successful relocate).
    pub fn moves_suppresses_delete(
        &self,
        old_rel: &str,
        now_unix: i64,
        grace_secs: i64,
    ) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM moves
             WHERE old_rel = ?1
               AND (completed_at IS NULL
                    OR completed_at >= ?2)",
            params![old_rel, now_unix - grace_secs],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Incomplete intent rows (`completed_at IS NULL`), oldest first — the
    /// startup replay walk order.
    pub fn moves_list_incomplete(&self) -> Result<Vec<MoveRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, old_id, new_id, old_rel, new_rel, moved_at, completed_at
             FROM moves WHERE completed_at IS NULL ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(MoveRow {
                id: r.get(0)?,
                old_id: r.get(1)?,
                new_id: r.get(2)?,
                old_rel: r.get(3)?,
                new_rel: r.get(4)?,
                moved_at: r.get(5)?,
                completed_at: r.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| crate::Error::Storage(format!("moves_list_incomplete: {e}")))
    }

    /// F3a — re-key every artifact-referencing sqlite table from `old_id` to
    /// `new_id` (and `old_rel`→`new_rel` on path-keyed tables) in ONE
    /// transaction, and stamp the moves intent row completed. Mirrors
    /// [`Self::cascade_delete_doc`]'s table set but UPDATE instead of DELETE,
    /// plus `list_entries`, `atlas_snapshot_points`, and `excluded_files`
    /// (which the delete cascade deliberately skips or path-keys).
    ///
    /// UNIQUE-conflict strategy: `UPDATE OR IGNORE` then `DELETE` leftovers
    /// under the old key, so a row already present at `new_id` wins and the
    /// orphaned old-key row is dropped (prefer keeping destination state) —
    /// **except `list_entries`**, which uses `UPDATE OR REPLACE` so the live
    /// source entry (note/position/read_override) replaces a stale tombstone
    /// already at `new_id` (V0015 `idx_list_entries_dedupe`). Positions are
    /// not renumbered (a hole is fine; invariant #25).
    ///
    /// Returns the DISTINCT `list_id`s whose entries were rekeyed (for
    /// `list.updated` SSE after the move).
    pub fn cascade_relocate_doc(
        &mut self,
        old_id: &str,
        new_id: &str,
        old_rel: &str,
        new_rel: &str,
        moves_row_id: i64,
        completed_at: i64,
    ) -> Result<Vec<String>> {
        let tx = self.conn.transaction()?;

        // --- edges (both directions; PK is src,dst,kind) ---
        // Drop rows that would collide after the src rekey, then rekey.
        tx.execute(
            "DELETE FROM edges WHERE src_artifact = ?1 AND EXISTS (
                SELECT 1 FROM edges e2
                WHERE e2.src_artifact = ?2 AND e2.dst_artifact = edges.dst_artifact
                  AND e2.kind = edges.kind
             )",
            params![old_id, new_id],
        )?;
        tx.execute(
            "UPDATE edges SET src_artifact = ?2 WHERE src_artifact = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM edges WHERE dst_artifact = ?1 AND EXISTS (
                SELECT 1 FROM edges e2
                WHERE e2.dst_artifact = ?2 AND e2.src_artifact = edges.src_artifact
                  AND e2.kind = edges.kind
             )",
            params![old_id, new_id],
        )?;
        tx.execute(
            "UPDATE edges SET dst_artifact = ?2 WHERE dst_artifact = ?1",
            params![old_id, new_id],
        )?;

        // --- simple PK-on-artifact_id tables ---
        // doc_first_seen: rekey old→new; OR IGNORE on collision keeps the
        // destination's earlier first-seen (prefer keeping destination state).
        for table in [
            "corkboard",
            "pinned_memories",
            "memory_links_seeded",
            "doc_first_seen",
            "code_refs_docs",
            // v0.44 I1 — relocate preserves the vector, so it must keep the
            // record of which model produced it.
            "doc_embedding_model",
        ] {
            // memory_links + code_refs have composite PKs — handled below.
            tx.execute(
                &format!("UPDATE OR IGNORE {table} SET artifact_id = ?2 WHERE artifact_id = ?1"),
                params![old_id, new_id],
            )?;
            tx.execute(
                &format!("DELETE FROM {table} WHERE artifact_id = ?1"),
                params![old_id],
            )?;
        }

        // Follow-up work still owed moves with the document, path included. A
        // pass that has the document in hand right now is working under the old
        // id, so whatever it still writes is not the end of it: waiting.
        tx.execute(
            "UPDATE OR IGNORE index_follow_ups
             SET artifact_id = ?2, rel_path = ?3, waiting = 1
             WHERE artifact_id = ?1",
            params![old_id, new_id, new_rel],
        )?;
        tx.execute(
            "DELETE FROM index_follow_ups WHERE artifact_id = ?1",
            params![old_id],
        )?;

        // code_refs: PK (artifact_id, ordinal). `UPDATE OR IGNORE` keeps a row
        // already present at `new_id` (destination wins, same rule as every
        // table above), then the leftovers under the old key are dropped.
        // Relocate deliberately preserves the embedding without re-indexing
        // (invariant #27/F3), so nothing would ever regenerate these rows —
        // leaving them under the dead id makes `kb refs <new-id>` return empty
        // forever and renders as doc-rot.
        tx.execute(
            "UPDATE OR IGNORE code_refs SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM code_refs WHERE artifact_id = ?1",
            params![old_id],
        )?;

        // memory_links: PK (artifact_id, linked_kb)
        tx.execute(
            "UPDATE OR IGNORE memory_links SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM memory_links WHERE artifact_id = ?1",
            params![old_id],
        )?;

        // memory_verdicts: PK (artifact_id, project, verdict)
        tx.execute(
            "UPDATE OR IGNORE memory_verdicts SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM memory_verdicts WHERE artifact_id = ?1",
            params![old_id],
        )?;

        // artifact_snapshots: no unique on artifact_id alone — plain UPDATE.
        tx.execute(
            "UPDATE artifact_snapshots SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // CT-F1 memory_commits: PK is (memory_id, sha_full), so `artifact_id`
        // carries no uniqueness — a plain UPDATE can't collide (same shape as
        // `artifact_snapshots` above). Relocate never re-indexes (#27/F3), so
        // nothing would ever regenerate these rows; leaving them under the
        // dead capture id would strand the memory→commit join forever and
        // silently defeat the cascade/sweep registrations too (both key on
        // this same column).
        //
        // `memory_id` is deliberately NOT rekeyed: it names a memory that
        // usually lives in a DIFFERENT kb than the one being relocated here,
        // and artifact ids can collide across corpora (#7 v2 / #28 v2), so a
        // same-kb rewrite would be a guess that could corrupt another
        // corpus's claim. Same posture — and the same accepted limitation —
        // as `memory_recalls.memory_id`: relocating a MEMORY (as opposed to a
        // capture) leaves its citations attached to the old id.
        tx.execute(
            "UPDATE memory_commits SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // O3 `memory_recalls`: the recall ledger is DERIVED from this
        // capture's transcript at index time, so relocate never re-derives
        // it (same #27/F3 reason as `memory_commits` above). Its
        // `artifact_id` carries no uniqueness (the table's only index is on
        // `memory_id`/`session_id`; the PK is the recall FACT, not the
        // capture), so a plain UPDATE can't collide — identical shape to
        // `artifact_snapshots`. Without this rekey the `sessions` row moves
        // and the ledger doesn't: every capture-row read scopes through
        // `newest_capture_pred`, which compares the two artifact_ids, finds
        // no match, and hides the session's entire recall history
        // permanently — the counts behind the memory census and the FSRS
        // stability term silently go to zero. Live-serve rows
        // (`artifact_id LIKE 'served-%'`) don't match `?1` and are
        // correctly left alone.
        tx.execute(
            "UPDATE memory_recalls SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // sessions children first (convention FK on artifact_id_session), then
        // sessions PK itself.
        for table in ["session_decisions", "session_commits", "session_research"] {
            tx.execute(
                &format!(
                    "UPDATE OR IGNORE {table} SET artifact_id_session = ?2 \
                     WHERE artifact_id_session = ?1"
                ),
                params![old_id, new_id],
            )?;
            tx.execute(
                &format!("DELETE FROM {table} WHERE artifact_id_session = ?1"),
                params![old_id],
            )?;
        }
        // session_files: rekey session PK AND reverse target_artifact_id.
        tx.execute(
            "UPDATE OR IGNORE session_files SET artifact_id_session = ?2 \
             WHERE artifact_id_session = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM session_files WHERE artifact_id_session = ?1",
            params![old_id],
        )?;
        tx.execute(
            "UPDATE session_files SET target_artifact_id = ?2 \
             WHERE target_artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // PF-R1 (V0040) — `is_newest`/`session_id` are deliberately NOT
        // rekeyed here: this UPDATE only ever rewrites `artifact_id` (and
        // `source_relative` below), so the materialized newest-capture flag
        // rides the row through the relocate untouched, same as every other
        // un-mentioned column. `cascade_relocate_doc_preserves_is_newest_flag`
        // pins it.
        tx.execute(
            "UPDATE OR IGNORE sessions SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM sessions WHERE artifact_id = ?1",
            params![old_id],
        )?;
        // sessions also carries source_relative — rewrite when it matched.
        tx.execute(
            "UPDATE sessions SET source_relative = ?2 WHERE source_relative = ?1",
            params![old_rel, new_rel],
        )?;

        // reading_sections, history (nullable artifact_id) and reading_places.
        tx.execute(
            "UPDATE reading_sections SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "UPDATE history SET artifact_id = ?2 \
             WHERE artifact_id IS NOT NULL AND artifact_id = ?1",
            params![old_id, new_id],
        )?;
        // PK (artifact_id, user): the place in the moved document wins over one
        // left by an earlier file at the new path.
        tx.execute(
            "UPDATE OR REPLACE reading_places SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // list_entries: collect affected list_ids BEFORE rekey (for SSE).
        // UPDATE OR REPLACE: source live entry wins over a tombstone already
        // at new_id (UNIQUE idx_list_entries_dedupe); positions not renumbered.
        let mut list_ids: Vec<String> = {
            let mut stmt = tx.prepare_cached(
                "SELECT DISTINCT list_id FROM list_entries WHERE artifact_id = ?1",
            )?;
            let rows = stmt.query_map(params![old_id], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| crate::Error::Storage(format!("list_entries list_ids: {e}")))?
        };
        list_ids.sort();
        list_ids.dedup();
        tx.execute(
            "UPDATE OR REPLACE list_entries SET artifact_id = ?2 WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;

        // atlas_snapshot_points: PK (snapshot_id, artifact_id).
        tx.execute(
            "UPDATE OR IGNORE atlas_snapshot_points SET artifact_id = ?2 \
             WHERE artifact_id = ?1",
            params![old_id, new_id],
        )?;
        tx.execute(
            "DELETE FROM atlas_snapshot_points WHERE artifact_id = ?1",
            params![old_id],
        )?;

        // excluded_files: path PK, old_rel → new_rel exact match.
        tx.execute(
            "UPDATE OR IGNORE excluded_files SET path = ?2 WHERE path = ?1",
            params![old_rel, new_rel],
        )?;
        tx.execute(
            "DELETE FROM excluded_files WHERE path = ?1",
            params![old_rel],
        )?;

        // Stamp the intent row completed in the SAME transaction.
        tx.execute(
            "UPDATE moves SET completed_at = ?1 WHERE id = ?2",
            params![completed_at, moves_row_id],
        )?;

        tx.commit()?;
        Ok(list_ids)
    }

    // --- R2 delete cascade + orphan sweep -------------------------------

    /// R2 — the sqlite side of the per-artifact delete cascade. Prunes every
    /// table in [`CASCADE_STEPS`] whose mode-gate includes `mode`, inside ONE
    /// transaction (all-or-nothing across the sqlite tables; the lance doc +
    /// chunk rows are dropped separately and FIRST by the storage actor,
    /// mirroring the `DropKbData` ordering). The step list is data-driven by
    /// [`CASCADE_STEPS`] so the touched-table set cannot drift from what
    /// [`cascade_cleanup_tables`] reports and the golden test pins.
    ///
    /// Returns the `sessions` row count (so the caller emits `session.deleted`,
    /// preserving the pre-R2 SSE surface). `KeepUserData` skips the
    /// user-data tables (`history`, `reading_sections`, `reading_places`);
    /// everything else goes
    /// in both modes. `list_entries` is NOT touched by either mode — a deleted
    /// artifact's list entry survives as a read-time tombstone.
    pub fn cascade_delete_doc(
        &mut self,
        artifact_id: &str,
        mode: crate::cascade::CascadeMode,
    ) -> Result<CascadeDbOutcome> {
        let tx = self.conn.transaction()?;
        let mut out = CascadeDbOutcome::default();
        for step in CASCADE_STEPS {
            if !step.applies(mode) {
                continue;
            }
            match step.shape {
                // Table names come from the compile-time `CASCADE_STEPS`
                // const, never user input — the interpolation is injection-safe.
                DeleteShape::ByArtifactId => {
                    // PF-R1 (V0040) — the `sessions` step also carries the
                    // materialized `is_newest` flag: read the row's
                    // session_id BEFORE the delete (the row being removed
                    // may be its group's currently-flagged newest capture)
                    // so the group can be re-derived after.
                    let sessions_group: Option<(String, Option<String>)> =
                        if step.table == "sessions" {
                            tx.query_row(
                            "SELECT session_id, segment_of FROM sessions WHERE artifact_id = ?1",
                            params![artifact_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        } else {
                            None
                        };
                    let n = tx.execute(
                        &format!("DELETE FROM {} WHERE artifact_id = ?1", step.table),
                        params![artifact_id],
                    )?;
                    if step.table == "sessions" {
                        out.sessions_removed = n;
                        if let Some((sid, raw)) = sessions_group {
                            recompute_is_newest(&tx, &sid)?;
                            out.total_rows += drop_served_recalls_if_no_capture(&tx, &sid)?;
                            // V0045/seg1 — see `sessions_delete`.
                            if let Some(raw) = raw {
                                out.total_rows += drop_served_recalls_if_no_capture(&tx, &raw)?;
                            }
                        }
                    }
                    out.total_rows += n;
                }
                DeleteShape::ByArtifactIdSession => {
                    out.total_rows += tx.execute(
                        &format!("DELETE FROM {} WHERE artifact_id_session = ?1", step.table),
                        params![artifact_id],
                    )?;
                }
                DeleteShape::EdgesBothDirections => {
                    // Both directions: the deleted doc's outbound links AND the
                    // backlinks pointing at it are now orphaned (invariant: an
                    // explicit single-artifact delete cleans both immediately;
                    // the reconcile sweep only owns dead-`src` edges — see there).
                    out.total_rows += tx.execute(
                        "DELETE FROM edges WHERE src_artifact = ?1 OR dst_artifact = ?1",
                        params![artifact_id],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// R2 — reconcile orphan backstop. Given the set of artifact ids to KEEP
    /// (every live lance id, unioned with any X2-exempt ids by the caller),
    /// prune the sqlite dependent tables the pre-v0.24 delete path leaked —
    /// `edges` (by dead `src`), `corkboard`, `pinned_memories`,
    /// `history`, `reading_sections`, `reading_places` — of every row whose
    /// artifact id is NOT
    /// in `keep`. `list_entries` is excluded: an entry pointing at a deleted
    /// artifact is an intentional tombstone, not a leak. Cheap when clean: one
    /// `SELECT DISTINCT`
    /// scan + a set diff per table, and DELETEs only the genuine orphans.
    ///
    /// `sessions`/`artifact_snapshots`/`memory_links` are intentionally absent:
    /// the pre-R2 `process_delete` already cleaned those on unlink, so they
    /// never accumulated orphans (and sweeping `sessions` would have to reason
    /// about multi-capture, invariant #11 — out of scope for a leak backstop).
    /// Edges are swept by dead `src` only: a live-`src` → dead-`dst` edge is
    /// owned by `src`'s reindex (`record_edges` replaces the outbound set), so
    /// sweeping it would churn against edges the edge-record hook re-derives.
    pub fn sweep_orphans(
        &mut self,
        keep: &std::collections::HashSet<String>,
    ) -> Result<SweepOutcome> {
        let tx = self.conn.transaction()?;
        let mut out = SweepOutcome::default();
        for (table, col, extra_pred) in SWEEP_TABLES {
            // DISTINCT ids present in this table. `IS NOT NULL` is load-bearing
            // for `history` (its `artifact_id` is NULL on search rows, which
            // are not tied to any artifact and must NEVER be swept). The
            // registry's optional predicate (`memory_recalls`: skip live-serve
            // rows, which name no artifact) rides along in both the scan and
            // the DELETE below, so eligibility is decided identically in both
            // — a scan-only filter would let an ineligible row be counted as
            // swept when a chunked id collided with it.
            let elig = match extra_pred {
                Some(p) => format!("{col} IS NOT NULL AND {p}"),
                None => format!("{col} IS NOT NULL"),
            };
            let mut stmt =
                tx.prepare_cached(&format!("SELECT DISTINCT {col} FROM {table} WHERE {elig}"))?;
            let present: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            let orphans: Vec<String> = present
                .into_iter()
                .filter(|id| !keep.contains(id))
                .collect();
            if orphans.is_empty() {
                continue;
            }
            // Delete the orphans (chunked IN-list so the statement stays bounded;
            // orphan counts are small — just the leaked ids).
            let mut removed = 0usize;
            for chunk in orphans.chunks(500) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!("DELETE FROM {table} WHERE {col} IN ({placeholders}) AND {elig}");
                removed += tx.execute(&sql, rusqlite::params_from_iter(chunk.iter()))?;
            }
            out.total_rows += removed;
            match *table {
                "edges" => out.edges_removed += removed,
                "corkboard" => out.corkboard_removed += removed,
                _ => {}
            }
        }
        tx.commit()?;
        Ok(out)
    }
}

// --- R2 delete-cascade table registry ----------------------------------------

/// How one cascaded table finds the rows to drop.
#[derive(Clone, Copy)]
enum DeleteShape {
    /// `DELETE FROM <table> WHERE artifact_id = ?1`
    ByArtifactId,
    /// `DELETE FROM <table> WHERE artifact_id_session = ?1` (the session
    /// child tables key on the sessions PK, not `session_id`).
    ByArtifactIdSession,
    /// `DELETE FROM edges WHERE src_artifact = ?1 OR dst_artifact = ?1`
    EdgesBothDirections,
}

/// One artifact-referencing table the per-artifact cascade prunes.
struct CascadeStep {
    table: &'static str,
    shape: DeleteShape,
    /// `true` ⇒ pruned in BOTH modes. `false` ⇒ a user-data table that
    /// [`crate::cascade::CascadeMode::KeepUserData`] preserves (today:
    /// `history`, `reading_sections` and `reading_places`, mirrored on disk by
    /// the kept `.review` sidecar).
    keep_user_data_prunes: bool,
}

impl CascadeStep {
    fn applies(&self, mode: crate::cascade::CascadeMode) -> bool {
        matches!(mode, crate::cascade::CascadeMode::Full) || self.keep_user_data_prunes
    }
}

/// THE SINGLE SOURCE OF TRUTH for the per-artifact delete cascade's table set.
/// [`Db::cascade_delete_doc`] iterates this to build its transaction and
/// [`cascade_cleanup_tables`] projects it for the golden enumeration test —
/// so the two can never drift. Adding a new artifact-referencing table = one
/// entry here, which changes `cascade_cleanup_tables()` output and forces the
/// golden test's literal list to be updated consciously.
const CASCADE_STEPS: &[CascadeStep] = &[
    CascadeStep {
        table: "edges",
        shape: DeleteShape::EdgesBothDirections,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "corkboard",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "doc_first_seen",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    // v0.44 I1 — producer model of the stored vector; derived at index time.
    CascadeStep {
        table: "doc_embedding_model",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    // A document that left the index owes nothing.
    CascadeStep {
        table: "index_follow_ups",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "pinned_memories",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "memory_links",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "memory_links_seeded",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "artifact_snapshots",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    // DCB W1.A — code refs are DERIVED from the doc's bytes, never authored,
    // so `KeepUserData` must still drop them (same call `artifact_snapshots`
    // makes). Kept beside the other index-derived sibling tables.
    CascadeStep {
        table: "code_refs",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "code_refs_docs",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    // CT-F1 — `memory_commits` rows are DERIVED from a capture's own commit
    // trailers, never authored, so `KeepUserData` drops them too (the call
    // `code_refs`/`artifact_snapshots` make). The column is `artifact_id`
    // (the CAPTURE's id), not `memory_id`: deleting a capture retires the
    // claims that capture recorded; deleting the MEMORY is a different
    // lifecycle in (usually) a different kb, and is deliberately not
    // cascaded here — see the migration header.
    CascadeStep {
        table: "memory_commits",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    // O3 — `memory_recalls` is the capture's RECALL LEDGER: one row per
    // memory hit `kb-recall` injected into that capture's transcript,
    // derived at index time (never authored), so `KeepUserData` drops it
    // exactly like `memory_commits`/`code_refs` above. Its `artifact_id` is
    // the CAPTURE's own `sessions.artifact_id` (V0035's migration header),
    // so deleting a capture retires precisely the ledger rows that capture
    // wrote — including for a stale, superseded capture, whose rows are
    // invisible to reads but still occupy the table.
    //
    // WHY this had to be registered (the omission was silent): every read
    // of a capture row scopes through `newest_capture_pred`, which matches
    // `memory_recalls.artifact_id` against the session's CURRENT capture
    // id. So once `cascade_relocate_doc` rekeyed `sessions` without
    // rekeying this table, the session's entire recall ledger went
    // unreachable — from `/api/sessions/{sid}/recalls`, from
    // `/api/memory/recalled-by`, and from the counts feeding the memory
    // census and the FSRS stability term — while relocate never re-indexes,
    // so nothing regenerated it. Live-serve rows (`artifact_id LIKE
    // 'served-%'`) are untouched by this step: that prefix can never equal
    // a capture id (`sessions_delete`'s own doc relies on the same fact).
    CascadeStep {
        table: "memory_recalls",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "sessions",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "session_files",
        shape: DeleteShape::ByArtifactIdSession,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "session_decisions",
        shape: DeleteShape::ByArtifactIdSession,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "session_commits",
        shape: DeleteShape::ByArtifactIdSession,
        keep_user_data_prunes: true,
    },
    CascadeStep {
        table: "session_research",
        shape: DeleteShape::ByArtifactIdSession,
        keep_user_data_prunes: true,
    },
    // NB: `list_entries` is deliberately ABSENT. A reading-list entry whose
    // artifact was deleted must SURVIVE and render as a tombstone (derived at
    // read time from the missing lance doc — `routes/lists.rs`), so artifact
    // deletion never prunes list entries. They are removed only by explicit
    // user action (remove-entry / delete-list), never by the cascade or sweep.
    // User-data tables — kept by `KeepUserData`. `reading_sections` before
    // `history` so it's gone before its FK parent (robust even if the
    // `foreign_keys` pragma / ON DELETE CASCADE is ever off).
    CascadeStep {
        table: "reading_sections",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: false,
    },
    CascadeStep {
        table: "history",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: false,
    },
    CascadeStep {
        table: "reading_places",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: false,
    },
    // What the owner said about a memory comes back with it: a memory he set
    // aside, excluded and included again, is still set aside.
    CascadeStep {
        table: "memory_verdicts",
        shape: DeleteShape::ByArtifactId,
        keep_user_data_prunes: false,
    },
];

/// `(table, orphan-key column, extra predicate)` for the reconcile orphan
/// sweep — the exact set the pre-v0.24 `process_delete` leaked.
/// [`Db::sweep_orphans`] iterates this; [`sweep_cleanup_tables`] projects it
/// for the golden test. Adding a table = one entry here, which forces the
/// golden test's literal to be updated.
///
/// The third element is an ANDed SQL predicate restricting which rows are
/// even ELIGIBLE to be swept. It exists for `memory_recalls`, whose key
/// column holds two kinds of value: without it the `served-%` live-serve
/// rows — which name no capture at all and are aged out by
/// `memory_recalls_prune_served` under the history window, never by artifact
/// lifecycle — would classify as orphans on the very first reconcile and the
/// sweep would delete the entire live serve ledger. `None` = every non-NULL
/// row is eligible (the historical behaviour of every other entry).
const SWEEP_TABLES: &[(&str, &str, Option<&str>)] = &[
    ("edges", "src_artifact", None),
    ("corkboard", "artifact_id", None),
    ("pinned_memories", "artifact_id", None),
    ("reading_sections", "artifact_id", None),
    ("history", "artifact_id", None),
    ("reading_places", "artifact_id", None),
    ("memory_verdicts", "artifact_id", None),
    // v0.44 I1 — derived at index time; an orphan row is a leak.
    ("doc_embedding_model", "artifact_id", None),
    // Only waiting rows: one that is not waiting may belong to a document whose
    // lance row is about to be written.
    ("index_follow_ups", "artifact_id", Some("waiting = 1")),
    // DCB W1.A — derived rows; an orphan here is a leak, never a tombstone.
    ("code_refs", "artifact_id", None),
    ("code_refs_docs", "artifact_id", None),
    // CT-F1 — same class: derived from a capture that no longer exists.
    // Swept on `artifact_id` ONLY. `memory_id` is deliberately NOT a sweep
    // key: it names a memory in (usually) a DIFFERENT kb, so this kb's
    // `keep` set — every live lance id HERE — would classify every single
    // row as an orphan and wipe the table on the first reconcile.
    ("memory_commits", "artifact_id", None),
    // O3 — the capture's recall ledger, `artifact_id` = the CAPTURE's own
    // `sessions.artifact_id` (V0035): same class as `memory_commits` above,
    // so an orphan is a leak and IS reclaimed. Swept on `artifact_id` ONLY,
    // for the same cross-kb reason.
    //
    // The predicate is load-bearing, not decoration. `artifact_id` here is
    // OVERLOADED: capture rows hold a real artifact id, while live-serve
    // rows (`memory_recalls_append`, V0042) hold
    // `served-{session_id}-{ts}-{pos}` and are tied to NO artifact — `keep`
    // (every live lance id in THIS corpus) can never contain them, so an
    // unfiltered sweep would wipe the whole live serve ledger on the first
    // reconcile. Their lifecycle is `memory_recalls_prune_served` (the
    // history window), the same fact `sessions_delete`'s doc relies on when
    // it says the served prefix can never equal a capture id.
    (
        "memory_recalls",
        "artifact_id",
        Some("artifact_id NOT LIKE 'served-%'"),
    ),
    // `list_entries` deliberately absent — see the note in `CASCADE_STEPS`:
    // an entry pointing at a deleted artifact is an intentional tombstone,
    // not a leak, so the orphan sweep must never reclaim it.
];

/// R2 — the exact ordered list of sqlite tables [`Db::cascade_delete_doc`]
/// touches for `mode`. Projected from [`CASCADE_STEPS`] (the transaction's own
/// driver) so the golden test and the code can't diverge.
pub fn cascade_cleanup_tables(mode: crate::cascade::CascadeMode) -> Vec<&'static str> {
    CASCADE_STEPS
        .iter()
        .filter(|s| s.applies(mode))
        .map(|s| s.table)
        .collect()
}

/// R2 — the exact list of sqlite tables the reconcile orphan sweep prunes.
/// Projected from [`SWEEP_TABLES`] (the sweep's own driver).
pub fn sweep_cleanup_tables() -> Vec<&'static str> {
    SWEEP_TABLES.iter().map(|(t, _, _)| *t).collect()
}

// --- Row types ---------------------------------------------------------------

/// One row from the F3a `moves` intent log (V0032).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRow {
    pub id: i64,
    pub old_id: String,
    pub new_id: String,
    pub old_rel: String,
    pub new_rel: String,
    pub moved_at: i64,
    pub completed_at: Option<i64>,
}

/// One document the indexer owes follow-up work (`index_follow_ups`, V0051).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUpRow {
    pub artifact_id: String,
    /// Source-relative path, the id's pre-image.
    pub rel_path: String,
    /// The bytes the work is owed for.
    pub content_hash: String,
    /// Tries after the first one. Ignored when a row is written.
    pub retries: u32,
}

/// What [`Db::follow_ups_take`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowUpsTaken {
    pub rows: Vec<FollowUpRow>,
    /// Nobody has looked yet for documents an older binary left half done
    /// ([`Db::follow_ups_add_unfinished`]).
    pub check_due: bool,
}

/// R2 — result of [`Db::cascade_delete_doc`].
#[derive(Debug, Clone, Default)]
pub struct CascadeDbOutcome {
    /// Rows removed from the `sessions` table (>0 ⇒ caller emits
    /// `session.deleted`, preserving the pre-R2 SSE).
    pub sessions_removed: usize,
    /// Total sqlite rows removed across every cascaded table.
    pub total_rows: usize,
}

/// R2 — result of [`Db::sweep_orphans`].
#[derive(Debug, Clone, Default)]
pub struct SweepOutcome {
    /// Orphaned `edges` rows removed — a non-zero value bumps the index
    /// generation (edge-count / gallery inputs changed).
    pub edges_removed: usize,
    /// Orphaned `corkboard` rows removed — also a generation input.
    pub corkboard_removed: usize,
    /// Total sqlite rows removed across every swept table (for the summary log).
    pub total_rows: usize,
}

#[derive(Debug, Clone)]
pub struct SourceRow {
    /// Internal slug as stored in the DB (string form).
    pub raw_slug: String,
    /// Round-trippable parsed slug. Until we have a `SourceSlug::parse` for
    /// already-normalised strings, callers can use `raw_slug` directly.
    pub slug: SourceSlug,
    pub path: PathBuf,
    pub added_at_unix: i64,
    pub paused: bool,
}

/// One `excluded_files` row (X2): a durable per-file exclusion.
#[derive(Debug, Clone)]
pub struct ExclusionRow {
    /// Source-relative, forward-slash path (normalised at write time).
    pub path: String,
    pub excluded_at_unix: i64,
    pub note: Option<String>,
}

/// One `atlas_labels` row (W1.B): one ranked c-TF-IDF term for one atlas
/// cluster. Mirrors `kb_core::atlas_labels::TermScore` plus the storage
/// key (`cluster`, `rank`) and the write-time stamp (`computed_at`) — see
/// `Db::set_atlas_labels`/`Db::atlas_labels`.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasLabelRow {
    /// Atlas cluster id (matches the lance `atlas_cluster` i16 column).
    pub cluster: i16,
    /// 1-based rank within the cluster (score desc / term asc tiebreak).
    pub rank: i64,
    pub term: String,
    /// Term count within this cluster.
    pub tf: f64,
    /// Term count across ALL clusters.
    pub ft: f64,
    /// `tf * ln(1 + A/ft)`.
    pub score: f64,
    /// Unix seconds — caller-supplied at write time (no clock inside the
    /// deterministic `atlas_labels::compute` path).
    pub computed_at: i64,
}

/// How many atlas frames a kb retains. The time-lapse is a recent-drift
/// scrubber, not an archive: 24 frames is roughly a month of daily
/// recomputes, and each frame stores one row per artifact, so the bound is
/// what keeps the sidecar from growing with `corpus_size × recompute_count`.
pub const DEFAULT_ATLAS_FRAMES_KEEP: usize = 24;

/// Provenance of an atlas frame (`atlas_snapshots.provenance`).
///
/// `Recorded` is what the recompute/recluster path writes: the frame was
/// captured BY the run that produced those coordinates — first-hand.
///
/// `Reconstructed` (W3 T-d, written by
/// `atlas::backfill_reconstructed_frames`) is a frame derived AFTER the fact:
/// today's embeddings laid out over the doc subset that existed at a past
/// `mtime_unix` cut point. **It is not history.** kb retains no past layout
/// and no past embedding, so a true historical layout cannot be re-derived;
/// a reconstructed frame answers the weaker question "where would these docs
/// have sat, if I had run the atlas then, knowing what I know now". Every
/// surface that shows a frame MUST show this word — a time-lapse that can't
/// tell first-hand from reconstructed is a lie by omission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameProvenance {
    Recorded,
    Reconstructed,
}

impl FrameProvenance {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameProvenance::Recorded => "recorded",
            FrameProvenance::Reconstructed => "reconstructed",
        }
    }
}

/// The caller-supplied half of an atlas frame — everything that ISN'T
/// derived from the points themselves (`point_count`, `cluster_count` and
/// `coord_hash` are all computed by [`Db::atlas_frame_insert`]).
#[derive(Debug, Clone)]
pub struct NewAtlasFrame {
    /// Unix seconds, CALLER-SUPPLIED. No clock may enter the deterministic
    /// layout path (crates/kb-core/CLAUDE.md invariant #3), so the frame's
    /// timestamp is threaded in from the route handler exactly like
    /// `atlas_labels`' `computed_at`.
    pub created_at_unix: i64,
    /// Algorithm label — `"umap"` / `"pca"` (recompute) or `"recluster"`
    /// (k-means re-run over preserved coordinates).
    pub layout: String,
    pub provenance: FrameProvenance,
}

/// One `atlas_snapshots` row: the metadata of a single time-lapse frame.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasFrameRow {
    pub id: i64,
    pub created_at_unix: i64,
    pub point_count: i64,
    /// Distinct cluster ids in this frame. NOT comparable across frames —
    /// see [`atlas_frame_coord_hash`] and V0028's header on renumbering.
    pub cluster_count: i64,
    pub layout: String,
    /// sha256 hex of the frame's geometry — the dedup key.
    pub coord_hash: String,
    /// `"recorded"` | `"reconstructed"` (see [`FrameProvenance`]).
    pub provenance: String,
}

/// One `atlas_snapshot_points` row: where one artifact sat in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct AtlasFramePoint {
    pub artifact_id: String,
    pub x: f32,
    pub y: f32,
    /// Matches the lance `atlas_cluster` i16 **within this frame only**.
    /// `atlas::kmeans_lloyd` seeds centroids by array POSITION and reseeds
    /// empty clusters randomly, so cluster ids RENUMBER between frames: a
    /// time-lapse consumer must remap colours per frame rather than trust
    /// cluster identity across them.
    pub cluster: i16,
}

/// Deterministic sha256 (hex) over a frame's geometry: the id-sorted
/// `(artifact_id, x.to_bits(), y.to_bits(), cluster)` tuples, each field
/// length-delimited or fixed-width so no two distinct frames can collide by
/// concatenation.
///
/// Hashing the raw f32 BITS (not a formatted float) makes the comparison
/// exact — a recompute that reproduces bit-identical coordinates is not a
/// new frame, which is precisely the dedup [`Db::atlas_frame_insert`] wants.
/// Sorting by id makes the hash independent of the order the caller happened
/// to build the points in (the same canonicalisation `atlas::recompute_for_kb_with`
/// applies to its inputs).
pub fn atlas_frame_coord_hash(points: &[AtlasFramePoint]) -> String {
    use sha2::{Digest, Sha256};
    let mut idx: Vec<&AtlasFramePoint> = points.iter().collect();
    idx.sort_by(|a, b| a.artifact_id.cmp(&b.artifact_id));
    let mut h = Sha256::new();
    for p in idx {
        // Length prefix keeps ("ab","c") and ("a","bc") distinct.
        h.update((p.artifact_id.len() as u64).to_le_bytes());
        h.update(p.artifact_id.as_bytes());
        h.update(p.x.to_bits().to_le_bytes());
        h.update(p.y.to_bits().to_le_bytes());
        h.update(p.cluster.to_le_bytes());
    }
    // sha2 0.11's Output (hybrid-array) no longer implements LowerHex —
    // hex::encode is the same lowercase-hex rendering.
    hex::encode(h.finalize())
}

/// Shared prune body for [`Db::atlas_frame_insert`] (in-transaction) and
/// [`Db::atlas_frames_prune`]. Points go with their frame via the
/// `ON DELETE CASCADE` on `atlas_snapshot_points.snapshot_id`.
fn prune_atlas_frames(tx: &rusqlite::Transaction<'_>, keep: i64) -> Result<usize> {
    let n = tx.execute(
        "DELETE FROM atlas_snapshots WHERE id NOT IN (
             SELECT id FROM atlas_snapshots
             ORDER BY created_at_unix DESC, id DESC
             LIMIT ?1
         )",
        params![keep],
    )?;
    Ok(n)
}

#[derive(Debug, Clone)]
pub struct RunRow {
    pub id: String,
    pub source_slug: String,
    pub started_at_unix: i64,
    pub finished_at_unix: Option<i64>,
    pub ok_count: u32,
    pub err_count: u32,
}

#[derive(Debug, Clone)]
pub struct ErrorRow {
    pub id: String,
    pub kind: String,
    pub source_slug: String,
    pub path: PathBuf,
    pub message: String,
    pub content_hash: Option<String>,
    pub retry_count: u32,
    pub created_at_unix: i64,
}

/// CT-F5 — one `slo_snapshots` row: one indicator's reading at one run.
///
/// `indicator` and `status` are stored (and read back) as plain strings, not
/// as the `kb_core::slo` enums: the log must stay readable when an OLDER
/// binary reads rows a NEWER one wrote, so an unrecognised key renders as an
/// unknown row instead of failing the decode. Callers that need the typed
/// value go through `SloKey::parse` / `SloStatus::parse` and handle `None`.
///
/// `value` is `None` exactly when the indicator was `unknown` at that run —
/// the honest reading. It is never written as 0.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SloSnapshotRow {
    pub id: i64,
    pub taken_at_unix: i64,
    pub indicator: String,
    pub value: Option<f64>,
    pub target: Option<f64>,
    pub status: String,
}

/// DCB W1.A — one `code_refs_docs` row: the per-document extraction header,
/// written on EVERY extraction (including one that found nothing, so a
/// zero-ref doc stays distinguishable from an unscanned one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRefHeaderRow {
    pub artifact_id: String,
    /// The source's raw-bytes content hash at the LAST extraction (R14 —
    /// "hash at last extraction", not necessarily the doc's current bytes).
    pub doc_hash: String,
    /// Wall clock at the write that most recently CHANGED the extraction
    /// (R4). Advanced only when [`Db::record_code_refs`] returns `true`.
    pub extracted_at: i64,
    pub code_rev: Option<String>,
    pub ref_count: u32,
    pub group_count: u32,
    pub ungrouped_count: u32,
    pub truncated: bool,
}

/// DCB W1.A — one `code_refs` row. Every field is a HINT recorded from the
/// doc's own bytes; nothing here is a verdict about the repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRefRow {
    pub ordinal: u32,
    /// `kb_core::coderefs::CodeRefKind::as_str`.
    pub kind: String,
    pub raw_text: String,
    pub path_hint: Option<String>,
    pub line_start: Option<u32>,
    pub line_end: Option<u32>,
    pub line_spans: Option<String>,
    pub symbol_container: Option<String>,
    pub symbol_member: Option<String>,
    pub context: String,
    /// Space-joined identifier-shaped tokens.
    pub context_tokens: String,
    /// `None` = ungrouped (before the first `h2`/`h3`). No sentinel group row
    /// exists anywhere (R9).
    pub group_key: Option<String>,
    pub group_label: Option<String>,
    pub group_anchor: Option<String>,
    pub declared: bool,
}

/// DCB W1.A — header + its ordered rows: the unit both the per-doc route and
/// the cursor feed serve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRefDoc {
    pub header: CodeRefHeaderRow,
    pub refs: Vec<CodeRefRow>,
}

/// One row from `edges_from`. `depth` is the BFS hop count from the
/// query starting id (1 = direct neighbor). Used by `routes::graph`
/// to render the cross-artifact view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeRow {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    pub depth: u32,
}

/// Result of `history_record_open`. `id` is the visit's row id; the
/// SPA passes it back on subsequent scroll updates. `scroll_y` is the
/// prior saved scroll (0 for a brand-new visit). `is_new_visit` lets
/// the HTTP layer emit `history.recorded` SSE only on actual inserts
/// — bumps within the 30-minute gap are silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenResult {
    pub id: i64,
    pub scroll_y: i64,
    pub is_new_visit: bool,
    /// A website open only: since the previous website visit began, the place
    /// was moved on the reader surface or marked unread, so any scroll offset
    /// from before is out of date.
    pub place_moved: bool,
}

/// One row from `history_list`. The discriminator `kind` is one of
/// `"open"`, `"search"`, `"comment"`; the optional fields are populated
/// according to that kind. The route handler enriches with title /
/// comment-body snippets before serving to the SPA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    pub id: i64,
    pub kind: String,
    pub artifact_id: Option<String>,
    pub query: Option<String>,
    pub comment_id: Option<String>,
    pub scroll_y: i64,
    pub scroll_max: i64,
    /// Per-visit high-water mark: the furthest `scroll_y` ever
    /// observed on this row. Always >= `scroll_y`. Drives the SPA's
    /// sticky "fully read" indicator (V0007).
    pub scroll_y_max: i64,
    pub started_at_unix: i64,
    pub updated_at_unix: i64,
    /// GC-B5 — who opened this row: `Some("web")`, `Some("reader")` (the
    /// reader surface) or `Some("cli")` (an agent), or `None` for rows
    /// written before the `source` column existed (treated as "web" by
    /// callers). Only meaningful for `kind = 'open'`.
    pub source: Option<String>,
    /// v0.34 X1 — attribution username (lowercase). Empty string means a
    /// pre-multi-user row not yet rewritten by [`Db::identity_backfill`].
    pub user: String,
}

/// W2.10 — one `(day, kind)` aggregate from `history_counts_by_day`. `day` is
/// a UTC `YYYY-MM-DD` string; `kind` is `"open"`, `"search"`, or `"comment"`
/// (the same discriminator as [`HistoryRow::kind`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayKindCount {
    pub day: String,
    pub kind: String,
    pub count: i64,
}

/// Inbound per-section reading beacon row (RP-track). Cumulative per-visit
/// values mapped from the HTTP body; `reading_upsert_sections` max-merges
/// them so resent beacons / remounts can't double-count.
#[derive(Debug, Clone)]
pub struct SectionDwell {
    pub section_id: String,
    pub section_idx: i64,
    pub section_text: String,
    pub level: i64,
    pub words: i64,
    pub content_px: i64,
    pub dwell_ms: i64,
    pub enters: i64,
}

/// One section of a visit's resume baseline (seed-on-open). Only the fields
/// the runtime needs to restore its in-memory accumulators — text / words /
/// content_px are re-measured from the live DOM, not seeded.
#[derive(Debug, Clone)]
pub struct ReadingSeedSection {
    pub section_id: String,
    pub dwell_ms: i64,
    pub enters: i64,
}

/// A visit's reading resume baseline returned by `reading_state_for_visit`.
/// Zero/empty for a brand-new visit.
#[derive(Debug, Clone, Default)]
pub struct ReadingResume {
    pub active_ms: i64,
    pub last_section: Option<String>,
    pub sections: Vec<ReadingSeedSection>,
}

/// One row from the `shares` registry (V0004). Records everything `kb
/// share list`, `--update` (find-by-target), and `revoke` (undo exactly
/// what was created) need. Cloudflare-only fields (`cf_*`,
/// `pages_project`, `access_*`) are `None` for GitHub Pages shares and
/// `github_repo` is `None` for Cloudflare shares; `gate` is `None` when
/// the share is public (ungated).
/// One row from the `corkboard` table (V0005). Anchored artifacts in
/// the current kb. The HTTP layer joins with lance to project title /
/// folder / source_relative for the cross-kb list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorkboardRow {
    pub artifact_id: String,
    pub created_at_unix: i64,
}

/// One row from the `lists` table (V0015, RL-track). The list header;
/// roll-ups (entry counts, minutes) are computed at the HTTP layer from
/// the entries + lance + reading progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRow {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub pinned: bool,
    pub archived: bool,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

/// One row from the `list_entries` table (V0015). `anchor_json` is the
/// canonical `review::Anchor` JSON (`None` = whole artifact); decode at
/// the kb-core layer. `position` is the dense 0-based display index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntryRow {
    pub id: String,
    pub list_id: String,
    pub kb: String,
    pub artifact_id: String,
    pub anchor_json: Option<String>,
    pub note: Option<String>,
    pub position: i64,
    pub read_override: Option<String>,
    pub words: Option<i64>,
    pub anchor_stale: bool,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

/// One row from the `sessions` table (V0008 + V0017). Enrichment metadata
/// for one memory-session artifact (Claude Code transcript or similar).
/// The HTTP layer (`/api/sessions`) cross-references with lance to
/// project the title + memory_count and serves the merged response.
///
/// V0017 added the transcript-derived identity fields (`title`, `cwd`,
/// `git_branch`) and the file-activity counts; they are `Default`-able so a
/// non-session caller (or an old un-reindexed row) reads sane zero/None
/// values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionRow {
    pub artifact_id: String,
    pub session_id: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub message_count: u32,
    pub first_user_prompt: Option<String>,
    pub source_relative: String,
    /// aiTitle — the display name. `None` falls back to `first_user_prompt`.
    pub title: Option<String>,
    /// Modal working directory (the folder/project key, A1).
    pub cwd: Option<String>,
    /// First git branch the session ran on.
    pub git_branch: Option<String>,
    /// Count of files the session read.
    pub files_read_count: u32,
    /// Count of distinct files the session edited/wrote.
    pub files_edited_count: u32,
    /// V0018/S9 — total tokens (input + output) over assistant turns.
    pub token_total: u64,
    /// V0018/S9 — number of tool calls.
    pub tool_calls: u32,
    /// V0018/S9 — the model the session ran on.
    pub model: Option<String>,
    /// V0018/S9 — count of error tool-results (detected, not ground truth).
    pub error_count: u32,
    /// V0024/W0.2 — count of Agent/Task delegations that came back with real
    /// stats (a synchronous completion). See `subagent_launched_unstatted`
    /// for delegations that produced no numbers.
    pub subagent_count: u32,
    /// V0024/W0.2 — summed tokens over every completed-with-stats subagent.
    pub subagent_tokens: u64,
    /// V0024/W0.2 — summed tool-call counts over every completed-with-stats
    /// subagent.
    pub subagent_tool_calls: u32,
    /// V0024/W0.2 — summed edit-operation counts over every completed-with-
    /// stats subagent (detected, not ground truth).
    pub subagent_files_edited: u32,
    /// V0024/W0.2 — count of Agent/Task delegations with NO stats (an async
    /// stub, or any other agentId-bearing result missing `totalTokens`).
    /// Kept separate so a session that launched agents but got no numbers
    /// back never reads identically to a session that launched none.
    pub subagent_launched_unstatted: u32,
    /// V0029/P1 — the derived project key (`claude_project_slug(root)`).
    /// `None` when the derivation ladder found neither a resolved commit's
    /// repo root nor a cwd.
    pub project_key: Option<String>,
    /// V0029/P1 — the CONFIRMED git root behind `project_key` (ladder rung 2
    /// only — a rung-3 cwd-only key leaves this `None`).
    pub repo_root: Option<String>,
    /// V0029/R5 — the harness that produced this capture. `NOT NULL DEFAULT
    /// 'claude'` at the schema level: un-backfilled history is honestly
    /// Claude, never a NULL hole. See `kb_core::sessions::HARNESSES`.
    pub harness: String,
    /// V0029 — first non-empty top-level `version` field across the JSONL.
    pub cc_version: Option<String>,
    /// V0029/R3 — the closure quintuple: the session's last real assistant
    /// prose, head-capped at `LAST_ASSISTANT_TEXT_MAX_CHARS` (700 chars).
    pub last_assistant_text: Option<String>,
    /// V0029/P1 — JSON array of every distinct `cwd` the session visited.
    /// `None` when the session only ever touched one cwd (the plain `cwd`
    /// column already covers that case).
    pub all_cwds: Option<String>,
    /// V0029/P2 — count of `kind='commit'` rows this capture wrote to
    /// `session_commits` (push/tag excluded).
    pub commit_count: u32,
    /// V0029/P2 — the honest "real prompts" count (wrapper-skipping).
    pub user_turns: u32,
    /// V0029/R6/D4 — the honest ACTIVE duration in seconds (per-delta
    /// clamped sum).
    pub active_secs: i64,
    /// V0029/S1 — the deterministic triage enum
    /// (`"trivial"|"routine"|"substantive"`). `None` means un-backfilled —
    /// every reader MUST treat `None` as `"substantive"` (never hide
    /// un-backfilled history behind a husk filter).
    pub substance: Option<String>,
    /// V0045/seg1 — the raw (part-1) session id this capture is a
    /// continuation part of, from the adapter-meta line's `segmentOf`.
    /// `None` for every ordinary session AND for part 1 itself (part 1
    /// keeps the bare raw id and is never rewritten to add metadata).
    /// SURFACED, never scored, never joined on by a per-session read.
    pub segment_of: Option<String>,
    /// V0045/seg1 — 1-based part index from the adapter-meta line's
    /// `segmentIdx` (`None` for ordinary sessions and part 1).
    pub segment_idx: Option<i64>,
    /// V0046/IDEA3 — the closed-grammar check evidence a capture ran
    /// (`kb_core::sessions::checks::SessionEvidence` as JSON, versioned by its
    /// own `v`). `None` = not extracted (a pre-V0046 capture; `kb reindex`
    /// backfills). SURFACED, never scored: no reader sorts or filters on it.
    pub evidence_json: Option<String>,
    /// V0047 — lineage, SURFACED never scored: the parent session id of
    /// this capture's tree (`None` for a top-level session or an
    /// unstamped pre-V0047 capture). No reader sorts, filters or ranks
    /// on it (invariant #11).
    pub parent_session_id: Option<String>,
    /// V0047 — lineage, SURFACED never scored: the tree root's session id
    /// (`None` for a top-level session; roots are NOT self-referenced).
    pub root_session_id: Option<String>,
    /// V0047 — lineage, SURFACED never scored: the repo slug of the
    /// capture's working directory. `None` when the cwd is gone or not a
    /// directory (A3 may leave it NULL in that case).
    pub project_slug: Option<String>,
    /// V0048 — handoff lineage, SURFACED never scored: the harness
    /// (`"claude"` / `"omp"`) of the session this one continues, read from
    /// a `kb-handoff` marker on the first real prompt. `None` = not a
    /// handoff continuation (and every pre-V0048 capture).
    pub continued_from_harness: Option<String>,
    /// V0048 — handoff lineage: the continued session's id, paired with
    /// `continued_from_harness`.
    pub continued_from_session_id: Option<String>,
}

impl SessionRow {
    pub fn project_facts(&self) -> crate::sessions::ProjectFacts<'_> {
        crate::sessions::ProjectFacts {
            key: self.project_key.as_deref(),
            repo_root: self.repo_root.as_deref(),
            cwd: self.cwd.as_deref(),
            slug: self.project_slug.as_deref(),
        }
    }
}

/// V0047 — one `(session_id, parent, root, slug)` backfill item.
pub type BackfillTreeItem = (String, Option<String>, Option<String>, Option<String>);

/// One row from the `session_decisions` table (V0018/S9) — a steering moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDecisionRow {
    pub artifact_id_session: String,
    pub session_id: String,
    pub seq: i64,
    /// `"question" | "plan"`.
    pub kind: String,
    pub prompt: String,
    pub answer: Option<String>,
}

/// v0.44 F10 — one session's recall-coverage inputs (see
/// [`Db::sessions_recall_coverage`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallCoverageRow {
    pub session_id: String,
    /// V0045/seg1 — `COALESCE(segment_of, session_id)`: the logical session
    /// this capture belongs to. Turn sums are per-part (disjoint slices,
    /// additive); only the SESSION count and the live-registry exclusion
    /// (which knows the raw id) group by it.
    pub logical_id: String,
    /// The capture is a subagent's transcript (`root_session_id` set).
    pub is_subagent: bool,
    pub harness: String,
    pub user_turns: u64,
    pub landed_turns: u64,
    pub lost_turns: u64,
}

/// Per-folder rollup (P6) — the timeline-header stats for one working dir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderStats {
    pub cwd: String,
    pub count: i64,
    pub latest: i64,
    pub earliest: i64,
    pub edited_total: i64,
    pub token_total: i64,
}

/// Which sessions a search may answer with. The default keeps every one.
#[derive(Debug, Clone, Default)]
pub struct SessionScope {
    pub project: crate::sessions::ProjectFilter,
    /// The directory a session ran in: its whole path, or its last part.
    pub folder: Option<String>,
    /// A period, in unix seconds: `from` included, `until` not. A session is
    /// in it when its span, first to last activity, touches it.
    pub from: Option<i64>,
    pub until: Option<i64>,
    /// `sessions::HARNESSES` values; empty keeps every tool.
    pub harness: Vec<String>,
}

impl SessionScope {
    pub fn keeps_all(&self) -> bool {
        self.project.keeps_all()
            && self.folder.is_none()
            && self.from.is_none()
            && self.until.is_none()
            && self.harness.is_empty()
    }
}

/// V0053 — one capture as "who used the plan" reads it. SURFACED, never scored
/// (invariant #11).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionUsageRow {
    pub session_id: String,
    /// The session this one's tokens count to: the root of its tree, else the
    /// first part of its chain, else itself.
    pub root_id: String,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    pub harness: String,
    pub project_key: Option<String>,
    pub repo_root: Option<String>,
    pub cwd: Option<String>,
    pub active_at: i64,
    /// `None` = not counted yet.
    pub usage_json: Option<String>,
    pub project_slug: Option<String>,
}

impl SessionUsageRow {
    pub fn project_facts(&self) -> crate::sessions::ProjectFacts<'_> {
        crate::sessions::ProjectFacts {
            key: self.project_key.as_deref(),
            repo_root: self.repo_root.as_deref(),
            cwd: self.cwd.as_deref(),
            slug: self.project_slug.as_deref(),
        }
    }
}

/// One project's rollup over the newest captures of one corpus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStatsRow {
    pub project: crate::sessions::ProjectIdentity,
    pub count: i64,
    pub latest: i64,
    pub earliest: i64,
    pub edited_total: i64,
    pub token_total: i64,
    pub commit_total: i64,
    pub error_sessions: i64,
    pub active_secs_total: i64,
    /// Sessions per harness.
    pub harness_mix: std::collections::BTreeMap<String, i64>,
}

impl ProjectStatsRow {
    /// The same project in another corpus.
    pub fn add(&mut self, other: Self) {
        self.count += other.count;
        self.latest = self.latest.max(other.latest);
        self.earliest = self.earliest.min(other.earliest);
        self.edited_total += other.edited_total;
        self.token_total += other.token_total;
        self.commit_total += other.commit_total;
        self.error_sessions += other.error_sessions;
        self.active_secs_total += other.active_secs_total;
        for (harness, n) in other.harness_mix {
            *self.harness_mix.entry(harness).or_insert(0) += n;
        }
    }

    fn empty(project: crate::sessions::ProjectIdentity, started: i64) -> Self {
        ProjectStatsRow {
            project,
            count: 0,
            latest: started,
            earliest: started,
            edited_total: 0,
            token_total: 0,
            commit_total: 0,
            error_sessions: 0,
            active_secs_total: 0,
            harness_mix: Default::default(),
        }
    }
}

/// R9 — one `(cwd, kind, query)` research aggregate: how often a query was run
/// in a project, across how many sessions, and when last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchRollupRow {
    pub cwd: String,
    pub kind: String,
    pub query: String,
    pub count: i64,
    pub sessions: i64,
    pub latest: i64,
}

/// R9 — per-stage event + distinct-session counts for the activity funnel,
/// from the session_* tables (the `commented` stage is added route-side).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FunnelCounts {
    pub searched_events: i64,
    pub searched_sessions: i64,
    pub opened_events: i64,
    pub opened_sessions: i64,
    pub edited_events: i64,
    pub edited_sessions: i64,
    pub committed_events: i64,
    pub committed_sessions: i64,
}

/// BRIEF13 - `(session_id, harness, title)` of one id-prefix match.
pub type SessionIdPrefixRow = (String, String, Option<String>);

/// One row from the `session_commits` table (V0019/P5, resolution columns
/// V0025/W0.4) — a git action.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionCommitRow {
    pub artifact_id_session: String,
    pub session_id: String,
    pub seq: i64,
    /// `"commit" | "push" | "tag"`.
    pub kind: String,
    /// Transcript-detected sha (possibly short; best-effort).
    pub sha: Option<String>,
    /// Transcript-detected subject, or the capture-time resolved TRUE
    /// subject when `resolved` — kept even when resolution failed, so a
    /// rebased-away sha still shows a best-effort subject.
    pub subject: Option<String>,
    /// V0025 — `kb sessions capture`'s one `git show -s` per detected sha
    /// succeeded. `false` for every transcript-only row (old captures,
    /// imports, unresolvable shas) — never re-resolved retroactively.
    pub sha_full: Option<String>,
    pub repo_root: Option<String>,
    pub resolved: bool,
    pub author: Option<String>,
    pub parents: Option<i64>,
    /// Newline-joined `"Key: value"` trailer lines (see the V0025 migration
    /// comment for why this isn't JSON), `None` when resolution found none
    /// or never ran.
    pub trailers: Option<String>,
}

/// kb-code Wave 0 (W0.6) — one [`SessionCommitRow`] matched by
/// [`Db::session_commits_by_sha_prefix`], carrying the owning session's
/// NEWEST-capture `started_at`/`title`/`first_user_prompt` (co-located in the
/// same kb sqlite db, so no second round trip is needed to render a display
/// name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCommitMatch {
    pub commit: SessionCommitRow,
    pub started_at: i64,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    /// V0045/seg1 — the owning capture's `segment_of` (raw id of a segmented
    /// session's part 1; `None` for ordinary sessions and part 1 itself).
    pub segment_of: Option<String>,
}

/// V0045/seg1 — one part of a segmented session's chain, as resolved by
/// [`Db::sessions_chain`]. Part 1 (the bare raw id, never rewritten with
/// metadata) reads as `idx = 1`; later parts carry their stored
/// `segment_idx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentPart {
    pub session_id: String,
    pub artifact_id: String,
    pub idx: i64,
    pub started_at: i64,
    pub ended_at: i64,
    /// The stored `segment_of` (`None` for part 1 / an ordinary session).
    pub segment_of: Option<String>,
}

/// kb-code Wave 0 (W0.6) — one row of the `commit-map` bulk feed
/// ([`Db::session_commits_page`]): a [`SessionCommitRow`] (newest capture
/// only, #11) plus its owning session's `started_at`. Deliberately flat — no
/// title/lance resolution — since the bulk feed exists to be cheap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMapRow {
    pub commit: SessionCommitRow,
    pub started_at: i64,
}

/// One row from the `session_research` table (V0020/R4) — a research /
/// tool-usage signal (kb/web search, subagent, skill/MCP, plan presentation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionResearchRow {
    pub artifact_id_session: String,
    pub session_id: String,
    pub seq: i64,
    /// `kb_search | web | skill | subagent | plan_span | artifact_open`.
    pub kind: String,
    pub query: String,
}

/// One row from the `session_files` table (V0017) — a single file a session
/// touched, with the action and (when the path resolved under a kb mount)
/// the target corpus + artifact id for the bidirectional link (A4/A6/A7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFileRow {
    pub artifact_id_session: String,
    pub session_id: String,
    pub path: String,
    pub basename: String,
    /// `"read" | "write" | "edit"` (see `kb_core::sessions::FileAction`).
    pub action: String,
    pub in_corpus: bool,
    pub target_kb: Option<String>,
    pub target_artifact_id: Option<String>,
    /// V0026/W0.5 — `true` when this touch was recovered from a subagent's
    /// own sidecar transcript (`<session-id>/subagents/agent-*.jsonl`)
    /// rather than the main thread. The main-thread row always wins a
    /// `(path, action)` collision, so a row is never both.
    pub via_subagent: bool,
}

/// The primary key of a `session_files` row. The default sorts before every
/// row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFileKey {
    pub artifact_id_session: String,
    pub path: String,
    pub action: String,
}

/// Where a touched path leads: the three columns of a `session_files` row
/// that `sessions::resolve_corpus_path` computes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileLink {
    pub in_corpus: bool,
    pub target_kb: Option<String>,
    pub target_artifact_id: Option<String>,
}

/// A stored touch with what its link is computed from (`key.path` and `cwd`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFileLink {
    pub key: SessionFileKey,
    pub cwd: Option<String>,
    pub link: FileLink,
}

/// One id a document has had ([`Db::moves_names_of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocName {
    pub id: String,
    /// Before this another document had the id.
    pub from: Option<i64>,
    /// At this time the document moved away from the id.
    pub until: Option<i64>,
}

/// What the owner may say about a memory (`memory_verdicts`, V0056).
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS), ts(export))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryVerdictKind {
    /// A mark. It reaches no rank and no filter.
    Useful,
    /// Recall gives the memory to no agent, in no project.
    Wrong,
    /// Recall does not give it to the agents of one project.
    NotHere,
}

impl MemoryVerdictKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Useful => "useful",
            Self::Wrong => "wrong",
            Self::NotHere => "not_here",
        }
    }

    pub fn parse(said: &str) -> Option<Self> {
        [Self::Useful, Self::Wrong, Self::NotHere]
            .into_iter()
            .find(|kind| kind.as_str() == said)
    }
}

/// One verdict of the owner on one memory of this kb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryVerdictRow {
    pub artifact_id: String,
    /// Empty = everywhere. A name exactly when the verdict is `NotHere`.
    pub project: String,
    pub verdict: MemoryVerdictKind,
    pub note: Option<String>,
    pub by_name: String,
    /// Unix seconds of the first press.
    pub at: i64,
}

/// One row from the `memory_recalls` table (V0035, MI-W1.1; `used` V0037,
/// CT-C5) — one memory hit a `kb-recall` UserPromptSubmit hook injected into
/// a captured session, derived from the transcript's `Item::MemoryInjection`
/// items (see `kb_core::sessions::view::derive_memory_recalls`, the pure
/// parse this row is built from). No FK: `memory_kb`/`memory_id` are
/// best-effort, parsed out of the injected hit's free text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecallRow {
    pub memory_kb: String,
    pub memory_id: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    /// Unix secs — the enclosing Turn's `ts`, a close-but-not-exact proxy for
    /// the injection's own JSONL-line timestamp (`Item::MemoryInjection`
    /// carries no per-item ts).
    pub recalled_at: Option<i64>,
    /// This capture's `sessions.artifact_id` — the scoping key `replace`
    /// deletes/inserts by (mirrors `SessionFileRow::artifact_id_session`)
    /// AND the join key every multi-session read correlates against via
    /// `newest_capture_pred` to exclude a stale, superseded capture's rows.
    pub artifact_id: String,
    /// CT-C5 (V0037) — did a turn strictly after this hit's own turn
    /// explicitly name the memory (id or title)? See
    /// `kb_core::sessions::view::DerivedRecall::used` for the exact
    /// definition and caveats (explicit reference only). SURFACED for
    /// display (census); never read by any scoring path.
    pub used: bool,
    /// MR1 (V0040) — the hit's rank in the pack that injected it (1 = top),
    /// read from the `kb-recall/1` marker's `pos=` pair alone. `None` on a
    /// pre-MR1 capture, a fallback-only parse, or a mangled value; see
    /// `kb_core::sessions::view::DerivedRecall::pos` for why the hit's
    /// position in the transcript is deliberately not used as a substitute.
    /// SURFACED for display; never read by any scoring path.
    pub pos: Option<u32>,
}

/// One live serve for [`Db::memory_recalls_append`] (V0042). Not a capture
/// row: the append stamps `artifact_id`, `turn_id` (NULL), and `used` (0),
/// and stores `served_at` as `recalled_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedRecallRow {
    /// Kb the recalled memory lives in.
    pub memory_kb: String,
    /// Recalled memory's artifact id.
    pub memory_id: String,
    /// 1-based rank in the pack this serve returned.
    pub pos: u32,
    /// Served title. V0042; NULL on capture rows.
    pub title: String,
    /// Chars of the served title + summary. V0042; NULL on capture rows.
    pub injected_chars: u32,
    /// Unix seconds for the batch. Stored as `recalled_at`.
    pub served_at: i64,
}

/// A `memory_id`'s aggregate recall stats within one sessions-corpus kb's
/// `memory_recalls` table — the census/recall-enrichment read shape
/// (`memory_recalls_counts_for_ids`). A caller fanning out across every kb
/// (invariant #28) sums `count`/`used_count` and takes the max
/// `last_recalled_at` across the per-kb partials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecallCount {
    pub memory_id: String,
    pub count: u32,
    pub last_recalled_at: Option<i64>,
    /// CT-C5 (V0037) — how many of `count`'s rows have `used = true`
    /// (explicit reference in a later turn). Always `<= count`.
    pub used_count: u32,
    /// Capture rows within [`crate::triage::NEVER_USED_WINDOW_DAYS`] of now:
    /// the recalls a transcript was examined for. A live serve has `used = 0`
    /// only because nothing looked, so it is not counted. Undated rows are
    /// left out.
    pub checked_recent_count: u32,
}

/// MI-W4.2a — one `(memory_id, weeks-ago bucket)` count from
/// `memory_recalls_weekly_for_ids`. `weeks_ago` is already clamped to
/// `[0, MEMORY_RECALL_WEEKLY_BUCKETS - 1]` (bucket `N-1` is a "N-1+ weeks
/// ago" catch-all) — see that fn's doc comment for why the clamping happens
/// in SQL rather than here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecallWeeklyRow {
    pub memory_id: String,
    pub weeks_ago: i64,
    pub count: u32,
}

/// Width of the [`Storage::memory_recalls_weekly_for_ids`] histogram — 8
/// weeks (~2 months) is enough runway to see a rising/falling injection
/// trend on a sparkline without the query scanning unbounded history.
pub const MEMORY_RECALL_WEEKLY_BUCKETS: i64 = 8;

/// CT-B2 — one row of [`Db::memory_recalls_for_memory`]: one recalling
/// session, enriched with that session's own `title`/`first_user_prompt`
/// (the same display-name inputs `SessionOut`'s `display_name_of` ladder
/// consumes) so the `recalled-by` route/CLI/SPA need no second lookup.
/// `title`/`first_user_prompt` reflect the row's session's NEWEST capture —
/// see the fn's own doc comment for the correlated-newest-capture scoping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecalledByRow {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub recalled_at: Option<i64>,
    pub title: Option<String>,
    pub first_user_prompt: Option<String>,
    pub started_at: i64,
    /// The first part of the chain it is a later part of (V0045).
    pub segment_of: Option<String>,
    /// CT-C5 (V0037) — did the recalling session go on to explicitly
    /// reference this memory in a later turn? See `DerivedRecall::used` for
    /// the exact (deliberately conservative) semantics.
    pub used: bool,
    /// MR1 (V0040) — this hit's rank in the pack that injected it (1 =
    /// top), or `None` when the capture's marker didn't carry one. See
    /// `MemoryRecallRow::pos`.
    pub pos: Option<u32>,
}

/// CT-F1 — one row of the `memory_commits` table (V0038): "this commit
/// cited this memory", recovered from a `Kb-Memory:` commit trailer the
/// capture's own `git show` already resolved (see the migration's header for
/// why this earns its own table and why an EMPTY result is a non-signal).
/// Used verbatim as BOTH the write shape (`memory_commits_replace`) and the
/// read shape (`memory_commits_for_memory`) — unlike `memory_recalls` there
/// is no display-enrichment join to add, since `sha`/`subject`/`repo_root`
/// are carried on the row itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryCommitRow {
    /// The cited memory's 12-hex artifact id, verbatim from the trailer.
    pub memory_id: String,
    /// The citing commit's FULL sha (capture-time `git show`).
    pub sha_full: String,
    /// Short sha as the transcript detected it (display only).
    pub sha: Option<String>,
    pub subject: Option<String>,
    /// Which repo the sha lives in (`find_git_root` at capture time).
    pub repo_root: Option<String>,
    /// The session whose capture carried the trailer.
    pub session_id: String,
    /// That capture's `sessions.artifact_id` — this row's artifact-id
    /// lifecycle key (registered in all three id registries; see the
    /// migration header).
    pub artifact_id: String,
    /// When the row was DERIVED (indexer clock) — never a commit timestamp.
    pub recorded_at: i64,
}

/// One row's metadata from `artifact_snapshots` (V0013, Track V). The body
/// (`raw_source`) is fetched separately via `snapshot_raw` so the timeline
/// list stays cheap. `id` is the autoincrement row id, used as the
/// `index:<id>` version ref in `kb_core::versions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMeta {
    pub id: i64,
    pub content_hash: String,
    pub captured_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareRow {
    pub name: String,
    pub target: String,
    pub host: String,
    pub deployed_url: String,
    pub gate: Option<String>,
    pub cf_account_id: Option<String>,
    pub pages_project: Option<String>,
    pub cf_deployment_id: Option<String>,
    pub access_app_id: Option<String>,
    pub access_policy_id: Option<String>,
    pub github_repo: Option<String>,
    pub created_at_unix: i64,
    pub updated_at_unix: i64,
}

impl From<rusqlite::Error> for crate::Error {
    fn from(e: rusqlite::Error) -> Self {
        crate::Error::Storage(format!("sqlite: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn db() -> Db {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        let db = Db::open(&path).unwrap();
        // Leak the tempdir so the path stays valid for the test's lifetime.
        // (This is a unit test; cleanup is OS-level.)
        std::mem::forget(tmp);
        db
    }

    /// Guard against two branches shipping the same `VNNNN__*.sql` version
    /// under different filenames. Git merges that cleanly (no textual
    /// conflict) and `refinery::embed_migrations!` only explodes at runtime
    /// on a fresh DB — the V0031 incident that broke ~70 tests. Fail at
    /// compile-test time instead, naming both colliding files.
    #[test]
    fn migration_versions_are_unique_and_well_formed() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
        let entries =
            std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read migrations dir {dir}: {e}"));

        // version → first filename that claimed it
        let mut seen: HashMap<u32, String> = HashMap::new();
        let mut any = false;

        for entry in entries {
            let entry = entry.expect("read_dir entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".sql") {
                continue;
            }
            any = true;

            // V<digits>__<name>.sql — digits must be non-empty; name non-empty.
            let rest = name
                .strip_prefix('V')
                .and_then(|s| s.strip_suffix(".sql"))
                .unwrap_or("");
            let (ver_str, desc) = match rest.split_once("__") {
                Some(pair) => pair,
                None => panic!(
                    "migration filename {name:?} does not match V<digits>__<name>.sql \
                     (refinery would ignore or reject it)"
                ),
            };
            if ver_str.is_empty() || !ver_str.bytes().all(|b| b.is_ascii_digit()) || desc.is_empty()
            {
                panic!(
                    "migration filename {name:?} does not match V<digits>__<name>.sql \
                     (refinery would ignore or reject it)"
                );
            }
            let version: u32 = ver_str
                .parse()
                .unwrap_or_else(|_| panic!("migration version overflow in {name:?}"));

            if let Some(prior) = seen.get(&version) {
                panic!(
                    "duplicate migration version V{version}: {prior:?} and {name:?}. \
                     Two branches each adding the same VNNNN under different filenames \
                     merges clean in git and only fails at runtime when \
                     refinery::embed_migrations! loads a fresh DB (the V0031 incident)."
                );
            }
            seen.insert(version, name);
        }

        assert!(
            any,
            "no *.sql migrations found under {dir}; embed_migrations! would be empty"
        );
    }

    #[test]
    fn migrations_run_on_open() {
        let _ = db();
    }

    #[test]
    fn migrations_idempotent_on_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.db");
        let _db1 = Db::open(&path).unwrap();
        let _db2 = Db::open(&path).unwrap();
        // No panic = pass.
    }

    /// kb-sibling/1 — a volume forward-migrated by a NEWER binary must
    /// refuse to open, naming both epochs and the path. The history row is
    /// fabricated (migrations themselves are immutable) at
    /// `schema_epoch() + 1000`, a version no real migration will reach.
    // invariant:2 kb-sibling/1 schema-epoch boot refuse
    #[test]
    fn open_refuses_a_volume_whose_schema_epoch_is_ahead_of_this_binary() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        let ahead = schema_epoch() + 1_000;
        {
            let db = Db::open(&path).expect("first open migrates normally");
            db.conn
                .execute(
                    "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) \
                     VALUES (?1, 'from_a_newer_binary', '', '0')",
                    [ahead],
                )
                .unwrap();
        }
        let msg = match Db::open(&path) {
            Ok(_) => panic!("an ahead volume must refuse to open"),
            Err(e) => e.to_string(),
        };
        assert!(msg.contains("refusing to boot"), "{msg}");
        assert!(msg.contains(&format!("V{ahead}")), "{msg}");
        assert!(msg.contains(&format!("V{}", schema_epoch())), "{msg}");
        assert!(msg.contains("index.db"), "{msg}");
    }

    /// The passing case at EQUAL epoch — the normal steady-state boot (the
    /// volume the running binary itself migrated).
    #[test]
    fn open_proceeds_when_the_volume_epoch_equals_the_binary_epoch() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        let db = Db::open(&path).unwrap();
        assert_eq!(
            crate::sibling::volume_epoch(&db.conn).unwrap(),
            Some(schema_epoch()),
            "a freshly migrated volume sits exactly at the binary epoch"
        );
        drop(db);
        Db::open(&path).expect("re-opening at an equal epoch must boot");
    }

    #[test]
    fn upsert_source_and_list() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();

        let rows = db.list_sources().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].raw_slug, slug.as_str());
        assert_eq!(rows[0].path, PathBuf::from("/tmp/canon"));
        assert_eq!(rows[0].added_at_unix, 1700000000);
        assert!(!rows[0].paused);

        // GC-F3 — added_at ties break slug-ascending, not insertion order
        // (zeta is inserted before alpha but lists after it).
        let zeta = SourceSlug::from_path(Path::new("/tmp/zeta"));
        let alpha = SourceSlug::from_path(Path::new("/tmp/alpha"));
        db.upsert_source(&zeta, Path::new("/tmp/zeta"), 1700000000)
            .unwrap();
        db.upsert_source(&alpha, Path::new("/tmp/alpha"), 1700000000)
            .unwrap();
        let slugs: Vec<String> = db
            .list_sources()
            .unwrap()
            .into_iter()
            .map(|r| r.raw_slug)
            .collect();
        assert_eq!(slugs, ["tmp-alpha", "tmp-canon", "tmp-zeta"]);
    }

    #[test]
    fn upsert_source_idempotent() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000999)
            .unwrap();
        let rows = db.list_sources().unwrap();
        assert_eq!(rows.len(), 1);
        // First write wins on added_at; ON CONFLICT updates only path.
        assert_eq!(rows[0].added_at_unix, 1700000000);
    }

    #[test]
    fn pause_unpause_source() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        db.set_source_paused(&slug, true).unwrap();
        assert!(db.list_sources().unwrap()[0].paused);
        db.set_source_paused(&slug, false).unwrap();
        assert!(!db.list_sources().unwrap()[0].paused);
    }

    #[test]
    fn exclusion_add_list_remove_roundtrip() {
        let mut db = db();
        // Add is idempotent — the second insert reports false and the
        // original excluded_at/note win.
        assert!(db
            .add_exclusion("sub/drop.html", 1_700_000_000, Some("noisy"))
            .unwrap());
        assert!(!db
            .add_exclusion("sub/drop.html", 1_700_009_999, None)
            .unwrap());
        assert!(db.add_exclusion("later.md", 1_700_000_500, None).unwrap());

        let rows = db.list_exclusions().unwrap();
        assert_eq!(rows.len(), 2);
        // Newest first.
        assert_eq!(rows[0].path, "later.md");
        assert_eq!(rows[1].path, "sub/drop.html");
        assert_eq!(rows[1].excluded_at_unix, 1_700_000_000, "first write wins");
        assert_eq!(rows[1].note.as_deref(), Some("noisy"));

        assert!(db.remove_exclusion("sub/drop.html").unwrap());
        assert!(!db.remove_exclusion("sub/drop.html").unwrap(), "gone");
        assert_eq!(db.list_exclusions().unwrap().len(), 1);
    }

    // --- Atlas labels (W1.B, V0027) ---------------------------------------

    fn label_row(cluster: i16, rank: i64, term: &str) -> AtlasLabelRow {
        AtlasLabelRow {
            cluster,
            rank,
            term: term.to_string(),
            tf: rank as f64,
            ft: rank as f64 * 2.0,
            score: rank as f64 * 0.5,
            computed_at: 1_700_000_000,
        }
    }

    #[test]
    fn atlas_labels_migration_smoke_empty_table_on_fresh_db() {
        // V0027 must create the table even with zero rows ever written.
        let db = db();
        assert_eq!(db.atlas_labels().unwrap(), Vec::<AtlasLabelRow>::new());
    }

    #[test]
    fn atlas_labels_set_then_get_roundtrips_ordered_by_cluster_then_rank() {
        let mut db = db();
        db.set_atlas_labels(&[
            label_row(1, 2, "second"),
            label_row(0, 1, "alpha"),
            label_row(1, 1, "first"),
        ])
        .unwrap();

        let rows = db.atlas_labels().unwrap();
        assert_eq!(rows.len(), 3);
        // ORDER BY cluster, rank — independent of insertion order.
        assert_eq!(
            (rows[0].cluster, rows[0].rank, rows[0].term.as_str()),
            (0, 1, "alpha")
        );
        assert_eq!(
            (rows[1].cluster, rows[1].rank, rows[1].term.as_str()),
            (1, 1, "first")
        );
        assert_eq!(
            (rows[2].cluster, rows[2].rank, rows[2].term.as_str()),
            (1, 2, "second")
        );
        assert_eq!(rows[0].computed_at, 1_700_000_000);
    }

    #[test]
    fn atlas_labels_set_replaces_the_whole_table() {
        let mut db = db();
        db.set_atlas_labels(&[label_row(0, 1, "old-a"), label_row(0, 2, "old-b")])
            .unwrap();
        assert_eq!(db.atlas_labels().unwrap().len(), 2);

        // A fresh recompute's label set fully replaces the prior one — no
        // stale rows from a cluster that no longer exists survive.
        db.set_atlas_labels(&[label_row(5, 1, "new-only")]).unwrap();
        let rows = db.atlas_labels().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cluster, 5);
        assert_eq!(rows[0].term, "new-only");
    }

    #[test]
    fn atlas_labels_set_empty_clears_the_table() {
        let mut db = db();
        db.set_atlas_labels(&[label_row(0, 1, "a")]).unwrap();
        assert_eq!(db.atlas_labels().unwrap().len(), 1);
        db.set_atlas_labels(&[]).unwrap();
        assert!(db.atlas_labels().unwrap().is_empty());
    }

    // --- Atlas frames / time-lapse (W3 T-a, V0028) ------------------------

    fn frame_point(id: &str, x: f32, y: f32, cluster: i16) -> AtlasFramePoint {
        AtlasFramePoint {
            artifact_id: id.to_string(),
            x,
            y,
            cluster,
        }
    }

    fn new_frame(at: i64) -> NewAtlasFrame {
        NewAtlasFrame {
            created_at_unix: at,
            layout: "umap".into(),
            provenance: FrameProvenance::Recorded,
        }
    }

    #[test]
    fn atlas_frames_migration_smoke_empty_tables_on_fresh_db() {
        // V0028 must create both tables even with zero frames ever written —
        // and a fresh kb HAS zero frames: the time-lapse starts blind because
        // no past layout is recoverable.
        let db = db();
        assert!(db.atlas_frames(100).unwrap().is_empty());
        assert!(db.atlas_frame_points(1).unwrap().is_empty());
    }

    #[test]
    fn atlas_frame_insert_roundtrips_points_and_derives_counts() {
        let mut db = db();
        let pts = vec![
            frame_point("b", 0.25, 0.5, 1),
            frame_point("a", 0.0, 1.0, 0),
            frame_point("c", 1.0, 0.75, 1),
        ];
        let id = db
            .atlas_frame_insert(&new_frame(1_700_000_000), &pts)
            .unwrap();
        let id = id.expect("first frame must insert");

        let frames = db.atlas_frames(10).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].id, id);
        assert_eq!(frames[0].point_count, 3);
        // Two distinct cluster ids (0 and 1) — derived, not caller-supplied.
        assert_eq!(frames[0].cluster_count, 2);
        assert_eq!(frames[0].layout, "umap");
        assert_eq!(frames[0].provenance, "recorded");
        assert_eq!(frames[0].coord_hash, atlas_frame_coord_hash(&pts));

        // Read-back is id-sorted (the hash order), and f32 survives the REAL
        // round-trip bit-exactly.
        let back = db.atlas_frame_points(id).unwrap();
        assert_eq!(
            back,
            vec![
                frame_point("a", 0.0, 1.0, 0),
                frame_point("b", 0.25, 0.5, 1),
                frame_point("c", 1.0, 0.75, 1),
            ]
        );
        assert_eq!(atlas_frame_coord_hash(&back), frames[0].coord_hash);
    }

    #[test]
    fn atlas_frame_insert_skips_an_unchanged_recompute() {
        let mut db = db();
        let pts = vec![frame_point("a", 0.1, 0.2, 0)];
        assert!(db
            .atlas_frame_insert(&new_frame(1_700_000_000), &pts)
            .unwrap()
            .is_some());
        // Same geometry, later clock, different layout label: still not a
        // frame — a recompute that changed nothing is not a frame.
        let mut later = new_frame(1_700_009_999);
        later.layout = "pca".into();
        assert_eq!(db.atlas_frame_insert(&later, &pts).unwrap(), None);
        assert_eq!(db.atlas_frames(10).unwrap().len(), 1);

        // A single moved point IS a frame.
        let moved = vec![frame_point("a", 0.1, 0.2000001, 0)];
        assert!(db
            .atlas_frame_insert(&new_frame(1_700_010_000), &moved)
            .unwrap()
            .is_some());
        assert_eq!(db.atlas_frames(10).unwrap().len(), 2);

        // ...and so is a cluster RENUMBER at identical coordinates (the
        // renumbering caveat is real drift as far as the dedup is concerned).
        let renumbered = vec![frame_point("a", 0.1, 0.2000001, 7)];
        assert!(db
            .atlas_frame_insert(&new_frame(1_700_010_001), &renumbered)
            .unwrap()
            .is_some());
        assert_eq!(db.atlas_frames(10).unwrap().len(), 3);
    }

    #[test]
    fn atlas_frame_insert_prunes_to_the_keep_bound_and_cascades_points() {
        let mut db = db();
        let total = DEFAULT_ATLAS_FRAMES_KEEP + 5;
        let mut ids = Vec::new();
        for i in 0..total {
            let pts = vec![frame_point("a", i as f32 / 1000.0, 0.5, 0)];
            ids.push(
                db.atlas_frame_insert(&new_frame(1_700_000_000 + i as i64), &pts)
                    .unwrap()
                    .expect("each distinct geometry is a frame"),
            );
        }
        let frames = db.atlas_frames(1000).unwrap();
        assert_eq!(frames.len(), DEFAULT_ATLAS_FRAMES_KEEP);
        // Newest first, and the oldest 5 are gone.
        assert_eq!(frames[0].id, ids[total - 1]);
        assert_eq!(frames[DEFAULT_ATLAS_FRAMES_KEEP - 1].id, ids[5]);
        // Their points went with them (ON DELETE CASCADE).
        assert!(db.atlas_frame_points(ids[0]).unwrap().is_empty());
        assert_eq!(db.atlas_frame_points(ids[5]).unwrap().len(), 1);
    }

    #[test]
    fn atlas_frames_prune_is_explicit_and_cascades() {
        let mut db = db();
        let mut ids = Vec::new();
        for i in 0..4 {
            let pts = vec![frame_point("a", i as f32, 0.0, 0)];
            ids.push(
                db.atlas_frame_insert(&new_frame(1_700_000_000 + i), &pts)
                    .unwrap()
                    .unwrap(),
            );
        }
        assert_eq!(db.atlas_frames_prune(2).unwrap(), 2);
        let frames = db.atlas_frames(10).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].id, ids[3]);
        assert!(db.atlas_frame_points(ids[0]).unwrap().is_empty());
        assert_eq!(db.atlas_frame_points(ids[3]).unwrap().len(), 1);
        // Idempotent: pruning again to the same bound deletes nothing.
        assert_eq!(db.atlas_frames_prune(2).unwrap(), 0);
    }

    #[test]
    fn atlas_frame_coord_hash_is_order_independent_and_field_delimited() {
        let a = vec![frame_point("a", 0.1, 0.2, 0), frame_point("b", 0.3, 0.4, 1)];
        let reversed = vec![frame_point("b", 0.3, 0.4, 1), frame_point("a", 0.1, 0.2, 0)];
        assert_eq!(
            atlas_frame_coord_hash(&a),
            atlas_frame_coord_hash(&reversed)
        );

        // Length-prefixing: ("ab","c") and ("a","bc") must not collide.
        let split1 = vec![
            frame_point("ab", 0.0, 0.0, 0),
            frame_point("c", 0.0, 0.0, 0),
        ];
        let split2 = vec![
            frame_point("a", 0.0, 0.0, 0),
            frame_point("bc", 0.0, 0.0, 0),
        ];
        assert_ne!(
            atlas_frame_coord_hash(&split1),
            atlas_frame_coord_hash(&split2)
        );

        // Empty frame hashes stably (sha256 of nothing) rather than panicking.
        assert_eq!(atlas_frame_coord_hash(&[]), atlas_frame_coord_hash(&[]));
    }

    #[test]
    fn run_lifecycle() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();

        let run = db.start_run(&slug, 1700000100).unwrap();
        let last = db.last_run_for_source(&slug).unwrap().unwrap();
        assert_eq!(last.id, run.as_str());
        assert!(last.finished_at_unix.is_none());
        assert_eq!(last.ok_count, 0);

        db.finish_run(&run, 5, 1, 1700000200).unwrap();
        let last = db.last_run_for_source(&slug).unwrap().unwrap();
        assert_eq!(last.finished_at_unix, Some(1700000200));
        assert_eq!(last.ok_count, 5);
        assert_eq!(last.err_count, 1);
    }

    fn run_count(db: &Db, slug: &SourceSlug) -> u32 {
        db.conn
            .query_row(
                "SELECT COUNT(*) FROM index_runs WHERE source_slug = ?1",
                params![slug.as_str()],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn index_runs_stay_bounded_and_keep_the_newest() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        let other = SourceSlug::from_path(Path::new("/tmp/other"));
        for (s, p) in [(&slug, "/tmp/canon"), (&other, "/tmp/other")] {
            db.upsert_source(s, Path::new(p), 1_700_000_000).unwrap();
        }
        let untouched = db.start_run(&other, 1).unwrap();

        // Four runs per second: of the runs that share the newest second, the
        // one inserted first is the one shown.
        let mut first_of_second = None;
        for i in 0..i64::from(INDEX_RUNS_KEPT) * 2 {
            let run = db.start_run(&slug, 1_700_000_000 + i / 4).unwrap();
            if i % 4 == 0 {
                first_of_second = Some(run);
            }
            assert!(run_count(&db, &slug) <= INDEX_RUNS_KEPT);
        }
        let newest = first_of_second.unwrap();
        assert_eq!(run_count(&db, &slug), INDEX_RUNS_KEPT);
        let last = db.last_run_for_source(&slug).unwrap().unwrap();
        assert_eq!(last.id, newest.as_str());

        // A clock that steps back opens a run older than all that are kept.
        // The newest run survives it.
        let stale = db.start_run(&slug, 5).unwrap();
        db.finish_run(&stale, 1, 0, 6).unwrap();
        let last = db.last_run_for_source(&slug).unwrap().unwrap();
        assert_eq!(last.id, newest.as_str());

        // Another source's runs are not counted or pruned.
        let last = db.last_run_for_source(&other).unwrap().unwrap();
        assert_eq!(last.id, untouched.as_str());
    }

    /// A database from before the bound drains in steps, never in one write.
    #[test]
    fn index_runs_backlog_drains_in_bounded_steps() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1_700_000_000)
            .unwrap();
        let backlog = INDEX_RUNS_KEPT + INDEX_RUNS_PRUNE_MAX * 3;
        for i in 0..backlog {
            db.conn
                .execute(
                    "INSERT INTO index_runs (id, source_slug, started_at) VALUES (?1, ?2, ?3)",
                    params![format!("old-{i}"), slug.as_str(), i],
                )
                .unwrap();
        }
        let mut before = backlog;
        for i in 0..5i64 {
            let run = db.start_run(&slug, 1_700_000_000 + i).unwrap();
            let after = run_count(&db, &slug);
            assert!(before + 1 - after <= INDEX_RUNS_PRUNE_MAX);
            before = after;
            let last = db.last_run_for_source(&slug).unwrap().unwrap();
            assert_eq!(last.id, run.as_str());
        }
        assert_eq!(before, INDEX_RUNS_KEPT);
    }

    #[test]
    fn record_error_dedup_by_path_hash() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        let p = Path::new("/tmp/canon/bad.html");

        db.record_error("parse", &slug, p, "syntax", Some("h1"), 1700000100)
            .unwrap();
        db.record_error("parse", &slug, p, "syntax retry", Some("h1"), 1700000200)
            .unwrap();
        db.record_error("parse", &slug, p, "syntax retry 2", Some("h1"), 1700000300)
            .unwrap();

        let open = db.list_open_errors().unwrap();
        assert_eq!(open.len(), 1, "same (path, hash) tuple = single error row");
        assert_eq!(open[0].retry_count, 2, "two bumps → retry_count = 2");
        assert_eq!(open[0].message, "syntax retry 2");
    }

    #[test]
    fn record_error_separate_when_hash_differs() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        let p = Path::new("/tmp/canon/changing.html");

        let id1 = db
            .record_error("parse", &slug, p, "v1 broken", Some("h1"), 1700000100)
            .unwrap();
        let id2 = db
            .record_error("parse", &slug, p, "v2 broken", Some("h2"), 1700000100)
            .unwrap();
        let open = db.list_open_errors().unwrap();
        assert_eq!(open.len(), 2, "different content hashes = different errors");
        // GC-F3 — same created_at: the tie breaks id-ascending (ErrorId is a
        // random token, so insertion order and id order are independent).
        let mut want = [id1.as_str().to_string(), id2.as_str().to_string()];
        want.sort();
        let got: Vec<&str> = open.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(got, want, "created_at tie must resolve id-ascending");
    }

    #[test]
    fn clear_errors_when_content_changes() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        let p = Path::new("/tmp/canon/x.html");

        db.record_error("parse", &slug, p, "broken", Some("oldh"), 1700000100)
            .unwrap();
        let cleared = db.clear_errors_for_path_hash(p, "newh").unwrap();
        assert_eq!(cleared, 1);
        assert!(db.list_open_errors().unwrap().is_empty());
    }

    #[test]
    fn dismiss_error_marks_closed() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        let p = Path::new("/tmp/canon/x.html");
        let id = db
            .record_error("parse", &slug, p, "x", None, 1700000100)
            .unwrap();
        db.dismiss_error(&id).unwrap();
        assert!(db.list_open_errors().unwrap().is_empty());
    }

    #[test]
    fn retry_count_returns_current_value() {
        let mut db = db();
        let slug = SourceSlug::from_path(Path::new("/tmp/canon"));
        db.upsert_source(&slug, Path::new("/tmp/canon"), 1700000000)
            .unwrap();
        let p = Path::new("/tmp/canon/x.html");
        assert_eq!(db.retry_count_for_path_hash(p, "h").unwrap(), 0);
        db.record_error("parse", &slug, p, "x", Some("h"), 1700000100)
            .unwrap();
        assert_eq!(db.retry_count_for_path_hash(p, "h").unwrap(), 0);
        db.record_error("parse", &slug, p, "x", Some("h"), 1700000200)
            .unwrap();
        assert_eq!(db.retry_count_for_path_hash(p, "h").unwrap(), 1);
        db.record_error("parse", &slug, p, "x", Some("h"), 1700000300)
            .unwrap();
        assert_eq!(db.retry_count_for_path_hash(p, "h").unwrap(), 2);
    }

    // --- edges (v0.3 F1) -------------------------------------------------

    fn link(to: &str) -> (String, String) {
        (to.to_string(), "link".to_string())
    }

    #[test]
    fn record_edges_then_outbound_depth_one() {
        let mut db = db();
        db.record_edges("a", &[link("b"), link("c")]).unwrap();
        let edges = db.edges_from("a", 1).unwrap();
        let dst: Vec<&str> = edges.iter().map(|e| e.to_id.as_str()).collect();
        assert_eq!(dst.len(), 2);
        assert!(dst.contains(&"b"));
        assert!(dst.contains(&"c"));
        for e in &edges {
            assert_eq!(e.depth, 1);
            assert_eq!(e.from_id, "a");
        }
    }

    #[test]
    fn backlinks_of_returns_inbound_linkers() {
        let mut db = db();
        // a → c, b → c, c → c (self), c → d
        db.record_edges("a", &[link("c")]).unwrap();
        db.record_edges("b", &[link("c"), link("d")]).unwrap();
        db.record_edges("c", &[link("c"), link("d")]).unwrap();
        let mut back: Vec<String> = db
            .backlinks_of("c")
            .unwrap()
            .into_iter()
            .map(|e| e.from_id)
            .collect();
        back.sort();
        // a + b link to c; the c→c self-edge is excluded.
        assert_eq!(back, vec!["a".to_string(), "b".to_string()]);
        // Every row points at the queried dst with depth 1.
        for e in db.backlinks_of("c").unwrap() {
            assert_eq!(e.to_id, "c");
            assert_eq!(e.depth, 1);
            assert_eq!(e.kind, "link");
        }
        // d has two linkers (b, c); a non-linked id has none.
        assert_eq!(db.backlinks_of("d").unwrap().len(), 2);
        assert!(db.backlinks_of("zz").unwrap().is_empty());
    }

    #[test]
    fn record_edges_replaces_previous_set() {
        let mut db = db();
        db.record_edges("a", &[link("b")]).unwrap();
        db.record_edges("a", &[link("c")]).unwrap();
        let edges = db.edges_from("a", 1).unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].to_id, "c");
    }

    #[test]
    fn record_edges_empty_clears_outbound() {
        let mut db = db();
        db.record_edges("a", &[link("b")]).unwrap();
        db.record_edges("a", &[]).unwrap();
        assert!(db.edges_from("a", 1).unwrap().is_empty());
    }

    #[test]
    fn edges_from_traverses_to_depth_two() {
        let mut db = db();
        db.record_edges("a", &[link("b")]).unwrap();
        db.record_edges("b", &[link("c")]).unwrap();
        let edges = db.edges_from("a", 2).unwrap();
        let pairs: Vec<(String, String, u32)> = edges
            .iter()
            .map(|e| (e.from_id.clone(), e.to_id.clone(), e.depth))
            .collect();
        assert_eq!(
            pairs,
            vec![("a".into(), "b".into(), 1), ("b".into(), "c".into(), 2),]
        );
    }

    #[test]
    fn edges_from_clamps_depth_at_three() {
        let mut db = db();
        db.record_edges("a", &[link("b")]).unwrap();
        db.record_edges("b", &[link("c")]).unwrap();
        db.record_edges("c", &[link("d")]).unwrap();
        db.record_edges("d", &[link("e")]).unwrap();
        // depth=10 should clamp to 3 — we should NOT see the d→e edge.
        let edges = db.edges_from("a", 10).unwrap();
        let dst: Vec<&str> = edges.iter().map(|e| e.to_id.as_str()).collect();
        assert!(dst.contains(&"d"));
        assert!(!dst.contains(&"e"));
    }

    #[test]
    fn edges_from_drops_self_loops() {
        let mut db = db();
        db.record_edges("a", &[link("a"), link("b")]).unwrap();
        let edges = db.edges_from("a", 1).unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].to_id, "b");
    }

    #[test]
    fn link_pairs_returns_only_link_kind_edges() {
        let mut db = db();
        db.record_edges(
            "a",
            &[
                ("b".to_string(), "link".to_string()),
                ("c".to_string(), "embed".to_string()),
            ],
        )
        .unwrap();
        db.record_edges("b", &[link("c")]).unwrap();
        let pairs = db.link_pairs().unwrap();
        assert_eq!(pairs.len(), 2);
        assert!(pairs.contains(&("a".into(), "b".into())));
        assert!(pairs.contains(&("b".into(), "c".into())));
        assert!(!pairs.contains(&("a".into(), "c".into())));
    }

    #[test]
    fn edges_from_handles_cycles() {
        let mut db = db();
        db.record_edges("a", &[link("b")]).unwrap();
        db.record_edges("b", &[link("a")]).unwrap();
        // Visiting `a` again at depth 2 must NOT loop back to b at depth 3.
        let edges = db.edges_from("a", 3).unwrap();
        // a → b at d=1; b → a at d=2 (a already visited as the start).
        // The b→a edge IS still emitted (visit-tracking is for queueing,
        // not for emitting), but the BFS must not re-explore from `a`.
        assert_eq!(edges.len(), 2);
    }

    // --- history (v0.6+ H1) ------------------------------------------------

    #[test]
    fn history_record_open_inserts_on_first_visit() {
        let mut db = db();
        let r = db
            .history_record_open("a1b2c3", 1_700_000_000, None, "operator")
            .unwrap();
        assert!(r.id > 0);
        assert_eq!(r.scroll_y, 0);
        assert!(r.is_new_visit);

        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "open");
        assert_eq!(rows[0].artifact_id.as_deref(), Some("a1b2c3"));
        assert_eq!(rows[0].scroll_y, 0);
    }

    // --- Reading progress (RP-track, V0014) ----------------------------

    fn dwell(id: &str, idx: i64, words: i64, dwell_ms: i64, enters: i64) -> SectionDwell {
        SectionDwell {
            section_id: id.to_string(),
            section_idx: idx,
            section_text: id.to_string(),
            level: 2,
            words,
            content_px: words * 5,
            dwell_ms,
            enters,
        }
    }

    // invariant:19 cumulative-idempotent
    #[test]
    fn reading_upsert_is_idempotent_and_monotonic() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        let secs = vec![
            dwell("intro", 0, 100, 20_000, 1),
            dwell("body", 1, 200, 5_000, 1),
        ];
        db.reading_upsert_sections(v.id, "art", &secs, 1_700_000_010)
            .unwrap();
        // Re-send identical cumulative values → no change (dropped-beacon resend).
        db.reading_upsert_sections(v.id, "art", &secs, 1_700_000_020)
            .unwrap();
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert_eq!(rows.len(), 2);
        let intro = rows.iter().find(|r| r.section_id == "intro").unwrap();
        assert_eq!(intro.dwell_ms, 20_000);
        assert_eq!(intro.enters, 1);
        // A stale beacon with SMALLER values must not regress (max-merge).
        db.reading_upsert_sections(
            v.id,
            "art",
            &[dwell("intro", 0, 100, 1_000, 1)],
            1_700_000_030,
        )
        .unwrap();
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        let intro = rows.iter().find(|r| r.section_id == "intro").unwrap();
        assert_eq!(intro.dwell_ms, 20_000, "stale smaller value ignored");
        // A larger value DOES advance.
        db.reading_upsert_sections(
            v.id,
            "art",
            &[dwell("intro", 0, 100, 35_000, 2)],
            1_700_000_040,
        )
        .unwrap();
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        let intro = rows.iter().find(|r| r.section_id == "intro").unwrap();
        assert_eq!(intro.dwell_ms, 35_000);
        assert_eq!(intro.enters, 2);
    }

    #[test]
    fn reading_set_active_gates_on_visit_and_max_merges() {
        let mut db = db();
        // Unknown visit → 0 rows (the endpoint's 404 gate).
        assert_eq!(
            db.reading_set_active(999, 1000, Some("x"), 1_700_000_000)
                .unwrap(),
            0
        );
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        assert_eq!(
            db.reading_set_active(v.id, 5_000, Some("intro"), 1_700_000_010)
                .unwrap(),
            1
        );
        // active_ms max-merges; a null last_section COALESCEs to the prior.
        db.reading_set_active(v.id, 3_000, None, 1_700_000_020)
            .unwrap();
        let st = db.reading_state_for_visit(v.id).unwrap();
        assert_eq!(st.active_ms, 5_000, "max-merge keeps the larger active_ms");
        assert_eq!(
            st.last_section.as_deref(),
            Some("intro"),
            "null keeps prior stop"
        );
        db.reading_set_active(v.id, 9_000, Some("risks"), 1_700_000_030)
            .unwrap();
        let st = db.reading_state_for_visit(v.id).unwrap();
        assert_eq!(st.active_ms, 9_000);
        assert_eq!(st.last_section.as_deref(), Some("risks"));
    }

    // invariant:19 seed-on-open
    #[test]
    fn reading_state_for_visit_seeds_resume() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.reading_set_active(v.id, 12_000, Some("body"), 1_700_000_010)
            .unwrap();
        db.reading_upsert_sections(
            v.id,
            "art",
            &[dwell("intro", 0, 100, 8_000, 1)],
            1_700_000_010,
        )
        .unwrap();
        let st = db.reading_state_for_visit(v.id).unwrap();
        assert_eq!(st.active_ms, 12_000);
        assert_eq!(st.last_section.as_deref(), Some("body"));
        assert_eq!(st.sections.len(), 1);
        assert_eq!(st.sections[0].section_id, "intro");
        assert_eq!(st.sections[0].dwell_ms, 8_000);
        // A fresh, untouched visit seeds to empty/zero.
        let v2 = db
            .history_record_open("other", 1_700_000_000, None, "operator")
            .unwrap();
        let st2 = db.reading_state_for_visit(v2.id).unwrap();
        assert_eq!(st2.active_ms, 0);
        assert!(st2.last_section.is_none());
        assert!(st2.sections.is_empty());
    }

    #[test]
    fn reading_inputs_scoped_to_artifact() {
        let mut db = db();
        let a = db
            .history_record_open("aaa", 1_700_000_000, None, "operator")
            .unwrap();
        let b = db
            .history_record_open("bbb", 1_700_000_000, None, "operator")
            .unwrap();
        db.reading_upsert_sections(a.id, "aaa", &[dwell("s", 0, 10, 1_000, 1)], 1)
            .unwrap();
        db.reading_upsert_sections(b.id, "bbb", &[dwell("s", 0, 10, 2_000, 1)], 1)
            .unwrap();
        let (rows, visits) = db.reading_inputs_for_artifact("aaa", None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].dwell_ms, 1_000);
        assert_eq!(visits.len(), 1);
        assert_eq!(visits[0].visit_id, a.id);
    }

    #[test]
    fn reading_inputs_for_artifacts_batches_and_matches_single() {
        let mut db = db();
        let a = db
            .history_record_open("aaa", 1_700_000_000, None, "operator")
            .unwrap();
        let b = db
            .history_record_open("bbb", 1_700_000_000, None, "operator")
            .unwrap();
        db.reading_upsert_sections(
            a.id,
            "aaa",
            &[dwell("i", 0, 10, 1_000, 1), dwell("j", 1, 20, 2_000, 1)],
            1,
        )
        .unwrap();
        db.reading_upsert_sections(b.id, "bbb", &[dwell("s", 0, 10, 2_000, 1)], 1)
            .unwrap();

        // Batched result matches the per-artifact query, grouped by id.
        let map = db
            .reading_inputs_for_artifacts(&["aaa".to_string(), "bbb".to_string()], None)
            .unwrap();
        let (single_a, va) = db.reading_inputs_for_artifact("aaa", None).unwrap();
        let (single_b, vb) = db.reading_inputs_for_artifact("bbb", None).unwrap();
        let (batch_a, bva) = map.get("aaa").cloned().unwrap();
        let (batch_b, bvb) = map.get("bbb").cloned().unwrap();
        // Same per-artifact ordering (section_idx, visit_id) + visit rows.
        assert_eq!(
            batch_a
                .iter()
                .map(|r| r.section_id.clone())
                .collect::<Vec<_>>(),
            single_a
                .iter()
                .map(|r| r.section_id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(batch_a.len(), 2);
        assert_eq!(batch_b.len(), single_b.len());
        assert_eq!(
            bva.iter().map(|v| v.visit_id).collect::<Vec<_>>(),
            va.iter().map(|v| v.visit_id).collect::<Vec<_>>()
        );
        assert_eq!(
            bvb.iter().map(|v| v.visit_id).collect::<Vec<_>>(),
            vb.iter().map(|v| v.visit_id).collect::<Vec<_>>()
        );
        // An id with no reading rows is simply absent; empty input → empty map.
        assert!(!map.contains_key("ccc"));
        assert!(db
            .reading_inputs_for_artifacts(&[], None)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn reading_latest_for_artifact_completion() {
        let mut db = db();
        assert!(db
            .reading_latest_for_artifact("nope", "operator")
            .unwrap()
            .is_none());
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(v.id, 620, 1000, 1_700_000_010)
            .unwrap();
        db.reading_set_active(v.id, 1, Some("risks"), 1_700_000_010)
            .unwrap();
        let (pct, last, _ts) = db
            .reading_latest_for_artifact("art", "operator")
            .unwrap()
            .unwrap();
        assert_eq!(pct, 62);
        assert_eq!(last.as_deref(), Some("risks"));
    }

    #[test]
    fn reading_rollup_scroll_states_and_override_overlay() {
        use crate::lists::ReadState;
        let mut db = db();
        // No history, no overrides → empty rollup.
        assert!(db.reading_rollup("operator").unwrap().is_empty());

        // In-progress: opened + scrolled 62%.
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(v.id, 620, 1000, 1_700_000_010)
            .unwrap();
        // Fully read: scrolled to the bottom (≥ FULLY_READ_PCT).
        let d = db
            .history_record_open("done", 1_700_000_500, None, "operator")
            .unwrap();
        db.history_update_scroll(d.id, 1000, 1000, 1_700_000_510)
            .unwrap();
        // Opened but never scrolled (scroll_max stays 0) → InProgress, 0%.
        let _o = db
            .history_record_open("opened", 1_700_000_900, None, "operator")
            .unwrap();

        let roll = db.reading_rollup("operator").unwrap();
        assert_eq!(roll.len(), 3);
        assert_eq!(roll["art"].completion_pct, 62);
        assert_eq!(roll["art"].state, ReadState::InProgress);
        assert_eq!(roll["art"].last_opened_unix, Some(1_700_000_000));
        assert_eq!(roll["done"].completion_pct, 100);
        assert_eq!(roll["done"].state, ReadState::Read);
        assert_eq!(roll["opened"].completion_pct, 0);
        assert_eq!(roll["opened"].state, ReadState::InProgress);

        // A per-user list override (list_entry_user_state) beats the
        // scroll-derived state and can add an entry for an artifact that
        // was never opened. Legacy list_entries.read_override is frozen.
        db.list_create("L1", "reading", None, false, 1_700_000_000)
            .unwrap();
        let mk = |id: &str, art: &str| NewListEntry {
            id: id.into(),
            list_id: "L1".into(),
            kb: "canon".into(),
            artifact_id: art.into(),
            anchor_json: None,
            note: None,
            words: None,
            read_override: None,
        };
        db.list_entry_add(
            &mk("e_read", "art"),
            &PositionSpec::Last,
            "operator",
            1_700_000_000,
        )
        .unwrap();
        db.list_entry_add(
            &mk("e_unread", "ghost"),
            &PositionSpec::Last,
            "operator",
            1_700_000_000,
        )
        .unwrap();
        db.list_entry_set_user_override("e_read", "operator", Some("read"), 1_700_000_000)
            .unwrap();
        db.list_entry_set_user_override("e_unread", "operator", Some("unread"), 1_700_000_000)
            .unwrap();

        let roll = db.reading_rollup("operator").unwrap();
        assert_eq!(
            roll["art"].state,
            ReadState::Read,
            "override wins over the 62% scroll state"
        );
        assert_eq!(
            roll["art"].completion_pct, 62,
            "override leaves the scroll pct for the reading chip"
        );
        assert_eq!(roll["ghost"].state, ReadState::Unread);
        assert_eq!(
            roll["ghost"].last_opened_unix, None,
            "override-only row was never opened"
        );
    }

    #[test]
    fn reading_rollup_for_ids_scopes_window_and_override() {
        use crate::lists::ReadState;
        let mut db = db();
        // Empty candidate set → empty map, no scan.
        assert!(db
            .reading_rollup_for_ids(&["art".into()], "operator")
            .unwrap()
            .is_empty());
        assert!(db
            .reading_rollup_for_ids(&[], "operator")
            .unwrap()
            .is_empty());

        // art: 62% in-progress; done: 100% read; extra: opened, ignored below.
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(v.id, 620, 1000, 1_700_000_010)
            .unwrap();
        let d = db
            .history_record_open("done", 1_700_000_500, None, "operator")
            .unwrap();
        db.history_update_scroll(d.id, 1000, 1000, 1_700_000_510)
            .unwrap();
        let _e = db
            .history_record_open("extra", 1_700_000_900, None, "operator")
            .unwrap();

        // Override-only rows via list_entry_user_state: one on a candidate
        // (art), one off-set (ghost).
        db.list_create("L1", "reading", None, false, 1_700_000_000)
            .unwrap();
        let mk = |id: &str, art: &str| NewListEntry {
            id: id.into(),
            list_id: "L1".into(),
            kb: "canon".into(),
            artifact_id: art.into(),
            anchor_json: None,
            note: None,
            words: None,
            read_override: None,
        };
        db.list_entry_add(&mk("e_read", "art"), &PositionSpec::Last, "operator", 1)
            .unwrap();
        db.list_entry_add(&mk("e_ghost", "ghost"), &PositionSpec::Last, "operator", 1)
            .unwrap();
        db.list_entry_set_user_override("e_read", "operator", Some("read"), 1)
            .unwrap();
        db.list_entry_set_user_override("e_ghost", "operator", Some("unread"), 1)
            .unwrap();

        // Scoped rollup over {art, done, ghost} must byte-match the full
        // rollup filtered to those ids: extra is excluded by the window scope,
        // ghost's override survives, and art's override overlay still wins.
        let ids = vec!["art".to_string(), "done".to_string(), "ghost".to_string()];
        let scoped = db.reading_rollup_for_ids(&ids, "operator").unwrap();
        let full = db.reading_rollup("operator").unwrap();
        assert!(!scoped.contains_key("extra"), "off-set open row excluded");
        assert_eq!(scoped.len(), 3);
        for id in &ids {
            assert_eq!(
                scoped
                    .get(id)
                    .map(|r| (r.completion_pct, r.state, r.last_opened_unix)),
                full.get(id)
                    .map(|r| (r.completion_pct, r.state, r.last_opened_unix)),
                "scoped entry for {id} matches the full rollup"
            );
        }
        assert_eq!(
            scoped["art"].state,
            ReadState::Read,
            "override overlay scoped in"
        );
        assert_eq!(scoped["ghost"].last_opened_unix, None);
    }

    #[test]
    fn reading_latest_for_ids_batches_per_artifact() {
        let mut db = db();
        assert!(db
            .reading_latest_for_ids(&[], "operator")
            .unwrap()
            .is_empty());
        let a = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(a.id, 620, 1000, 1_700_000_010)
            .unwrap();
        db.reading_set_active(a.id, 1, Some("risks"), 1_700_000_010)
            .unwrap();
        let b = db
            .history_record_open("done", 1_700_000_500, None, "operator")
            .unwrap();
        db.history_update_scroll(b.id, 1000, 1000, 1_700_000_520)
            .unwrap();

        let map = db
            .reading_latest_for_ids(&["art".into(), "done".into(), "never".into()], "operator")
            .unwrap();
        assert_eq!(map.len(), 2, "never-opened id absent");
        // Each batched entry matches the single-id lookup.
        for id in ["art", "done"] {
            let single = db
                .reading_latest_for_artifact(id, "operator")
                .unwrap()
                .unwrap();
            let batched = map.get(id).unwrap();
            assert_eq!((batched.0, batched.1.clone(), batched.2), single);
        }
        assert!(!map.contains_key("never"));
    }

    #[test]
    fn reading_purge_cascades_and_counts() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.reading_upsert_sections(
            v.id,
            "art",
            &[dwell("a", 0, 10, 1, 1), dwell("b", 1, 10, 1, 1)],
            1,
        )
        .unwrap();
        // 1 history row + 2 reading rows = 3 deleted, both tables emptied.
        let n = db.history_purge().unwrap();
        assert_eq!(n, 3, "count includes the cascaded reading rows");
        let (rows, visits) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert!(rows.is_empty());
        assert!(visits.is_empty());
    }

    #[test]
    fn purge_kb_data_drops_reading() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.reading_upsert_sections(v.id, "art", &[dwell("a", 0, 10, 1, 1)], 1)
            .unwrap();
        let n = db.purge_kb_data().unwrap();
        assert!(n >= 2, "history + reading rows counted");
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert!(rows.is_empty());
    }

    // ---- R3 (v0.24) — opt-in age-based retention prune ----

    /// A history window removes visits OLDER than `now - window` and keeps
    /// every more-recent visit untouched. The same cutoff drops an old
    /// `served-` recall row and keeps a recent one; a capture row is not
    /// a serve and survives.
    #[test]
    fn retention_prune_removes_old_history_keeps_recent() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        let mut db = db();
        db.history_record_open("old", NOW - 40 * DAY, None, "operator")
            .unwrap();
        db.history_record_open("mid", NOW - 20 * DAY, None, "operator")
            .unwrap();
        db.history_record_open("fresh", NOW - DAY, None, "operator")
            .unwrap();
        let old_at = NOW - 40 * DAY;
        let fresh_at = NOW - DAY;
        db.memory_recalls_append(
            "sid",
            &[
                ServedRecallRow {
                    memory_kb: "notes".into(),
                    memory_id: "aaaaaaaaaaaa".into(),
                    pos: 1,
                    title: "old serve".into(),
                    injected_chars: 1,
                    served_at: old_at,
                },
                ServedRecallRow {
                    memory_kb: "notes".into(),
                    memory_id: "bbbbbbbbbbbb".into(),
                    pos: 1,
                    title: "fresh serve".into(),
                    injected_chars: 1,
                    served_at: fresh_at,
                },
            ],
        )
        .unwrap();
        db.memory_recalls_replace(
            "cap-old",
            &[memory_recall_row(
                "notes",
                "cccccccccccc",
                "sid",
                "t-1",
                Some(old_at),
                "cap-old",
            )],
        )
        .unwrap();
        // 30-day history window → the 40-day visit and the 40-day serve.
        let n = db.retention_prune(NOW, Some(30 * DAY), None).unwrap();
        assert_eq!(n, 2, "40-day visit and 40-day served row are pruned");
        let ids: Vec<String> = db
            .history_list(100, None, None, None)
            .unwrap()
            .into_iter()
            .filter_map(|r| r.artifact_id)
            .collect();
        assert!(!ids.iter().any(|i| i == "old"), "old visit gone");
        assert!(ids.iter().any(|i| i == "mid"), "20-day visit kept");
        assert!(ids.iter().any(|i| i == "fresh"), "1-day visit kept");
        let recall_n = |id: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_recalls WHERE artifact_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(
            (
                recall_n(&format!("served-sid-{old_at}-1")),
                recall_n(&format!("served-sid-{fresh_at}-1")),
                recall_n("cap-old"),
            ),
            (0, 1, 1),
            "old served- row pruned; recent served- and capture rows kept"
        );
    }

    /// Both windows `None` → keep forever: even an ancient row is untouched.
    #[test]
    fn retention_prune_none_window_keeps_everything() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        let mut db = db();
        let v = db
            .history_record_open("art", NOW - 999 * DAY, None, "operator")
            .unwrap();
        db.reading_upsert_sections(v.id, "art", &[dwell("a", 0, 10, 1, 1)], NOW - 999 * DAY)
            .unwrap();
        let n = db.retention_prune(NOW, None, None).unwrap();
        assert_eq!(n, 0, "no window set → nothing pruned");
        assert_eq!(db.history_list(100, None, None, None).unwrap().len(), 1);
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert_eq!(rows.len(), 1, "ancient reading row survives with no window");
    }

    /// A history window's delete CASCADES its child reading rows, and the
    /// returned count includes those cascaded rows.
    #[test]
    fn retention_prune_history_window_cascades_child_sections() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        let mut db = db();
        let v = db
            .history_record_open("art", NOW - 90 * DAY, None, "operator")
            .unwrap();
        db.reading_upsert_sections(
            v.id,
            "art",
            &[dwell("a", 0, 10, 1, 1), dwell("b", 1, 10, 1, 1)],
            NOW - 90 * DAY,
        )
        .unwrap();
        // 30-day window → the 90-day visit + BOTH child sections go.
        let n = db.retention_prune(NOW, Some(30 * DAY), None).unwrap();
        assert_eq!(n, 3, "1 history row + 2 cascaded reading rows");
        assert!(db.history_list(100, None, None, None).unwrap().is_empty());
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert!(rows.is_empty());
    }

    // ---- GC-B6 — incremental auto-vacuum on retention prune ----

    /// A brand-new database gets incremental auto-vacuum for free at
    /// creation (no VACUUM needed — the file has no schema yet).
    #[test]
    fn fresh_db_enables_incremental_auto_vacuum() {
        let db = db();
        let mode: i64 = db
            .conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 2, "PRAGMA auto_vacuum reports INCREMENTAL");
    }

    /// Opens a database exactly the way pre-GC-B6 `Db::open` did (no
    /// `auto_vacuum` pragma), so tests can simulate the "existing kb sqlite
    /// file predating retention" case the guarded migration must handle.
    fn legacy_db(path: &Path) -> Db {
        let mut conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        embedded::migrations::runner().run(&mut conn).unwrap();
        Db {
            conn,
            records_reading: true,
        }
    }

    /// Reopening an EXISTING (already-migrated) database must NOT flip
    /// `auto_vacuum` for free — SQLite ignores the pragma on a non-empty
    /// database short of a full `VACUUM`, which `Db::open` deliberately
    /// does not run (that's `retention_prune`'s guarded, opt-in job).
    #[test]
    fn reopening_existing_db_leaves_auto_vacuum_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("legacy.db");
        {
            let db = legacy_db(&path);
            let mode: i64 = db
                .conn
                .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
                .unwrap();
            assert_eq!(mode, 0, "legacy db starts life with auto_vacuum off");
        }
        let db = Db::open(&path).unwrap();
        let mode: i64 = db
            .conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 0, "Db::open never VACUUMs an existing db by itself");
    }

    /// Below the size threshold, an enabled retention prune leaves an
    /// existing `auto_vacuum=NONE` database alone (no surprise VACUUM on a
    /// lightly used kb).
    #[test]
    fn retention_prune_skips_auto_vacuum_upgrade_below_threshold() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("legacy.db");
        let mut db = legacy_db(&path);
        db.history_record_open("art", NOW - 90 * DAY, None, "operator")
            .unwrap();

        let n = db.retention_prune(NOW, Some(30 * DAY), None).unwrap();
        assert_eq!(n, 1);
        let mode: i64 = db
            .conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 0, "tiny db stays under the upgrade threshold");
    }

    /// The load-bearing case: an existing (pre-retention) database that has
    /// grown past the size threshold gets a one-time VACUUM to incremental
    /// auto-vacuum, and pruning bulk-deleted rows actually reclaims disk —
    /// both the sqlite freelist and the file on disk shrink.
    #[test]
    fn retention_prune_reclaims_disk_on_existing_db() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        const ROWS: i64 = 35_000;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("legacy.db");
        let mut db = legacy_db(&path);

        // Bulk-insert enough old history rows (one transaction, for test
        // speed) to push the file past AUTO_VACUUM_UPGRADE_MIN_BYTES.
        {
            let tx = db.conn.transaction().unwrap();
            for i in 0..ROWS {
                tx.execute(
                    "INSERT INTO history (kind, artifact_id, started_at, updated_at)
                     VALUES ('open', ?1, ?2, ?2)",
                    params![format!("bulk{i}"), NOW - 90 * DAY],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }

        // Force the WAL-resident bulk insert onto the main file so the
        // on-disk size below reflects reality (under WAL, writes land in
        // `-wal` and the main file doesn't grow until a checkpoint).
        let _ = db
            .conn
            .pragma(None, "wal_checkpoint", "TRUNCATE", |_row| Ok(()));
        let size_before = std::fs::metadata(&path).unwrap().len() as i64;
        assert!(
            size_before >= RetentionSection::AUTO_VACUUM_UPGRADE_MIN_BYTES,
            "test fixture must cross the upgrade threshold (got {size_before} bytes)"
        );
        let page_count_before: i64 = db
            .conn
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .unwrap();

        // 30-day history window → every bulk row (90 days old) is pruned.
        let n = db.retention_prune(NOW, Some(30 * DAY), None).unwrap();
        assert_eq!(n, ROWS as usize);

        let mode: i64 = db
            .conn
            .pragma_query_value(None, "auto_vacuum", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, 2, "one-time upgrade to INCREMENTAL auto_vacuum");

        let freelist_after: i64 = db
            .conn
            .pragma_query_value(None, "freelist_count", |row| row.get(0))
            .unwrap();
        let page_count_after: i64 = db
            .conn
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .unwrap();
        let size_after = std::fs::metadata(&path).unwrap().len() as i64;

        assert_eq!(
            freelist_after, 0,
            "the bounded incremental_vacuum comfortably covers this bulk \
             delete, so every freed page should be reclaimed (not just \
             marked free) — got {freelist_after} pages still on the freelist"
        );
        assert!(
            page_count_after < page_count_before,
            "page_count should drop once the freed pages are reclaimed \
             (before={page_count_before}, after={page_count_after})"
        );
        assert!(
            size_after < size_before,
            "file size should shrink after reclaiming the bulk delete \
             (before={size_before}, after={size_after})"
        );
    }

    /// An independent reading window prunes stale SECTION rows while KEEPING
    /// their (recent) parent visit — the more-aggressive-than-parent case.
    #[test]
    fn retention_prune_reading_window_keeps_recent_parent_visit() {
        const NOW: i64 = 1_700_000_000;
        const DAY: i64 = 86_400;
        let mut db = db();
        // A RECENT visit (well inside any history window) ...
        let v = db
            .history_record_open("art", NOW - DAY, None, "operator")
            .unwrap();
        // ... whose section rows were last observed long ago.
        db.reading_upsert_sections(v.id, "art", &[dwell("a", 0, 10, 1, 1)], NOW - 60 * DAY)
            .unwrap();
        // reading window 30d, history window OFF → prune the stale section,
        // keep the visit.
        let n = db.retention_prune(NOW, None, Some(30 * DAY)).unwrap();
        assert_eq!(n, 1, "the stale section row is pruned");
        let (rows, _) = db.reading_inputs_for_artifact("art", None).unwrap();
        assert!(rows.is_empty(), "stale section gone");
        assert_eq!(
            db.history_list(100, None, None, None).unwrap().len(),
            1,
            "the recent parent visit is kept"
        );
    }

    #[test]
    fn history_opens_in_window_filters_by_time() {
        let mut db = db();
        let _a = db
            .history_record_open("early", 1_000, None, "operator")
            .unwrap();
        let _b = db
            .history_record_open("mid", 2_000, None, "operator")
            .unwrap();
        let _c = db
            .history_record_open("late", 3_000, None, "operator")
            .unwrap();
        let rows = db.history_opens_in_window(1_500, 2_500, 100).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].artifact_id.as_deref(), Some("mid"));
    }

    #[test]
    fn history_comments_in_window_filters_by_time_and_kind() {
        let mut db = db();
        db.history_record_comment("artA", "c-1", 1_000, "operator")
            .unwrap();
        db.history_record_comment("artB", "c-2", 2_000, "operator")
            .unwrap();
        db.history_record_comment("artC", "c-3", 3_000, "operator")
            .unwrap();
        // An `open` row at the same time must NOT be returned (kind gate).
        db.history_record_open("artB", 2_000, None, "operator")
            .unwrap();
        let rows = db.history_comments_in_window(1_500, 2_500, 100).unwrap();
        assert_eq!(rows.len(), 1, "only the in-window comment, not the open");
        assert_eq!(rows[0].artifact_id.as_deref(), Some("artB"));
        assert_eq!(rows[0].comment_id.as_deref(), Some("c-2"));
        assert_eq!(rows[0].kind, "comment");
    }

    #[test]
    fn history_counts_by_day_groups_by_utc_day_and_kind() {
        let mut db = db();
        // Two opens on the same UTC day (2021-01-01), one search the same
        // day, and one comment the NEXT UTC day (2021-01-02) — day boundary
        // must split them even though the gap is a single second at the
        // 2021-01-01/02 midnight-UTC edge.
        db.history_record_open("a", 1_609_459_200, None, "operator")
            .unwrap(); // 2021-01-01 00:00:00Z
        db.history_record_open("b", 1_609_462_800, None, "operator")
            .unwrap(); // 2021-01-01 01:00:00Z
        db.history_record_search("q", 1_609_500_000, "operator")
            .unwrap(); // 2021-01-01, later
        db.history_record_comment("c", "cm-1", 1_609_545_600, "operator")
            .unwrap(); // 2021-01-02 00:00:00Z

        let rows = db
            .history_counts_by_day(1_609_459_200, 1_609_545_600)
            .unwrap();
        assert_eq!(
            rows,
            vec![
                DayKindCount {
                    day: "2021-01-01".into(),
                    kind: "open".into(),
                    count: 2,
                },
                DayKindCount {
                    day: "2021-01-01".into(),
                    kind: "search".into(),
                    count: 1,
                },
                DayKindCount {
                    day: "2021-01-02".into(),
                    kind: "comment".into(),
                    count: 1,
                },
            ],
            "ordered by day ASC then kind ASC"
        );
    }

    #[test]
    fn history_counts_by_day_window_bounds_are_inclusive() {
        let mut db = db();
        db.history_record_open("a", 999, None, "operator").unwrap();
        db.history_record_open("b", 1_000, None, "operator")
            .unwrap();
        db.history_record_open("c", 2_000, None, "operator")
            .unwrap();
        db.history_record_open("d", 2_001, None, "operator")
            .unwrap();
        let rows = db.history_counts_by_day(1_000, 2_000).unwrap();
        let total: i64 = rows.iter().map(|r| r.count).sum();
        assert_eq!(total, 2, "both from_unix and to_unix are inclusive bounds");
    }

    #[test]
    fn history_counts_by_day_empty_range_returns_empty() {
        let mut db = db();
        db.history_record_open("a", 1_000, None, "operator")
            .unwrap();
        let rows = db.history_counts_by_day(5_000, 6_000).unwrap();
        assert!(rows.is_empty());
    }

    // invariant:8 append-only
    #[test]
    fn history_record_open_within_30min_bumps_existing_row() {
        let mut db = db();
        let r1 = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(r1.id, 420, 1200, 1_700_000_100)
            .unwrap();
        // 10 minutes later — same visit.
        let r2 = db
            .history_record_open("art", 1_700_000_600, None, "operator")
            .unwrap();
        assert_eq!(r2.id, r1.id, "same visit → same row id");
        assert_eq!(r2.scroll_y, 420, "returns prior scroll for resume");
        assert!(!r2.is_new_visit, "bump within gap is not a new visit");

        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows.len(), 1, "no new row created within the gap");
    }

    // --- GC-B5: history.source (who opened it: web vs cli) -----------------

    #[test]
    fn history_record_open_stamps_source_on_insert() {
        let mut db = db();
        db.history_record_open("cli-art", 1_700_000_000, Some("cli"), "operator")
            .unwrap();
        db.history_record_open("web-art", 1_700_000_000, Some("web"), "operator")
            .unwrap();
        db.history_record_open("legacy-art", 1_700_000_000, None, "operator")
            .unwrap();

        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        let by_artifact = |id: &str| -> Option<String> {
            rows.iter()
                .find(|r| r.artifact_id.as_deref() == Some(id))
                .and_then(|r| r.source.clone())
        };
        assert_eq!(by_artifact("cli-art"), Some("cli".to_string()));
        assert_eq!(by_artifact("web-art"), Some("web".to_string()));
        assert_eq!(
            by_artifact("legacy-art"),
            None,
            "no source ⇒ NULL, not \"web\""
        );
    }

    // invariant:8 a web open never resumes a cli visit
    #[test]
    fn web_open_never_resumes_a_cli_visit() {
        let mut db = db();
        let r1 = db
            .history_record_open("art", 1_700_000_000, Some("cli"), "operator")
            .unwrap();
        // 10 minutes later the operator opens it in the browser: that is
        // THEIR visit, not a continuation of the agent's `kb read`.
        let r2 = db
            .history_record_open("art", 1_700_000_600, Some("web"), "operator")
            .unwrap();
        assert_ne!(r2.id, r1.id, "web open starts its own row");
        assert!(r2.is_new_visit);

        let mut rows = db.history_list(10, None, Some("open"), None).unwrap();
        rows.sort_by_key(|r| r.id);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].source.as_deref(), Some("cli"));
        assert_eq!(rows[1].source.as_deref(), Some("web"));
    }

    // invariant:8 a bump must not relabel who started the visit
    #[test]
    fn cli_open_resumes_a_recent_web_visit_without_relabel() {
        let mut db = db();
        let r1 = db
            .history_record_open("art", 1_700_000_000, Some("web"), "operator")
            .unwrap();
        let r2 = db
            .history_record_open("art", 1_700_000_600, Some("cli"), "operator")
            .unwrap();
        assert_eq!(r2.id, r1.id, "same visit → same row id");
        assert!(!r2.is_new_visit);

        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].source.as_deref(),
            Some("web"),
            "bump must not relabel who started the visit"
        );
    }

    // invariant:19 since-visit reads web opens only
    #[test]
    fn history_web_visits_excludes_cli_and_other_users_newest_first() {
        let mut db = db();
        let a = db
            .history_record_open("art", 1_000, None, "operator")
            .unwrap();
        db.history_record_open("art", 10_000, Some("cli"), "operator")
            .unwrap();
        let b = db
            .history_record_open("art", 20_000, Some("web"), "operator")
            .unwrap();
        db.history_record_open("art", 30_000, Some("web"), "alice")
            .unwrap();
        db.history_record_open("other", 40_000, None, "operator")
            .unwrap();

        let v = db.history_web_visits("art", "operator", 10).unwrap();
        assert_eq!(v.iter().map(|x| x.id).collect::<Vec<_>>(), vec![b.id, a.id]);
        assert_eq!(v[0].started_at, 20_000);
        assert_eq!(v[1].started_at, 1_000);
        let one = db.history_web_visits("art", "operator", 1).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, b.id);
    }

    // invariant:19 the shelf must not count agent reads
    #[test]
    fn reading_last_web_open_ignores_cli_opens() {
        let mut db = db();
        db.history_record_open("webbed", 1_000, None, "operator")
            .unwrap();
        db.history_record_open("webbed", 9_000, Some("web"), "operator")
            .unwrap();
        db.history_record_open("webbed", 50_000, Some("cli"), "operator")
            .unwrap();
        db.history_record_open("agent-only", 5_000, Some("cli"), "operator")
            .unwrap();
        db.history_record_open("theirs", 7_000, None, "alice")
            .unwrap();
        let m = db.reading_last_web_open("operator").unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("webbed"), Some(&9_000));
    }

    // READ3: agent (cli) opens are not a read, on every rollup-class derivation
    #[test]
    fn reading_rollup_and_latest_ignore_cli_opens() {
        let mut db = db();
        db.history_record_open("agent-only", 5_000, Some("cli"), "operator")
            .unwrap();
        assert!(!db
            .reading_rollup("operator")
            .unwrap()
            .contains_key("agent-only"));
        assert!(db
            .reading_rollup_for_ids(&["agent-only".to_string()], "operator")
            .unwrap()
            .is_empty());
        assert!(db
            .reading_latest_for_artifact("agent-only", "operator")
            .unwrap()
            .is_none());
        let ids = vec!["agent-only".to_string()];
        assert!(db
            .reading_latest_for_ids(&ids, "operator")
            .unwrap()
            .is_empty());
        let (secs, visits) = db
            .reading_inputs_for_artifact("agent-only", Some("operator"))
            .unwrap();
        assert!(secs.is_empty() && visits.is_empty());
        let (_, visits) = db.reading_inputs_for_artifact("agent-only", None).unwrap();
        assert!(visits.is_empty());
        // A web open then flips it.
        db.history_record_open("agent-only", 9_000, Some("web"), "operator")
            .unwrap();
        let m = db.reading_rollup("operator").unwrap();
        assert_eq!(m.get("agent-only").unwrap().last_opened_unix, Some(9_000));
        assert!(db
            .reading_latest_for_ids(&ids, "operator")
            .unwrap()
            .contains_key("agent-only"));
        let (_, visits) = db
            .reading_inputs_for_artifact("agent-only", Some("operator"))
            .unwrap();
        assert_eq!(visits.len(), 1);
        // A later cli open does not move the web baseline.
        db.history_record_open("agent-only", 90_000, Some("cli"), "operator")
            .unwrap();
        let m = db.reading_rollup("operator").unwrap();
        assert_eq!(m.get("agent-only").unwrap().last_opened_unix, Some(9_000));
        let latest = db.reading_latest_for_ids(&ids, "operator").unwrap();
        assert_eq!(latest.get("agent-only").unwrap().2, 9_000);
        let (_, visits) = db.reading_inputs_for_artifact("agent-only", None).unwrap();
        assert_eq!(visits.len(), 1);
    }

    #[test]
    fn history_record_open_after_30min_starts_new_row() {
        let mut db = db();
        let r1 = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        // 31 minutes later — new visit.
        let r2 = db
            .history_record_open("art", 1_700_000_000 + 31 * 60, None, "operator")
            .unwrap();
        assert_ne!(r2.id, r1.id);
        assert_eq!(r2.scroll_y, 0, "fresh visit starts at scroll 0");
        assert!(r2.is_new_visit, "past the gap is a new visit");

        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows.len(), 2);
    }

    /// v0.34 X1 — two users opening the same artifact within the 30-min
    /// gap get SEPARATE rows and independent scroll_y_max.
    #[test]
    fn history_record_open_two_users_within_gap_are_independent() {
        let mut db = db();
        let a = db
            .history_record_open("art", 1_700_000_000, None, "alice")
            .unwrap();
        let b = db
            .history_record_open("art", 1_700_000_100, None, "bob")
            .unwrap();
        assert_ne!(a.id, b.id, "different users must not share a visit row");
        assert!(a.is_new_visit && b.is_new_visit);

        db.history_update_scroll(a.id, 900, 1000, 1_700_000_200)
            .unwrap();
        db.history_update_scroll(b.id, 100, 1000, 1_700_000_200)
            .unwrap();

        // Alice's gap bump resumes her row, not Bob's.
        let a2 = db
            .history_record_open("art", 1_700_000_300, None, "alice")
            .unwrap();
        assert_eq!(a2.id, a.id);
        assert_eq!(a2.scroll_y, 900);
        assert!(!a2.is_new_visit);

        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows.len(), 2);
        let alice = rows.iter().find(|r| r.user == "alice").unwrap();
        let bob = rows.iter().find(|r| r.user == "bob").unwrap();
        assert_eq!(alice.scroll_y_max, 900);
        assert_eq!(bob.scroll_y_max, 100);
    }

    /// v0.34 X1 — rollup for user A ignores user B's visits.
    #[test]
    fn reading_rollup_is_per_user() {
        use crate::lists::ReadState;
        let mut db = db();
        let a = db
            .history_record_open("art", 1_700_000_000, None, "alice")
            .unwrap();
        db.history_update_scroll(a.id, 1000, 1000, 1_700_000_010)
            .unwrap(); // alice fully read
        let b = db
            .history_record_open("art", 1_700_000_100, None, "bob")
            .unwrap();
        db.history_update_scroll(b.id, 200, 1000, 1_700_000_110)
            .unwrap(); // bob 20%

        let alice_roll = db.reading_rollup("alice").unwrap();
        assert_eq!(alice_roll["art"].state, ReadState::Read);
        assert_eq!(alice_roll["art"].completion_pct, 100);

        let bob_roll = db.reading_rollup("bob").unwrap();
        assert_eq!(bob_roll["art"].state, ReadState::InProgress);
        assert_eq!(bob_roll["art"].completion_pct, 20);

        assert!(
            db.reading_rollup("carol").unwrap().is_empty(),
            "carol never opened anything"
        );
    }

    /// v0.34 X1 — identity_backfill is idempotent via the marker row;
    /// second run returns 0 without re-deriving.
    #[test]
    fn identity_backfill_is_idempotent() {
        let mut db = db();
        // Pre-multi-user shape: history row with user='' + legacy list
        // override on the frozen column (raw SQL — list_entry_add no
        // longer writes the legacy column).
        db.conn
            .execute(
                "INSERT INTO history (kind, artifact_id, scroll_y, scroll_max, started_at, updated_at, \"user\")
                 VALUES ('open', 'legacy', 0, 0, 100, 100, '')",
                [],
            )
            .unwrap();
        db.list_create("L1", "reading", None, false, 100).unwrap();
        db.list_entry_add(
            &NewListEntry {
                id: "e1".into(),
                list_id: "L1".into(),
                kb: "canon".into(),
                artifact_id: "legacy".into(),
                anchor_json: None,
                note: None,
                words: None,
                read_override: None,
            },
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        db.conn
            .execute(
                "UPDATE list_entries SET read_override = 'read' WHERE id = 'e1'",
                [],
            )
            .unwrap();

        let n1 = db.identity_backfill("operator", 1_700_000_000).unwrap();
        assert!(n1 >= 2, "history rewrite + override copy; got {n1}");
        let n2 = db.identity_backfill("operator", 1_700_000_000).unwrap();
        assert_eq!(n2, 0, "second backfill must be a no-op via marker");

        let rows = db.history_list(10, None, None, Some("operator")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user, "operator");
        let ovs = db
            .list_entry_user_overrides_for_list("L1", "operator")
            .unwrap();
        assert_eq!(ovs.get("e1").map(String::as_str), Some("read"));
    }

    /// v0.34 X1 — cleared overrides must stay cleared across reboots.
    /// Without the marker, a second `INSERT OR IGNORE` from the frozen
    /// legacy column would resurrect a user-cleared row.
    #[test]
    fn identity_backfill_does_not_resurrect_cleared_overrides() {
        let mut db = db();
        db.list_create("L1", "reading", None, false, 100).unwrap();
        db.list_entry_add(
            &NewListEntry {
                id: "e1".into(),
                list_id: "L1".into(),
                kb: "canon".into(),
                artifact_id: "legacy".into(),
                anchor_json: None,
                note: None,
                words: None,
                read_override: None,
            },
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        // Simulate pre-multi-user legacy column still holding a value.
        db.conn
            .execute(
                "UPDATE list_entries SET read_override = 'read' WHERE id = 'e1'",
                [],
            )
            .unwrap();

        db.identity_backfill("operator", 1_700_000_000).unwrap();
        let ovs = db
            .list_entry_user_overrides_for_list("L1", "operator")
            .unwrap();
        assert_eq!(ovs.get("e1").map(String::as_str), Some("read"));

        // User clears the override (DELETE of the list_entry_user_state row).
        db.list_entry_set_user_override("e1", "operator", None, 1_700_000_100)
            .unwrap();
        assert!(db
            .list_entry_user_overrides_for_list("L1", "operator")
            .unwrap()
            .is_empty());

        // Boot again — marker short-circuits; override stays gone.
        let n = db.identity_backfill("operator", 1_700_000_200).unwrap();
        assert_eq!(n, 0, "marker must short-circuit");
        assert!(
            db.list_entry_user_overrides_for_list("L1", "operator")
                .unwrap()
                .is_empty(),
            "cleared override must not be resurrected from frozen legacy column"
        );
    }

    /// v0.34 X1 — list_entry_user_state override wins per-user; legacy
    /// column is ignored by rollup after the freeze. Pins exactly the
    /// panel catch: user A sets an override, user B's rollup unaffected.
    #[test]
    fn list_entry_user_override_is_per_user_and_legacy_ignored() {
        use crate::lists::ReadState;
        let mut db = db();
        db.list_create("L1", "reading", None, false, 100).unwrap();
        db.list_entry_add(
            &NewListEntry {
                id: "e1".into(),
                list_id: "L1".into(),
                kb: "canon".into(),
                artifact_id: "art".into(),
                anchor_json: None,
                note: None,
                words: None,
                read_override: None,
            },
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        // Seed the frozen legacy column directly — rollup must NOT see it
        // without a list_entry_user_state row.
        db.conn
            .execute(
                "UPDATE list_entries SET read_override = 'read' WHERE id = 'e1'",
                [],
            )
            .unwrap();

        // Without user-state, rollup ignores the legacy column.
        assert!(
            db.reading_rollup("alice").unwrap().is_empty(),
            "legacy list_entries.read_override must not feed rollup"
        );

        // Alice sets unread; Bob leaves unset.
        db.list_entry_set_user_override("e1", "alice", Some("unread"), 200)
            .unwrap();
        let alice = db.reading_rollup("alice").unwrap();
        assert_eq!(alice["art"].state, ReadState::Unread);
        assert!(
            db.reading_rollup("bob").unwrap().is_empty(),
            "bob has no override and no visits"
        );

        // Per-user map for the assemble path (phase Y threads this into
        // derive_read_state's override arg).
        let ovs = db
            .list_entry_user_overrides_for_list("L1", "alice")
            .unwrap();
        assert_eq!(ovs.get("e1").map(String::as_str), Some("unread"));
        let bob_ovs = db.list_entry_user_overrides_for_list("L1", "bob").unwrap();
        assert!(bob_ovs.is_empty());

        // Clearing Alice's override removes it.
        db.list_entry_set_user_override("e1", "alice", None, 300)
            .unwrap();
        assert!(db.reading_rollup("alice").unwrap().is_empty());
    }

    /// v0.34 X1 — import with read markers lands per-user rows and leaves
    /// the legacy column NULL; entry patch writes the new table.
    #[test]
    fn list_import_and_entry_patch_write_user_state_not_legacy() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        let mut e = nle("le_a", "l_aaa", "art1", None);
        e.read_override = Some("read".into());
        let n = db
            .list_import_entries("l_aaa", ImportMode::Replace, &[e], "alice", 200)
            .unwrap();
        assert_eq!(n, 1);
        let row = db.list_entry_get("le_a").unwrap().unwrap();
        assert!(
            row.read_override.is_none(),
            "legacy column must stay NULL after import"
        );
        let ovs = db
            .list_entry_user_overrides_for_list("l_aaa", "alice")
            .unwrap();
        assert_eq!(ovs.get("le_a").map(String::as_str), Some("read"));

        // Entry patch routes to user state for the passed user.
        db.list_entry_update(
            "le_a",
            &Patch::Keep,
            &Patch::Keep,
            &Patch::Set("unread".into()),
            "alice",
            300,
        )
        .unwrap();
        let row = db.list_entry_get("le_a").unwrap().unwrap();
        assert!(row.read_override.is_none(), "patch must not write legacy");
        let ovs = db
            .list_entry_user_overrides_for_list("l_aaa", "alice")
            .unwrap();
        assert_eq!(ovs.get("le_a").map(String::as_str), Some("unread"));
        // Other users unaffected.
        assert!(db
            .list_entry_user_overrides_for_list("l_aaa", "bob")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn history_update_scroll_only_targets_open_rows() {
        let mut db = db();
        let search_id = db
            .history_record_search("rust", 1_700_000_000, "operator")
            .unwrap();
        let n = db
            .history_update_scroll(search_id, 999, 999, 1_700_000_010)
            .unwrap();
        assert_eq!(n, 0, "scroll update on search row is a no-op");

        let r = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        let n = db
            .history_update_scroll(r.id, 555, 2000, 1_700_000_020)
            .unwrap();
        assert_eq!(n, 1);

        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows[0].scroll_y, 555);
        assert_eq!(rows[0].scroll_max, 2000);
    }

    #[test]
    fn history_update_scroll_keeps_high_water_mark() {
        // The user scrolls forward to the bottom, then back up to
        // re-read. scroll_y reflects the current (back-up) position
        // for resume; scroll_y_max stays at the furthest point reached
        // so the SPA's "fully read" ✓ chip stays sticky.
        let mut db = db();
        let r = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();

        // Scroll to ~near-bottom.
        db.history_update_scroll(r.id, 900, 1000, 1_700_000_010)
            .unwrap();
        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows[0].scroll_y, 900);
        assert_eq!(rows[0].scroll_y_max, 900);
        assert_eq!(rows[0].scroll_max, 1000);

        // Scroll back up to re-read the intro.
        db.history_update_scroll(r.id, 200, 1000, 1_700_000_020)
            .unwrap();
        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows[0].scroll_y, 200, "current position follows the user");
        assert_eq!(
            rows[0].scroll_y_max, 900,
            "high-water mark stays at the furthest point"
        );
        assert_eq!(rows[0].scroll_max, 1000);

        // Scroll forward past the prior peak — high-water mark bumps.
        db.history_update_scroll(r.id, 950, 1000, 1_700_000_030)
            .unwrap();
        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(rows[0].scroll_y, 950);
        assert_eq!(rows[0].scroll_y_max, 950, "high-water mark advances");
    }

    #[test]
    fn history_record_open_after_30min_resets_high_water_mark() {
        // A fresh visit row should NOT inherit the prior visit's
        // scroll_y_max — the chip resets per visit (per-visit decision;
        // see plan: when-reading-and-keeping-sharded-crayon).
        let mut db = db();
        let r1 = db
            .history_record_open("art", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_update_scroll(r1.id, 950, 1000, 1_700_000_010)
            .unwrap();

        // 31 minutes later — new row.
        let r2 = db
            .history_record_open("art", 1_700_000_000 + 31 * 60, None, "operator")
            .unwrap();
        assert_ne!(r2.id, r1.id);
        assert!(r2.is_new_visit);

        let rows = db.history_list(10, None, Some("open"), None).unwrap();
        // Newest-first: rows[0] is the new visit, rows[1] the prior.
        assert_eq!(rows[0].id, r2.id);
        assert_eq!(rows[0].scroll_y, 0, "fresh visit starts at scroll 0");
        assert_eq!(
            rows[0].scroll_y_max, 0,
            "fresh visit starts with a clean high-water mark"
        );
        assert_eq!(rows[1].id, r1.id);
        assert_eq!(rows[1].scroll_y_max, 950, "prior visit's mark preserved");
    }

    #[test]
    fn history_record_search_dedups_within_5s() {
        let mut db = db();
        let id1 = db
            .history_record_search("borrow checker", 1_700_000_000, "operator")
            .unwrap();
        let id2 = db
            .history_record_search("borrow checker", 1_700_000_003, "operator")
            .unwrap();
        assert_eq!(id1, id2, "same query within 5s → same row");

        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows.len(), 1);
    }

    /// v0.34 X1 — search dedup is per (query, user): alice+bob within 5s
    /// → TWO rows; alice twice within 5s → ONE row.
    #[test]
    fn history_record_search_two_users_within_5s_are_independent() {
        let mut db = db();
        let a = db
            .history_record_search("borrow checker", 1_700_000_000, "alice")
            .unwrap();
        let b = db
            .history_record_search("borrow checker", 1_700_000_002, "bob")
            .unwrap();
        assert_ne!(a, b, "different users must not share a search-dedup row");

        let a2 = db
            .history_record_search("borrow checker", 1_700_000_004, "alice")
            .unwrap();
        assert_eq!(a2, a, "same user + same query within 5s → same row");

        let rows = db.history_list(10, None, Some("search"), None).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.user == "alice"));
        assert!(rows.iter().any(|r| r.user == "bob"));
    }

    #[test]
    fn history_record_search_new_row_after_5s_or_different_query() {
        let mut db = db();
        db.history_record_search("rust", 1_700_000_000, "operator")
            .unwrap();
        db.history_record_search("rust", 1_700_000_010, "operator")
            .unwrap(); // > 5s
        db.history_record_search("python", 1_700_000_011, "operator")
            .unwrap(); // different query
        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn history_record_comment_always_inserts() {
        let mut db = db();
        db.history_record_comment("art", "c-1", 1_700_000_000, "operator")
            .unwrap();
        db.history_record_comment("art", "c-2", 1_700_000_010, "operator")
            .unwrap();
        let rows = db.history_list(10, None, Some("comment"), None).unwrap();
        assert_eq!(rows.len(), 2);
        // Newest first.
        assert_eq!(rows[0].comment_id.as_deref(), Some("c-2"));
        assert_eq!(rows[1].comment_id.as_deref(), Some("c-1"));
    }

    /// v0.40 TN2 — the delete that keeps a private note off the ledger. The
    /// predicate is the whole contract: it must remove ONLY that artifact's
    /// row for that comment id, must not touch another artifact that happens
    /// to carry the same comment id, and must not touch the `open`/`search`
    /// rows that share the table.
    #[test]
    fn history_forget_comment_removes_only_that_comments_row() {
        let mut db = db();
        db.history_record_comment("art", "c-1", 1_700_000_000, "operator")
            .unwrap();
        db.history_record_comment("art", "c-2", 1_700_000_010, "operator")
            .unwrap();
        db.history_record_comment("other", "c-1", 1_700_000_020, "operator")
            .unwrap();
        db.history_record_open("art", 1_700_000_030, None, "operator")
            .unwrap();

        assert_eq!(db.history_forget_comment("art", "c-1").unwrap(), 1);
        let rows = db.history_list(10, None, Some("comment"), None).unwrap();
        assert_eq!(rows.len(), 2, "one row per remaining comment: {rows:?}");
        assert!(rows.iter().all(|r| {
            r.comment_id.as_deref() != Some("c-1") || r.artifact_id.as_deref() == Some("other")
        }));
        // The `open` row for the same artifact is untouched, and a repeat
        // delete is a 0-row no-op (the transition can only fire once).
        assert_eq!(
            db.history_list(10, None, Some("open"), None).unwrap().len(),
            1
        );
        assert_eq!(db.history_forget_comment("art", "c-1").unwrap(), 0);
    }

    #[test]
    fn history_list_filters_by_kind_and_before_cursor() {
        let mut db = db();
        db.history_record_open("a", 1_700_000_000, None, "operator")
            .unwrap();
        db.history_record_search("q", 1_700_000_100, "operator")
            .unwrap();
        db.history_record_comment("a", "c-1", 1_700_000_200, "operator")
            .unwrap();
        db.history_record_open("b", 1_700_000_300, None, "operator")
            .unwrap();

        // No filter, no cursor.
        assert_eq!(db.history_list(10, None, None, None).unwrap().len(), 4);
        // Kind filter.
        assert_eq!(
            db.history_list(10, None, Some("open"), None).unwrap().len(),
            2
        );
        assert_eq!(
            db.history_list(10, None, Some("search"), None)
                .unwrap()
                .len(),
            1
        );
        // Cursor: only rows strictly older than the cursor.
        let older = db
            .history_list(10, Some(1_700_000_200), None, None)
            .unwrap();
        assert_eq!(older.len(), 2);
        assert!(older.iter().all(|r| r.started_at_unix < 1_700_000_200));
    }

    #[test]
    fn history_list_limit_clamps_rows() {
        let mut db = db();
        for i in 0..7 {
            db.history_record_search(&format!("q-{i}"), 1_700_000_000 + i, "operator")
                .unwrap();
        }
        let rows = db.history_list(3, None, None, None).unwrap();
        assert_eq!(rows.len(), 3);
        // Newest first — last inserted has the largest started_at.
        assert_eq!(rows[0].query.as_deref(), Some("q-6"));
    }

    // --- shares (kb share registry, V0004) --------------------------------

    fn sample_share(name: &str, target: &str) -> ShareRow {
        ShareRow {
            name: name.to_string(),
            target: target.to_string(),
            host: "cloudflare-pages".to_string(),
            deployed_url: format!("https://{name}.pages.dev"),
            gate: Some("email:example.com".to_string()),
            cf_account_id: Some("acct".to_string()),
            pages_project: Some(name.to_string()),
            cf_deployment_id: Some("dep-1".to_string()),
            access_app_id: Some("app-1".to_string()),
            access_policy_id: Some("pol-1".to_string()),
            github_repo: None,
            created_at_unix: 1_700_000_000,
            updated_at_unix: 1_700_000_000,
        }
    }

    #[test]
    fn shares_insert_list_get_delete_round_trip() {
        let mut db = db();
        let row = sample_share("kb-share-foo-abc123", "research/foo.html");
        db.shares_insert(&row).unwrap();

        let list = db.shares_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], row);

        let got = db.shares_get("kb-share-foo-abc123").unwrap().unwrap();
        assert_eq!(got, row);
        assert!(db.shares_get("missing").unwrap().is_none());

        let n = db.shares_delete("kb-share-foo-abc123").unwrap();
        assert_eq!(n, 1);
        assert!(db.shares_list().unwrap().is_empty());
        assert_eq!(
            db.shares_delete("kb-share-foo-abc123").unwrap(),
            0,
            "deleting a missing share affects 0 rows"
        );
    }

    #[test]
    fn shares_insert_upsert_preserves_created_at() {
        let mut db = db();
        let mut row = sample_share("kb-share-bar-xyz", "research/bar.html");
        db.shares_insert(&row).unwrap();
        // Simulate --update: same name, new url + deployment + bumped updated_at.
        row.deployed_url = "https://kb-share-bar-xyz.pages.dev/v2".to_string();
        row.cf_deployment_id = Some("dep-2".to_string());
        row.updated_at_unix = 1_700_009_999;
        db.shares_insert(&row).unwrap();

        let list = db.shares_list().unwrap();
        assert_eq!(list.len(), 1, "upsert on name, not a second row");
        assert_eq!(
            list[0].created_at_unix, 1_700_000_000,
            "created_at preserved across --update"
        );
        assert_eq!(list[0].updated_at_unix, 1_700_009_999);
        assert_eq!(list[0].cf_deployment_id.as_deref(), Some("dep-2"));
    }

    #[test]
    fn shares_get_by_target_returns_most_recent() {
        let mut db = db();
        let mut a = sample_share("kb-share-t-1", "research/t.html");
        a.created_at_unix = 1_700_000_000;
        db.shares_insert(&a).unwrap();
        let mut b = sample_share("kb-share-t-2", "research/t.html");
        b.created_at_unix = 1_700_000_500;
        db.shares_insert(&b).unwrap();

        let got = db.shares_get_by_target("research/t.html").unwrap().unwrap();
        assert_eq!(got.name, "kb-share-t-2", "most recent by created_at");
        assert!(db.shares_get_by_target("nope").unwrap().is_none());
    }

    // --- doc_first_seen (v0.33 X2) ----------------------------------------

    #[test]
    fn first_seen_insert_ignore_is_idempotent() {
        let mut db = db();
        assert!(db.first_seen_is_empty().unwrap());
        assert!(db.first_seen_insert_ignore("art-a", 100).unwrap());
        assert!(!db.first_seen_insert_ignore("art-a", 999).unwrap());
        let map = db
            .first_seen_for_ids(&["art-a".into(), "missing".into()])
            .unwrap();
        assert_eq!(map.get("art-a"), Some(&100), "original ts preserved");
        assert!(!map.contains_key("missing"));
        assert!(!db.first_seen_is_empty().unwrap());
    }

    #[test]
    fn first_seen_newest_is_the_latest_arrival() {
        let mut db = db();
        assert_eq!(db.first_seen_newest().unwrap(), None);
        for (id, ts) in [("a", 20), ("b", 30), ("c", 10)] {
            db.first_seen_insert_ignore(id, ts).unwrap();
        }
        assert_eq!(db.first_seen_newest().unwrap(), Some(30));
    }

    #[test]
    fn first_seen_seed_insert_or_ignore() {
        let mut db = db();
        let n = db
            .first_seen_seed(&[
                ("a".into(), 10),
                ("b".into(), 20),
                ("a".into(), 99), // duplicate id in batch — second OR IGNORE
            ])
            .unwrap();
        // Two successful inserts; the third conflicts with the first.
        assert_eq!(n, 2);
        let map = db.first_seen_for_ids(&["a".into(), "b".into()]).unwrap();
        assert_eq!(map.get("a"), Some(&10));
        assert_eq!(map.get("b"), Some(&20));
    }

    #[test]
    fn first_seen_coalesce_prefers_created_then_mtime_then_indexed() {
        assert_eq!(
            Db::first_seen_coalesce_ts(Some(1), Some(2), Some(3)),
            Some(1)
        );
        assert_eq!(Db::first_seen_coalesce_ts(None, Some(2), Some(3)), Some(2));
        assert_eq!(Db::first_seen_coalesce_ts(None, None, Some(3)), Some(3));
        assert_eq!(Db::first_seen_coalesce_ts(None, None, None), None);
    }

    #[test]
    fn first_seen_rekeys_on_relocate_cascade() {
        let mut db = db();
        db.first_seen_insert_ignore("oldid0000001", 42).unwrap();
        // Minimal moves intent so cascade can complete.
        let mid = db
            .moves_insert_intent("oldid0000001", "newid0000001", "old.html", "new.html", 1000)
            .unwrap();
        db.cascade_relocate_doc(
            "oldid0000001",
            "newid0000001",
            "old.html",
            "new.html",
            mid,
            1001,
        )
        .unwrap();
        let map = db
            .first_seen_for_ids(&["oldid0000001".into(), "newid0000001".into()])
            .unwrap();
        assert!(!map.contains_key("oldid0000001"));
        assert_eq!(map.get("newid0000001"), Some(&42));
    }

    // --- corkboard (anchor bookmarks, V0005) ------------------------------

    #[test]
    fn corkboard_starts_empty() {
        let db = db();
        assert!(db.corkboard_list().unwrap().is_empty());
        assert_eq!(db.corkboard_count().unwrap(), 0);
        assert!(!db.corkboard_contains("abc").unwrap());
    }

    #[test]
    fn corkboard_add_then_list_and_contains() {
        let mut db = db();
        assert!(db.corkboard_add("abcdef012345", 1_700_000_000).unwrap());
        assert!(db.corkboard_add("zzz000000000", 1_700_000_500).unwrap());
        let list = db.corkboard_list().unwrap();
        assert_eq!(list.len(), 2);
        // Newest first.
        assert_eq!(list[0].artifact_id, "zzz000000000");
        assert_eq!(list[1].artifact_id, "abcdef012345");
        assert!(db.corkboard_contains("abcdef012345").unwrap());
        assert_eq!(db.corkboard_count().unwrap(), 2);
    }

    #[test]
    fn corkboard_add_is_idempotent_and_preserves_original_created_at() {
        let mut db = db();
        assert!(db.corkboard_add("abc", 1_700_000_000).unwrap());
        // Second add returns false (already present) and must NOT overwrite
        // the original created_at, so the user's original pin time wins.
        assert!(!db.corkboard_add("abc", 1_700_999_999).unwrap());
        let list = db.corkboard_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].created_at_unix, 1_700_000_000);
    }

    #[test]
    fn corkboard_remove_is_idempotent() {
        let mut db = db();
        db.corkboard_add("abc", 1_700_000_000).unwrap();
        assert!(db.corkboard_remove("abc").unwrap());
        // Second remove returns false (no-op); both calls leave the row gone.
        assert!(!db.corkboard_remove("abc").unwrap());
        assert!(db.corkboard_list().unwrap().is_empty());
    }

    #[test]
    fn corkboard_remove_nonexistent_returns_false() {
        let mut db = db();
        assert!(!db.corkboard_remove("never-pinned").unwrap());
    }

    #[test]
    fn pinned_memories_add_remove_and_set_round_trip() {
        let mut db = db();
        assert!(db.pinned_memories_set().unwrap().is_empty());
        assert!(db.pinned_memory_add("mem-a", 1_700_000_000).unwrap());
        // Idempotent.
        assert!(!db.pinned_memory_add("mem-a", 1_700_000_999).unwrap());
        assert!(db.pinned_memory_add("mem-b", 1_700_000_500).unwrap());
        let set = db.pinned_memories_set().unwrap();
        assert!(set.contains("mem-a"));
        assert!(set.contains("mem-b"));
        assert_eq!(set.len(), 2);
        assert!(db.pinned_memory_remove("mem-a").unwrap());
        assert!(!db.pinned_memory_remove("mem-a").unwrap());
        let set = db.pinned_memories_set().unwrap();
        assert_eq!(set.len(), 1);
        assert!(set.contains("mem-b"));
    }

    // --- Memory links (V0010 / V0011) -----------------------------------

    #[test]
    fn memory_links_start_empty() {
        let db = db();
        assert!(db.memory_links_for("nope").unwrap().is_empty());
        assert!(db.memory_links_all().unwrap().is_empty());
        assert!(!db.memory_links_seeded_has("nope").unwrap());
    }

    #[test]
    fn memory_link_add_is_idempotent_and_remove_round_trips() {
        let mut db = db();
        assert!(db.memory_link_add("mem-a", "kb-x", 1_700_000_000).unwrap());
        // Same (artifact, kb) pair — no-op.
        assert!(!db.memory_link_add("mem-a", "kb-x", 1_700_000_999).unwrap());
        assert!(db.memory_link_add("mem-a", "kb-y", 1_700_000_500).unwrap());
        assert!(db.memory_link_add("mem-a", "*", 1_700_000_500).unwrap());

        let mut links = db.memory_links_for("mem-a").unwrap();
        links.sort();
        assert_eq!(links, vec!["*", "kb-x", "kb-y"]);

        assert!(db.memory_link_remove("mem-a", "kb-x").unwrap());
        assert!(!db.memory_link_remove("mem-a", "kb-x").unwrap());
        let mut links = db.memory_links_for("mem-a").unwrap();
        links.sort();
        assert_eq!(links, vec!["*", "kb-y"]);
    }

    #[test]
    fn memory_links_replace_drops_then_inserts_atomically() {
        let mut db = db();
        db.memory_link_add("mem-a", "kb-x", 1_700_000_000).unwrap();
        db.memory_link_add("mem-a", "kb-y", 1_700_000_000).unwrap();
        db.memory_link_add("mem-a", "*", 1_700_000_000).unwrap();
        db.memory_links_replace(
            "mem-a",
            &["kb-z".to_string(), "kb-w".to_string()],
            false,
            1_700_000_500,
        )
        .unwrap();
        let mut links = db.memory_links_for("mem-a").unwrap();
        links.sort();
        assert_eq!(links, vec!["kb-w", "kb-z"]);
    }

    #[test]
    fn memory_links_replace_with_global_adds_sentinel() {
        let mut db = db();
        db.memory_links_replace("mem-a", &["kb-z".to_string()], true, 1_700_000_500)
            .unwrap();
        let mut links = db.memory_links_for("mem-a").unwrap();
        links.sort();
        assert_eq!(links, vec!["*", "kb-z"]);
    }

    #[test]
    fn memory_links_remove_all_clears_links_and_seeded_tombstone() {
        let mut db = db();
        db.memory_link_add("mem-a", "kb-x", 1_700_000_000).unwrap();
        db.memory_links_seeded_mark("mem-a", 1_700_000_000).unwrap();
        assert!(db.memory_links_seeded_has("mem-a").unwrap());

        db.memory_links_remove_all("mem-a").unwrap();
        assert!(db.memory_links_for("mem-a").unwrap().is_empty());
        assert!(!db.memory_links_seeded_has("mem-a").unwrap());
    }

    #[test]
    fn memory_links_all_groups_by_artifact() {
        let mut db = db();
        db.memory_link_add("mem-a", "kb-x", 1_700_000_000).unwrap();
        db.memory_link_add("mem-a", "*", 1_700_000_000).unwrap();
        db.memory_link_add("mem-b", "kb-y", 1_700_000_000).unwrap();
        let all = db.memory_links_all().unwrap();
        assert_eq!(all.len(), 2);
        let a = all.get("mem-a").unwrap();
        assert!(a.contains("*"));
        assert!(a.contains("kb-x"));
        let b = all.get("mem-b").unwrap();
        assert!(b.contains("kb-y"));
    }

    #[test]
    fn memory_links_seeded_mark_is_idempotent() {
        let mut db = db();
        db.memory_links_seeded_mark("mem-a", 1_700_000_000).unwrap();
        // Second call must not error.
        db.memory_links_seeded_mark("mem-a", 1_700_000_999).unwrap();
        assert!(db.memory_links_seeded_has("mem-a").unwrap());
    }

    #[test]
    fn corkboard_list_sorts_newest_first_with_id_tiebreak() {
        // Two rows with the same created_at must come back in a stable
        // order — the index `idx_corkboard_created` declares DESC on
        // `created_at` only; the secondary sort by `artifact_id ASC` is
        // enforced by the query. Pin this so a future migration that
        // reorders the index doesn't silently corrupt list ordering.
        let mut db = db();
        db.corkboard_add("aaa", 1_700_000_000).unwrap();
        db.corkboard_add("bbb", 1_700_000_000).unwrap();
        db.corkboard_add("ccc", 1_700_000_500).unwrap();
        let list = db.corkboard_list().unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.artifact_id.as_str()).collect();
        assert_eq!(ids, vec!["ccc", "aaa", "bbb"]);
    }

    // --- Sessions (V0008) ----------------------------------------------

    fn session_row(artifact_id: &str, sid: &str, started_at: i64) -> SessionRow {
        SessionRow {
            artifact_id: artifact_id.into(),
            session_id: sid.into(),
            started_at,
            ended_at: started_at + 600,
            message_count: 42,
            first_user_prompt: Some("hello there".into()),
            source_relative: format!("sessions/session-{started_at}-{sid}.html"),
            title: Some("a readable title".into()),
            cwd: Some("/home/user/project/kb".into()),
            git_branch: Some("main".into()),
            files_read_count: 3,
            files_edited_count: 2,
            token_total: 12_345,
            tool_calls: 9,
            model: Some("claude-opus-4-8".into()),
            error_count: 1,
            subagent_count: 1,
            subagent_tokens: 5_000,
            subagent_tool_calls: 4,
            subagent_files_edited: 1,
            subagent_launched_unstatted: 0,
            project_key: Some("-home-user-project-kb".into()),
            repo_root: Some("/home/user/project/kb".into()),
            harness: "claude".into(),
            cc_version: Some("2.1.0".into()),
            last_assistant_text: Some("Deploy is complete and verified.".into()),
            all_cwds: None,
            commit_count: 1,
            user_turns: 5,
            active_secs: 300,
            substance: Some("substantive".into()),
            segment_of: None,
            segment_idx: None,
            evidence_json: None,
            ..Default::default()
        }
    }

    #[test]
    fn sessions_active_since_includes_straddlers_and_newest_capture_only() {
        let mut db = db();
        // Started before the watermark, ended after it: a straddler.
        let mut straddler = session_row("art-strad", "sid-strad", 1_000);
        straddler.ended_at = 5_000;
        db.sessions_upsert(&straddler).unwrap();
        // Ended before the watermark: out.
        let mut old = session_row("art-old", "sid-old", 1_000);
        old.ended_at = 1_500;
        db.sessions_upsert(&old).unwrap();
        // Two captures of one session_id, both active: one row (the newest).
        let mut cap1 = session_row("art-multi-1", "sid-multi", 3_000);
        cap1.ended_at = 3_100;
        db.sessions_upsert(&cap1).unwrap();
        let mut cap2 = session_row("art-multi-2", "sid-multi", 3_200);
        cap2.ended_at = 3_300;
        db.sessions_upsert(&cap2).unwrap();

        let rows = db.sessions_active_since(2_000, 50).unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        assert!(ids.contains(&"sid-strad"), "straddler is in: {ids:?}");
        assert!(
            !ids.contains(&"sid-old"),
            "ended before since is out: {ids:?}"
        );
        assert_eq!(
            ids.iter().filter(|s| **s == "sid-multi").count(),
            1,
            "two captures of one session_id yield one row: {ids:?}"
        );
        let multi = rows.iter().find(|r| r.session_id == "sid-multi").unwrap();
        assert_eq!(multi.artifact_id, "art-multi-2");
        // The bound is exclusive.
        assert!(db
            .sessions_active_since(5_000, 50)
            .unwrap()
            .iter()
            .all(|r| r.session_id != "sid-strad"));
    }

    #[test]
    fn sessions_active_since_orders_by_activity_and_honours_limit() {
        let mut db = db();
        for (aid, sid, start, end) in [
            ("a1", "sid-a", 100, 900),
            ("b1", "sid-b", 500, 600),
            ("c1", "sid-c", 700, 700),
            ("d1", "sid-d", 800, 1_000),
        ] {
            let mut r = session_row(aid, sid, start);
            r.ended_at = end;
            db.sessions_upsert(&r).unwrap();
        }
        let ids = |rows: Vec<SessionRow>| -> Vec<String> {
            rows.into_iter().map(|r| r.session_id).collect()
        };
        assert_eq!(
            ids(db.sessions_active_since(0, 50).unwrap()),
            ["sid-d", "sid-a", "sid-c", "sid-b"],
            "ordered by MAX(ended_at, started_at) desc"
        );
        assert_eq!(
            ids(db.sessions_active_since(0, 2).unwrap()),
            ["sid-d", "sid-a"],
            "limit keeps the newest"
        );
    }

    #[test]
    fn sessions_active_between_leaves_out_what_started_at_or_after_the_end() {
        let mut db = db();
        for (aid, sid, start, end) in [
            ("before", "sid-before", 100, 1_000),
            ("inside", "sid-inside", 1_100, 1_200),
            ("over", "sid-over", 900, 9_000),
            ("edge", "sid-edge", 2_000, 2_100),
            ("after", "sid-after", 3_000, 3_100),
        ] {
            let mut r = session_row(aid, sid, start);
            r.ended_at = end;
            db.sessions_upsert(&r).unwrap();
        }
        let ids = |limit: u32| -> Vec<String> {
            let rows = db.sessions_active_between(1_000, 2_000, limit).unwrap();
            rows.into_iter().map(|r| r.session_id).collect()
        };
        assert_eq!(ids(50), ["sid-over", "sid-inside"]);
        // Later sessions do not use up the limit of an earlier window.
        assert_eq!(ids(2), ["sid-over", "sid-inside"]);
    }

    #[test]
    fn a_session_is_in_a_period_its_span_touches() {
        let mut db = db();
        for (sid, start, end) in [
            ("before", 100, 999),
            ("into", 100, 1_000),
            ("inside", 1_100, 1_200),
            ("around", 100, 9_000),
            ("out-of", 1_999, 3_000),
            ("after", 2_000, 2_100),
            // An end before the start: the start counts.
            ("no-end", 1_500, 0),
        ] {
            let mut r = session_row(sid, sid, start);
            r.ended_at = end;
            db.sessions_upsert(&r).unwrap();
        }
        let kept = |from: Option<i64>, until: Option<i64>| {
            let scope = SessionScope {
                from,
                until,
                ..Default::default()
            };
            db.sessions_in_scope(&scope).unwrap()
        };
        assert_eq!(
            kept(Some(1_000), Some(2_000)),
            ["around", "inside", "into", "no-end", "out-of"]
        );
        assert_eq!(kept(Some(2_001), None), ["after", "around", "out-of"]);
        assert_eq!(kept(None, Some(101)), ["around", "before", "into"]);
        assert_eq!(kept(None, None).len(), 7);

        let recent = SessionScope {
            from: Some(1_000),
            ..Default::default()
        };
        let plan = query_plan(&db, &Db::sessions_in_scope_sql(&recent).0);
        assert_seeks(&plan, "idx_sessions_newest_activity");
    }

    #[test]
    fn a_scope_joins_project_folder_and_tool_over_the_newest_captures() {
        let mut db = db();
        let mut put = |aid: &str, sid: &str, at: i64, cwd: Option<&str>, harness: &str| {
            let mut r = session_row(aid, sid, at);
            r.cwd = cwd.map(str::to_string);
            r.repo_root = None;
            r.project_key = cwd.map(crate::session_bundle::claude_project_slug);
            r.harness = harness.into();
            db.sessions_upsert(&r).unwrap();
        };
        put("a", "a", 10, Some("/w/garden"), "omp");
        put("b", "b", 10, Some("/w/garden/"), "claude");
        put("c", "c", 10, Some("/x/garden"), "claude");
        put("d", "d", 10, Some("/w/my-garden"), "claude");
        put("e", "e", 10, Some("/w/garden/tools"), "codex");
        put("f", "f", 10, None, "omp");
        // Moved to another folder since: only where it is now counts.
        put("g-1", "g", 10, Some("/w/garden"), "omp");
        put("g-2", "g", 20, Some("/w/kitchen"), "omp");

        let folder = |f: &str| SessionScope {
            folder: Some(f.to_string()),
            ..Default::default()
        };
        let kept = |scope: &SessionScope| db.sessions_in_scope(scope).unwrap();
        assert_eq!(kept(&folder("garden")), ["a", "b", "c"]);
        assert_eq!(kept(&folder("/w/garden")), ["a"]);
        assert_eq!(kept(&folder("w/garden")), [""; 0]);
        assert_eq!(kept(&folder("%")), [""; 0]);

        let tool = |tools: &[&str]| SessionScope {
            harness: tools.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        };
        assert_eq!(kept(&tool(&["omp"])), ["a", "f", "g-2"]);
        assert_eq!(kept(&tool(&["codex", "omp"])), ["a", "e", "f", "g-2"]);

        let rule = crate::sessions::ProjectRule::default();
        let mut all = SessionScope {
            project: rule.filter("-w-garden"),
            ..Default::default()
        };
        assert!(kept(&all).contains(&"a".to_string()));
        assert!(!kept(&all).contains(&"c".to_string()));
        all.folder = Some("garden".into());
        all.harness = vec!["omp".into()];
        all.from = Some(0);
        all.until = Some(11);
        assert_eq!(kept(&all), ["a"]);
        assert!(!all.keeps_all());
        assert!(SessionScope::default().keeps_all());
    }

    #[test]
    fn usage_by_time_reads_the_newest_captures_of_the_window_only() {
        let mut db = db();
        let mut rows = Vec::new();
        for (aid, sid, start, end) in [
            ("old", "sid-old", 100, 1_999),
            ("long", "sid-long", 100, 2_000),
            ("first", "sid-two", 2_100, 2_200),
            ("second", "sid-two", 2_150, 2_300),
        ] {
            let mut r = session_row(aid, sid, start);
            r.ended_at = end;
            rows.push(r);
        }
        rows[1].segment_of = Some("raw".into());
        rows[3].segment_of = Some("raw".into());
        rows[3].root_session_id = Some("root".into());
        for r in &rows {
            db.sessions_upsert(r).unwrap();
        }
        assert_eq!(db.sessions_set_usage("long", "a", false).unwrap(), 1);
        let got: Vec<_> = db
            .sessions_usage_since(2_000, 50)
            .unwrap()
            .into_iter()
            .map(|r| (r.session_id, r.root_id, r.active_at, r.usage_json))
            .collect();
        let row = |sid: &str, root: &str, at: i64, usage: Option<&str>| {
            (
                sid.to_string(),
                root.to_string(),
                at,
                usage.map(str::to_string),
            )
        };
        assert_eq!(
            got,
            [
                row("sid-two", "root", 2_300, None),
                row("sid-long", "raw", 2_000, Some("a")),
            ]
        );
        assert_eq!(db.sessions_usage_since(0, 1).unwrap().len(), 1);
        // What is missing is the newest capture without it, in the window.
        let missing = db.sessions_usage_missing(2_000, 50).unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].0, "second");
        assert_eq!(missing[0].1, rows[3].source_relative);
        // The background count never writes over a capture's own.
        assert_eq!(db.sessions_set_usage("long", "b", true).unwrap(), 0);
        assert_eq!(db.sessions_set_usage("second", "c", true).unwrap(), 1);
        assert!(db.sessions_usage_missing(2_000, 50).unwrap().is_empty());
        // And a list row that is written again keeps it.
        db.sessions_upsert(&rows[1]).unwrap();
        let long = db.sessions_usage_since(2_000, 50).unwrap().remove(1);
        assert_eq!(long.usage_json.as_deref(), Some("a"));
    }

    #[test]
    fn sessions_backfill_project_key_dry_run_leaves_rows_apply_fills_nulls() {
        let mut db = db();

        let mut with_root = session_row("art-root", "sid-root", 1_700_000_100);
        with_root.project_key = None;
        with_root.repo_root = Some("/tmp/kb".into());
        with_root.cwd = Some("/tmp/kb/subdir".into());
        db.sessions_upsert(&with_root).unwrap();

        let mut cwd_only = session_row("art-cwd", "sid-cwd", 1_700_000_200);
        cwd_only.project_key = None;
        cwd_only.repo_root = Some(String::new());
        cwd_only.cwd = Some("/tmp/other/".into());
        db.sessions_upsert(&cwd_only).unwrap();

        let mut kept = session_row("art-keep", "sid-keep", 1_700_000_300);
        kept.project_key = Some("already-set".into());
        kept.repo_root = Some("/tmp/should-not-overwrite".into());
        kept.cwd = Some("/tmp/should-not-overwrite".into());
        db.sessions_upsert(&kept).unwrap();

        let fields = |db: &Db, sid: &str| {
            let row = db.sessions_get(sid).unwrap().unwrap();
            (row.project_key, row.repo_root, row.cwd)
        };
        let before_root = fields(&db, "sid-root");
        let before_cwd = fields(&db, "sid-cwd");
        let before_keep = fields(&db, "sid-keep");
        assert!(before_root.0.is_none());
        assert!(before_cwd.0.is_none());
        assert_eq!(before_keep.0.as_deref(), Some("already-set"));

        assert_eq!(db.sessions_backfill_project_key(false).unwrap(), (2, 0));
        assert_eq!(fields(&db, "sid-root"), before_root);
        assert_eq!(fields(&db, "sid-cwd"), before_cwd);
        assert_eq!(fields(&db, "sid-keep"), before_keep);

        assert_eq!(db.sessions_backfill_project_key(true).unwrap(), (2, 2));
        let after_root = fields(&db, "sid-root");
        let after_cwd = fields(&db, "sid-cwd");
        let after_keep = fields(&db, "sid-keep");
        assert_eq!(
            after_root.0.as_deref(),
            Some(crate::session_bundle::project_key_of("/tmp/kb").as_str())
        );
        assert_ne!(
            after_root.0.as_deref(),
            Some(crate::session_bundle::project_key_of("/tmp/kb/subdir").as_str())
        );
        assert_eq!(after_root.1.as_deref(), Some("/tmp/kb"));
        assert_eq!(after_root.2.as_deref(), Some("/tmp/kb/subdir"));
        assert_eq!(
            after_cwd.0.as_deref(),
            Some(crate::session_bundle::project_key_of("/tmp/other/").as_str())
        );
        assert_eq!(after_cwd.1.as_deref(), Some(""));
        assert_eq!(after_cwd.2.as_deref(), Some("/tmp/other/"));
        assert_eq!(after_keep.0.as_deref(), Some("already-set"));
        assert_eq!(after_keep.1.as_deref(), Some("/tmp/should-not-overwrite"));
        assert_eq!(after_keep.2.as_deref(), Some("/tmp/should-not-overwrite"));

        assert_eq!(db.sessions_backfill_project_key(true).unwrap(), (0, 0));
        assert_eq!(fields(&db, "sid-root").0, after_root.0);
        assert_eq!(fields(&db, "sid-cwd").0, after_cwd.0);
        assert_eq!(fields(&db, "sid-keep").0.as_deref(), Some("already-set"));
    }

    #[test]
    fn sessions_research_rollup_groups_counts_and_excludes_cwdless() {
        let mut db = db();
        let row = |aid: &str, sid: &str, cwd: Option<&str>| SessionRow {
            cwd: cwd.map(|s| s.into()),
            ..session_row(aid, sid, 1_700_000_000)
        };
        db.sessions_upsert(&row("a1", "s-a1", Some("/p/a")))
            .unwrap();
        db.sessions_upsert(&row("a2", "s-a2", Some("/p/a")))
            .unwrap();
        db.sessions_upsert(&row("b1", "s-b1", Some("/p/b")))
            .unwrap();
        db.sessions_upsert(&row("n1", "s-n1", None)).unwrap();
        let research = |aid: &str, sid: &str, items: &[(&str, &str)]| -> Vec<SessionResearchRow> {
            items
                .iter()
                .enumerate()
                .map(|(i, (k, q))| SessionResearchRow {
                    artifact_id_session: aid.into(),
                    session_id: sid.into(),
                    seq: i as i64,
                    kind: (*k).into(),
                    query: (*q).into(),
                })
                .collect()
        };
        db.session_research_replace("a1", &research("a1", "s-a1", &[("kb_search", "reranker")]))
            .unwrap();
        db.session_research_replace("a2", &research("a2", "s-a2", &[("kb_search", "reranker")]))
            .unwrap();
        db.session_research_replace("b1", &research("b1", "s-b1", &[("kb_search", "invoice")]))
            .unwrap();
        db.session_research_replace("n1", &research("n1", "s-n1", &[("kb_search", "ignored")]))
            .unwrap();
        let roll = db
            .sessions_research_rollup(&Default::default(), &[])
            .unwrap();
        let reranker = roll
            .iter()
            .find(|r| r.cwd == "/p/a" && r.query == "reranker")
            .expect("/p/a reranker aggregate");
        assert_eq!(reranker.count, 2, "run in both /p/a sessions");
        assert_eq!(reranker.sessions, 2);
        assert_eq!(reranker.kind, "kb_search");
        assert!(roll.iter().any(|r| r.cwd == "/p/b" && r.query == "invoice"));
        assert!(
            !roll.iter().any(|r| r.query == "ignored"),
            "folder-less session excluded"
        );
    }

    // --- W4/R8/ADD-2 — the grokclaude job join --------------------------

    #[test]
    fn session_research_by_job_finds_grok_job_rows_across_sessions() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s-a1", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("b1", "s-b1", 1_700_000_100))
            .unwrap();
        let ulid = "01KY9XHCWKWBJSFDHW70G56HYY";
        db.session_research_replace(
            "a1",
            &[SessionResearchRow {
                artifact_id_session: "a1".into(),
                session_id: "s-a1".into(),
                seq: 0,
                kind: "grok_job".into(),
                query: ulid.into(),
            }],
        )
        .unwrap();
        // A different kind + a different ulid on another session must not
        // pollute the join (kind filter + exact query match).
        db.session_research_replace(
            "b1",
            &[
                SessionResearchRow {
                    artifact_id_session: "b1".into(),
                    session_id: "s-b1".into(),
                    seq: 0,
                    kind: "kb_search".into(),
                    query: ulid.into(),
                },
                SessionResearchRow {
                    artifact_id_session: "b1".into(),
                    session_id: "s-b1".into(),
                    seq: 1,
                    kind: "grok_job".into(),
                    query: "01KY7RB2CBNVC7SB7Z9XR4Y9D1".into(),
                },
            ],
        )
        .unwrap();

        let hits = db.session_research_by_job(ulid).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].session_id, "s-a1");
        assert_eq!(hits[0].kind, "grok_job");
        assert!(
            db.session_research_by_job("no-such-ulid")
                .unwrap()
                .is_empty(),
            "an unknown ulid must return no matches"
        );
    }

    #[test]
    fn session_research_by_job_scopes_to_newest_capture() {
        // #11 — two captures of ONE session_id; only the NEWER capture's
        // grok_job row must surface (mirrors funnel_and_rollup_dedup_multi_
        // capture's discipline, applied to the by-job join).
        let mut db = db();
        let sid = "s-multi";
        db.sessions_upsert(&session_row("old", sid, 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("new", sid, 1_700_000_500))
            .unwrap();
        let ulid = "01KY9XHCWKWBJSFDHW70G56HYY";
        db.session_research_replace(
            "old",
            &[SessionResearchRow {
                artifact_id_session: "old".into(),
                session_id: sid.into(),
                seq: 0,
                kind: "grok_job".into(),
                query: ulid.into(),
            }],
        )
        .unwrap();
        db.session_research_replace(
            "new",
            &[SessionResearchRow {
                artifact_id_session: "new".into(),
                session_id: sid.into(),
                seq: 0,
                kind: "grok_job".into(),
                query: ulid.into(),
            }],
        )
        .unwrap();

        let hits = db.session_research_by_job(ulid).unwrap();
        assert_eq!(
            hits.len(),
            1,
            "old capture must be collapsed away: {hits:?}"
        );
        assert_eq!(hits[0].artifact_id_session, "new");
    }

    #[test]
    fn funnel_and_rollup_dedup_multi_capture() {
        // #11 — two captures of ONE session (same session_id, newer started_at
        // on cap-new) each re-record the same research + read. The `COUNT(*)`
        // event totals must reflect the NEWEST capture only, not the union.
        let mut db = db();
        let row = |aid: &str, ts: i64| SessionRow {
            cwd: Some("/p/a".into()),
            ..session_row(aid, "s-dup", ts)
        };
        db.sessions_upsert(&row("cap-old", 1_700_000_000)).unwrap();
        db.sessions_upsert(&row("cap-new", 1_700_000_500)).unwrap();
        for cap in ["cap-old", "cap-new"] {
            db.session_research_replace(
                cap,
                &[SessionResearchRow {
                    artifact_id_session: cap.into(),
                    session_id: "s-dup".into(),
                    seq: 0,
                    kind: "kb_search".into(),
                    query: "reranker".into(),
                }],
            )
            .unwrap();
            db.session_files_replace(
                cap,
                &[SessionFileRow {
                    artifact_id_session: cap.into(),
                    session_id: "s-dup".into(),
                    path: "r1".into(),
                    basename: "r1".into(),
                    action: "read".into(),
                    in_corpus: false,
                    target_kb: None,
                    target_artifact_id: None,
                    via_subagent: false,
                }],
            )
            .unwrap();
        }
        // Rollup: the query is counted ONCE (newest capture), not twice.
        let roll = db
            .sessions_research_rollup(&Default::default(), &[])
            .unwrap();
        let r = roll
            .iter()
            .find(|r| r.cwd == "/p/a" && r.query == "reranker")
            .expect("reranker aggregate");
        assert_eq!(
            r.count, 1,
            "newest capture only — not doubled by 2 captures"
        );
        assert_eq!(r.sessions, 1);
        // Funnel: search + open event totals reflect one capture, not the union.
        let f = db
            .sessions_funnel_counts(None, &Default::default(), &[])
            .unwrap();
        assert_eq!(f.searched_events, 1, "1 search, not 2");
        assert_eq!(f.searched_sessions, 1);
        assert_eq!(f.opened_events, 1, "1 read, not 2");
    }

    /// #11 — two captures of ONE session both touch the same in-corpus
    /// artifact under a folder. `session_files_in_folder` must return the
    /// triple once, from the newest capture only (not once per Stop).
    #[test]
    fn session_files_in_folder_dedup_multi_capture() {
        let mut db = db();
        let row = |aid: &str, ts: i64| SessionRow {
            cwd: Some("/p/a".into()),
            ..session_row(aid, "s-dup", ts)
        };
        db.sessions_upsert(&row("cap-old", 1_700_000_000)).unwrap();
        db.sessions_upsert(&row("cap-new", 1_700_000_500)).unwrap();
        for cap in ["cap-old", "cap-new"] {
            let mut f = session_file(cap, "s-dup", "kb/x.html", "edit");
            f.in_corpus = true;
            f.target_kb = Some("kb".into());
            f.target_artifact_id = Some("abc123def456".into());
            db.session_files_replace(cap, &[f]).unwrap();
        }
        let hits = db.session_files_in_folder(Some("/p/a")).unwrap();
        assert_eq!(
            hits.len(),
            1,
            "newest capture only — not doubled by 2 captures: {hits:?}"
        );
        assert_eq!(hits[0].0, "s-dup");
        assert_eq!(hits[0].1, "kb");
        assert_eq!(hits[0].2, "abc123def456");
        // The edge must come from the newest capture's artifact_id (cap-new).
        let by_art = db.session_files_for_artifact("kb", "abc123def456").unwrap();
        assert_eq!(by_art.len(), 1);
        assert_eq!(by_art[0].artifact_id_session, "cap-new");
    }

    /// #11 — reverse lookups collapse multi-capture edges to the newest
    /// capture: two Stops re-recording the same touch must not double the
    /// "sessions that touched this file" edge set.
    #[test]
    fn session_files_reverse_lookups_dedup_multi_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        for cap in ["cap-old", "cap-new"] {
            let mut f = session_file(cap, "s-dup", "kb/sub.html", "edit");
            f.in_corpus = true;
            f.target_kb = Some("kb".into());
            f.target_artifact_id = Some("abc123def456".into());
            db.session_files_replace(cap, &[f]).unwrap();
        }
        let by_art = db.session_files_for_artifact("kb", "abc123def456").unwrap();
        assert_eq!(by_art.len(), 1, "no duplicate reverse edges: {by_art:?}");
        assert_eq!(by_art[0].artifact_id_session, "cap-new");
        let by_base = db.session_files_for_basename("sub.html").unwrap();
        assert_eq!(by_base.len(), 1, "no duplicate basename edges: {by_base:?}");
        assert_eq!(by_base[0].artifact_id_session, "cap-new");
    }

    /// Batch child-row APIs match N singular lookups on a multi-session,
    /// multi-capture fixture (newest-capture semantics, #11).
    #[test]
    fn batch_child_row_apis_match_singular_on_multi_capture() {
        let mut db = db();
        // Session A: two captures — only newest's children should surface.
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        // Session B: single capture.
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_200))
            .unwrap();
        for (cap, sid, seq_offset) in [
            ("a-old", "sid-a", 0i64),
            ("a-new", "sid-a", 0),
            ("b-only", "sid-b", 0),
        ] {
            db.session_commits_replace(
                cap,
                &[SessionCommitRow {
                    artifact_id_session: cap.into(),
                    session_id: sid.into(),
                    seq: seq_offset,
                    kind: "commit".into(),
                    sha: Some(format!("sha-{cap}")),
                    subject: Some(format!("subj-{cap}")),
                    ..Default::default()
                }],
            )
            .unwrap();
            db.session_decisions_replace(
                cap,
                &[SessionDecisionRow {
                    artifact_id_session: cap.into(),
                    session_id: sid.into(),
                    seq: seq_offset,
                    kind: "question".into(),
                    prompt: format!("q-{cap}"),
                    answer: Some("yes".into()),
                }],
            )
            .unwrap();
            db.session_research_replace(
                cap,
                &[SessionResearchRow {
                    artifact_id_session: cap.into(),
                    session_id: sid.into(),
                    seq: seq_offset,
                    kind: "kb_search".into(),
                    query: format!("q-{cap}"),
                }],
            )
            .unwrap();
        }
        // Overwrite a-new with a distinct newest-only payload so the batch
        // result is unambiguous (newest ≠ old).
        db.session_commits_replace(
            "a-new",
            &[SessionCommitRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "commit".into(),
                sha: Some("sha-a-new".into()),
                subject: Some("newest only".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        db.session_decisions_replace(
            "a-new",
            &[SessionDecisionRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "question".into(),
                prompt: "newest-q".into(),
                answer: Some("yes".into()),
            }],
        )
        .unwrap();
        db.session_research_replace(
            "a-new",
            &[SessionResearchRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "newest-search".into(),
            }],
        )
        .unwrap();

        let ids = vec!["sid-a".to_string(), "sid-b".to_string()];
        let batch_c = db.session_commits_for_sessions(&ids).unwrap();
        let batch_d = db.session_decisions_for_sessions(&ids).unwrap();
        let batch_r = db.session_research_for_sessions(&ids).unwrap();
        for sid in &ids {
            assert_eq!(
                batch_c.get(sid).cloned().unwrap_or_default(),
                db.session_commits_for_session(sid).unwrap(),
                "commits batch == singular for {sid}"
            );
            assert_eq!(
                batch_d.get(sid).cloned().unwrap_or_default(),
                db.session_decisions_for_session(sid).unwrap(),
                "decisions batch == singular for {sid}"
            );
            assert_eq!(
                batch_r.get(sid).cloned().unwrap_or_default(),
                db.session_research_for_session(sid).unwrap(),
                "research batch == singular for {sid}"
            );
        }
        // Newest-capture collapse: sid-a's commit subject is the newest one.
        assert_eq!(batch_c["sid-a"][0].subject.as_deref(), Some("newest only"));
        assert_eq!(batch_r["sid-a"][0].query, "newest-search");
        // Empty input is a no-op.
        assert!(db.session_commits_for_sessions(&[]).unwrap().is_empty());
    }

    /// Regression for the pre-existing invariant #11 self-correlation bug
    /// (the MI-W1.R review pass found and fixed the same bug class in
    /// `memory_recalls_counts_for_ids`; this fn had it too, undetected,
    /// because `batch_child_row_apis_match_singular_on_multi_capture` above
    /// only ever compares the batch fn against the ALSO-buggy singular fn —
    /// both self-correlate identically, so the comparison passes even when
    /// both are wrong). Two sessions: `sid-b`'s single capture is the
    /// GLOBAL-newest row in the whole `sessions` table, while `sid-a` has an
    /// older STALE capture (deliberately carrying an inflated, newer-looking
    /// `seq`/`query` so a leak is unmistakable) plus its own true-newest
    /// capture, which is NOT the global newest. A bare, unqualified
    /// `session_id` in `newest_capture_pred`'s correlated subquery binds to
    /// the subquery's own `sessions AS s2` range var instead of the outer
    /// `session_research` row, so the predicate collapses to "whichever
    /// session in the ENTIRE table is globally newest" (`sid-b`) — `sid-a`
    /// then silently vanishes from the result map entirely, rather than
    /// surfacing its own newest capture's rows.
    #[test]
    fn session_research_for_sessions_scopes_each_session_to_its_own_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_100))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        // sid-b's ONLY capture — also the GLOBAL max `started_at` in the table.
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_900))
            .unwrap();
        db.session_research_replace(
            "a-old",
            &[SessionResearchRow {
                artifact_id_session: "a-old".into(),
                session_id: "sid-a".into(),
                seq: 999,
                kind: "kb_search".into(),
                query: "STALE-SHOULD-NOT-LEAK".into(),
            }],
        )
        .unwrap();
        db.session_research_replace(
            "a-new",
            &[SessionResearchRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "live-a".into(),
            }],
        )
        .unwrap();
        db.session_research_replace(
            "b-only",
            &[SessionResearchRow {
                artifact_id_session: "b-only".into(),
                session_id: "sid-b".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "live-b".into(),
            }],
        )
        .unwrap();

        let batch = db
            .session_research_for_sessions(&["sid-a".to_string(), "sid-b".to_string()])
            .unwrap();
        assert_eq!(
            batch.get("sid-a").map(|r| r.len()),
            Some(1),
            "sid-a must NOT be dropped just because sid-b happens to be globally newest"
        );
        assert_eq!(
            batch["sid-a"][0].query, "live-a",
            "sid-a's OWN newest capture, not the stale one"
        );
        assert_eq!(batch["sid-b"][0].query, "live-b");
    }

    /// Regression for the same pre-existing bug class as
    /// `session_research_for_sessions_scopes_each_session_to_its_own_newest_capture`,
    /// applied to `session_commits_for_sessions`. See that test's doc comment
    /// for the mechanism.
    #[test]
    fn session_commits_for_sessions_scopes_each_session_to_its_own_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_100))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_900))
            .unwrap();
        db.session_commits_replace(
            "a-old",
            &[SessionCommitRow {
                artifact_id_session: "a-old".into(),
                session_id: "sid-a".into(),
                seq: 999,
                kind: "commit".into(),
                sha: Some("deadbeef00".into()),
                subject: Some("STALE-SHOULD-NOT-LEAK".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        db.session_commits_replace(
            "a-new",
            &[SessionCommitRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "commit".into(),
                sha: Some("aaaaaaaaaa".into()),
                subject: Some("live-a".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        db.session_commits_replace(
            "b-only",
            &[SessionCommitRow {
                artifact_id_session: "b-only".into(),
                session_id: "sid-b".into(),
                seq: 0,
                kind: "commit".into(),
                sha: Some("bbbbbbbbbb".into()),
                subject: Some("live-b".into()),
                ..Default::default()
            }],
        )
        .unwrap();

        let batch = db
            .session_commits_for_sessions(&["sid-a".to_string(), "sid-b".to_string()])
            .unwrap();
        assert_eq!(
            batch.get("sid-a").map(|r| r.len()),
            Some(1),
            "sid-a must NOT be dropped just because sid-b happens to be globally newest"
        );
        assert_eq!(
            batch["sid-a"][0].subject.as_deref(),
            Some("live-a"),
            "sid-a's OWN newest capture, not the stale one"
        );
        assert_eq!(batch["sid-b"][0].subject.as_deref(), Some("live-b"));
    }

    /// Regression for the same pre-existing bug class as
    /// `session_research_for_sessions_scopes_each_session_to_its_own_newest_capture`,
    /// applied to `session_decisions_for_sessions`. See that test's doc
    /// comment for the mechanism.
    #[test]
    fn session_decisions_for_sessions_scopes_each_session_to_its_own_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_100))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_900))
            .unwrap();
        db.session_decisions_replace(
            "a-old",
            &[SessionDecisionRow {
                artifact_id_session: "a-old".into(),
                session_id: "sid-a".into(),
                seq: 999,
                kind: "question".into(),
                prompt: "STALE-SHOULD-NOT-LEAK".into(),
                answer: Some("stale-answer".into()),
            }],
        )
        .unwrap();
        db.session_decisions_replace(
            "a-new",
            &[SessionDecisionRow {
                artifact_id_session: "a-new".into(),
                session_id: "sid-a".into(),
                seq: 0,
                kind: "question".into(),
                prompt: "live-a".into(),
                answer: Some("live-a-answer".into()),
            }],
        )
        .unwrap();
        db.session_decisions_replace(
            "b-only",
            &[SessionDecisionRow {
                artifact_id_session: "b-only".into(),
                session_id: "sid-b".into(),
                seq: 0,
                kind: "question".into(),
                prompt: "live-b".into(),
                answer: Some("live-b-answer".into()),
            }],
        )
        .unwrap();

        let batch = db
            .session_decisions_for_sessions(&["sid-a".to_string(), "sid-b".to_string()])
            .unwrap();
        assert_eq!(
            batch.get("sid-a").map(|r| r.len()),
            Some(1),
            "sid-a must NOT be dropped just because sid-b happens to be globally newest"
        );
        assert_eq!(
            batch["sid-a"][0].prompt, "live-a",
            "sid-a's OWN newest capture, not the stale one"
        );
        assert_eq!(batch["sid-b"][0].prompt, "live-b");
    }

    /// V0031 indexes serve the by-sha and by-job equality/prefix lookups.
    #[test]
    fn session_commits_and_research_indexes_used_by_hot_queries() {
        let db = db();
        let plan_sha: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT sha FROM session_commits WHERE sha = ?1",
                params!["deadbeef"],
                |r| r.get::<_, String>(3),
            )
            .unwrap();
        assert!(
            plan_sha.contains("USING INDEX idx_session_commits_sha")
                || plan_sha.contains("idx_session_commits_sha"),
            "expected sha index seek, got: {plan_sha}"
        );
        let plan_full: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT sha_full FROM session_commits WHERE sha_full = ?1",
                params!["deadbeef"],
                |r| r.get::<_, String>(3),
            )
            .unwrap();
        assert!(
            plan_full.contains("idx_session_commits_sha_full"),
            "expected sha_full index seek, got: {plan_full}"
        );
        let plan_job: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT query FROM session_research
                 WHERE kind = 'grok_job' AND query = ?1",
                params!["01ARZ3NDEKTSV4RRFFQ69G5FAV"],
                |r| r.get::<_, String>(3),
            )
            .unwrap();
        assert!(
            plan_job.contains("idx_session_research_kind_query"),
            "expected kind+query index seek, got: {plan_job}"
        );
    }

    /// The whole plan of a statement the code runs, one step per line. The
    /// placeholders stay unbound: SQLite plans without looking at them.
    fn query_plan(db: &Db, sql: &str) -> String {
        let mut stmt = db
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let mut rows = stmt.raw_query();
        let mut steps: Vec<String> = Vec::new();
        while let Some(r) = rows.next().unwrap() {
            steps.push(r.get(3).unwrap());
        }
        steps.join("\n")
    }

    /// Every step seeks (no table or index is walked) and nothing is sorted.
    fn assert_seeks(plan: &str, index: &str) {
        assert!(
            plan.contains(&format!("INDEX {index} (")),
            "expected a seek on {index}, got: {plan}"
        );
        assert!(!plan.contains("SCAN "), "full scan in: {plan}");
        assert!(!plan.contains("TEMP B-TREE"), "sort in: {plan}");
    }

    /// A page of the session list walks one index in list order and stops at
    /// its limit. With a cursor it seeks to the cursor first.
    #[test]
    fn session_list_forms_read_one_index_in_order() {
        let db = db();
        for tree in [true, false] {
            for (before, before_id) in [
                (None, None),
                (Some(1_000), Some("art".to_string())),
                (Some(1_000), None),
            ] {
                let cursor = before.is_some();
                let (sql, _) = Db::sessions_list_sql(
                    None,
                    50,
                    before,
                    before_id,
                    None,
                    None,
                    &[],
                    &Default::default(),
                    &[],
                    &[],
                    false,
                    tree,
                );
                let plan = query_plan(&db, &sql);
                let want = if cursor {
                    "SEARCH sessions USING INDEX idx_sessions_newest_started ("
                } else {
                    // An ordered index walk, which SQLite also calls a scan.
                    "SCAN sessions USING INDEX idx_sessions_newest_started"
                };
                assert!(plan.contains(want), "tree={tree} cursor={cursor}: {plan}");
                assert_eq!(plan.lines().count(), 1, "nothing else runs: {plan}");
            }
        }
    }

    /// The launcher's list reads one index in its order, and leaves out what no
    /// person was at.
    #[test]
    fn start_rows_are_the_sessions_a_person_was_at_the_newest_first() {
        let mut db = db();
        let plan = query_plan(&db, SESSIONS_START_ROWS_SQL);
        assert!(plan.contains("idx_sessions_newest_started"), "{plan}");
        assert_eq!(plan.lines().count(), 1, "nothing is sorted: {plan}");

        let mut put = |id: &str, at: i64, turns: u32, change: &dyn Fn(&mut SessionRow)| {
            let mut r = session_row(id, id, at);
            r.cwd = Some("/w/garden".into());
            r.user_turns = turns;
            change(&mut r);
            db.sessions_upsert(&r).unwrap();
        };
        put("one-turn", 90, 1, &|_| {});
        put("child", 80, 5, &|r| r.root_session_id = Some("main".into()));
        put("nephew", 80, 5, &|r| {
            r.parent_session_id = Some("main".into())
        });
        put("nowhere", 70, 5, &|r| r.cwd = None);
        put("relative", 70, 5, &|r| r.cwd = Some("w/garden".into()));
        put("early", 10, 2, &|_| {});
        put("main", 60, 2, &|r| {
            r.model = Some("opus-x".into());
            r.first_user_prompt = Some("p".repeat(5_000));
        });
        put("main-p02", 65, 3, &|r| r.segment_of = Some("main".into()));

        let rows = db.sessions_start_rows().unwrap();
        let got: Vec<(&str, i64)> = rows
            .iter()
            .map(|r| (r.session_id.as_str(), r.started_at))
            .collect();
        assert_eq!(got, [("main", 65), ("main", 60), ("early", 10)]);
        assert_eq!(rows[1].model.as_deref(), Some("opus-x"));
        let prompt = rows[1].first_user_prompt.as_deref().unwrap_or_default();
        assert_eq!(prompt.len(), 2_000);
    }

    #[test]
    fn read_path_lookups_seek_their_indexes() {
        let db = db();
        assert_seeks(
            &query_plan(&db, &Db::sessions_active_since_sql()),
            "idx_sessions_newest_activity",
        );
        for sql in [SESSIONS_USAGE_SQL, SESSIONS_USAGE_MISSING_SQL] {
            assert_seeks(&query_plan(&db, sql), "idx_sessions_newest_activity");
        }
        assert_seeks(
            &query_plan(&db, &Db::session_files_for_artifact_sql()),
            "idx_session_files_target_artifact",
        );
        let count = query_plan(&db, SESSIONS_CHILDREN_COUNT_SQL);
        assert_seeks(&count, "idx_sessions_root");
        assert_seeks(&count, "idx_sessions_parent");
        assert_seeks(
            &query_plan(&db, &Db::sessions_child_counts_sql("root_session_id", 2)),
            "idx_sessions_root",
        );
        assert_seeks(
            &query_plan(&db, &Db::sessions_child_counts_sql("parent_session_id", 2)),
            "idx_sessions_parent",
        );
        assert_seeks(&query_plan(&db, LAST_RUN_SQL), "idx_runs_source_started");
        assert_seeks(&query_plan(&db, PRUNE_RUNS_SQL), "idx_runs_source_started");

        // The commit lookup orders its few matches by the owning session's
        // start, which no commit index holds, so it alone may sort.
        let sha = query_plan(&db, &Db::session_commits_by_sha_prefix_sql());
        assert!(sha.contains("INDEX idx_session_commits_sha ("), "{sha}");
        assert!(
            sha.contains("INDEX idx_session_commits_sha_full ("),
            "{sha}"
        );
        assert!(!sha.contains("SCAN "), "full scan in: {sha}");
    }

    /// Sessions with shared start times, several captures, tree children and
    /// ends that precede their start, plus the newest capture of each worked
    /// out here without the database.
    fn mixed_sessions() -> (Db, Vec<SessionRow>) {
        let mut db = db();
        let mut newest: std::collections::BTreeMap<String, SessionRow> = Default::default();
        for i in 0..60i64 {
            let sid = format!("sid-{:02}", i % 40);
            let mut r = session_row(
                &format!("art-{:02}", (i * 37) % 60),
                &sid,
                1_000 + (i * 7) % 13,
            );
            r.ended_at = r.started_at + (i % 5) * 3 - 4;
            r.root_session_id = (i % 3 == 0).then(|| "tree-root".to_string());
            db.sessions_upsert(&r).unwrap();
            let newer = newest.get(&sid).is_none_or(|cur| {
                (r.started_at, std::cmp::Reverse(&r.artifact_id))
                    > (cur.started_at, std::cmp::Reverse(&cur.artifact_id))
            });
            if newer {
                newest.insert(sid, r);
            }
        }
        (db, newest.into_values().collect())
    }

    #[test]
    fn session_list_forms_return_the_same_rows_in_the_same_order() {
        let (db, newest) = mixed_sessions();
        for tree in [true, false] {
            let mut want: Vec<&SessionRow> = newest
                .iter()
                .filter(|r| !tree || r.root_session_id.is_none())
                .collect();
            want.sort_by_key(|r| (std::cmp::Reverse(r.started_at), r.artifact_id.clone()));
            let want: Vec<&str> = want.iter().map(|r| r.artifact_id.as_str()).collect();

            let page = |limit: u32, last: Option<&SessionRow>| {
                db.sessions_list_with(
                    limit,
                    last.map(|r| r.started_at),
                    last.map(|r| r.artifact_id.clone()),
                    None,
                    None,
                    &Default::default(),
                    &[],
                    &[],
                    false,
                    tree,
                )
                .unwrap()
            };
            let whole = page(1_000, None);
            let got: Vec<&str> = whole.iter().map(|r| r.artifact_id.as_str()).collect();
            assert_eq!(got, want, "tree={tree}");

            let mut walked: Vec<SessionRow> = Vec::new();
            loop {
                let next = page(7, walked.last());
                if next.is_empty() {
                    break;
                }
                walked.extend(next);
            }
            assert_eq!(walked, whole, "cursor pages, tree={tree}");
        }
    }

    #[test]
    fn sessions_active_since_equals_a_filter_over_every_newest_capture() {
        let (db, newest) = mixed_sessions();
        let activity = |r: &SessionRow| r.ended_at.max(r.started_at);
        assert!(
            newest.iter().any(|r| r.ended_at < r.started_at),
            "the fixture must cover an end before its start"
        );
        for since in 995..1_025 {
            let mut want: Vec<&SessionRow> =
                newest.iter().filter(|r| activity(r) > since).collect();
            want.sort_by_key(|r| {
                (
                    std::cmp::Reverse(activity(r)),
                    r.session_id.clone(),
                    r.artifact_id.clone(),
                )
            });
            let want: Vec<&str> = want.iter().map(|r| r.artifact_id.as_str()).collect();
            let rows = db.sessions_active_since(since, 1_000).unwrap();
            let got: Vec<&str> = rows.iter().map(|r| r.artifact_id.as_str()).collect();
            assert_eq!(got, want, "since={since}");
        }
    }

    /// W0 (sessions-rethink P4.fix) — the folder facet was a bare
    /// `GROUP BY cwd` over EVERY capture: a session captured at 2 Stops
    /// counted twice and summed its `files_edited_count`/`token_total` twice.
    /// The golden pins the collapse: one row per session (the NEWEST capture),
    /// and every aggregate reads from that capture's values.
    #[test]
    fn sessions_folders_collapses_multi_capture_to_the_newest() {
        let mut db = db();
        let cap = |aid: &str, sid: &str, ts: i64, msgs: u32, edited: u32, tokens: u64| SessionRow {
            cwd: Some("/p/a".into()),
            message_count: msgs,
            files_edited_count: edited,
            token_total: tokens,
            ..session_row(aid, sid, ts)
        };
        // ONE session, two captures — the newer one is the superset.
        db.sessions_upsert(&cap("cap-old", "s-dup", 1_700_000_000, 10, 1, 100))
            .unwrap();
        db.sessions_upsert(&cap("cap-new", "s-dup", 1_700_000_500, 42, 7, 900))
            .unwrap();
        // A second, single-capture session in the same folder, and one
        // elsewhere so the grouping itself is still exercised.
        db.sessions_upsert(&cap("solo", "s-solo", 1_700_000_200, 5, 2, 50))
            .unwrap();
        db.sessions_upsert(&SessionRow {
            cwd: Some("/p/b".into()),
            ..session_row("other", "s-other", 1_700_000_300)
        })
        .unwrap();

        let folders = db.sessions_folders(&HashMap::new()).unwrap();
        let a = folders
            .iter()
            .find(|f| f.cwd == "/p/a")
            .expect("/p/a folder row");
        assert_eq!(a.count, 2, "2 SESSIONS in /p/a, not 3 captures");
        assert_eq!(
            a.edited_total, 9,
            "newest capture's 7 + the solo session's 2 — the old capture's 1 is not added"
        );
        assert_eq!(
            a.token_total, 950,
            "900 (newest) + 50, never 100 + 900 + 50"
        );
        assert_eq!(
            a.latest, 1_700_000_500,
            "span still spans the newest capture"
        );
        assert_eq!(
            a.earliest, 1_700_000_200,
            "earliest is the solo session — the collapsed old capture is gone"
        );
        // Folders remain newest-active first, and the other project is intact.
        assert_eq!(folders.first().map(|f| f.cwd.as_str()), Some("/p/a"));
        assert!(folders.iter().any(|f| f.cwd == "/p/b" && f.count == 1));
    }

    fn commit_row(
        aid: &str,
        sid: &str,
        seq: i64,
        sha: Option<&str>,
        sha_full: Option<&str>,
    ) -> SessionCommitRow {
        SessionCommitRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            seq,
            kind: "commit".into(),
            sha: sha.map(String::from),
            subject: Some(format!("subject-{seq}")),
            sha_full: sha_full.map(String::from),
            resolved: sha_full.is_some(),
            ..Default::default()
        }
    }

    // --- session_commits_by_sha_prefix (Wave 0 / W0.6) ---------------------

    #[test]
    fn commits_by_sha_prefix_matches_short_sha_and_sha_full() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s-a1", 1_700_000_000))
            .unwrap();
        db.session_commits_replace(
            "a1",
            &[commit_row(
                "a1",
                "s-a1",
                0,
                Some("beadf00d"),
                Some("beadf00d1234567890abcdef1234567890abcdef"),
            )],
        )
        .unwrap();
        // A short-sha prefix match.
        let by_short = db.session_commits_by_sha_prefix("beadf00").unwrap();
        assert_eq!(by_short.len(), 1);
        assert_eq!(by_short[0].commit.session_id, "s-a1");
        assert_eq!(by_short[0].started_at, 1_700_000_000);
        // A sha_full prefix match, further into the string than `sha` covers.
        let by_full = db.session_commits_by_sha_prefix("beadf00d1234").unwrap();
        assert_eq!(by_full.len(), 1);
        assert_eq!(by_full[0].commit.session_id, "s-a1");
        // A prefix that matches neither column.
        assert!(db
            .session_commits_by_sha_prefix("ffffff0")
            .unwrap()
            .is_empty());
    }

    /// The lookup is a case-sensitive range, so both sides are lower-cased:
    /// the prefix on read and the sha on write. The range ends where the
    /// prefix does.
    #[test]
    fn commits_by_sha_prefix_ignores_case_and_stops_at_the_prefix() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s-a1", 1_700_000_000))
            .unwrap();
        db.session_commits_replace(
            "a1",
            &[
                commit_row(
                    "a1",
                    "s-a1",
                    0,
                    Some("abcdef9"),
                    Some("abcdef9000000000000000000000000000000000"),
                ),
                commit_row("a1", "s-a1", 1, Some("ABCDEFA"), None),
                commit_row("a1", "s-a1", 2, None, Some("abcdeff0")),
                commit_row("a1", "s-a1", 3, Some("abcdf00"), None),
                commit_row("a1", "s-a1", 4, Some("abcdee0"), None),
                commit_row("a1", "s-a1", 5, None, None),
            ],
        )
        .unwrap();
        for prefix in ["abcdef", "ABCDEF", "aBcDeF"] {
            let seqs: Vec<i64> = db
                .session_commits_by_sha_prefix(prefix)
                .unwrap()
                .iter()
                .map(|m| m.commit.seq)
                .collect();
            assert_eq!(seqs, [0, 1, 2], "{prefix}");
        }
        let hit = db.session_commits_by_sha_prefix("abcdefa").unwrap();
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].commit.sha.as_deref(), Some("abcdefa"));
        assert!(db.session_commits_by_sha_prefix("").unwrap().is_empty());
    }

    #[test]
    fn commits_by_sha_prefix_scopes_to_newest_capture() {
        // #11 — two captures of one session; only the NEWEST capture's
        // commit row is a candidate match, even though the older capture
        // recorded the identical sha.
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        db.session_commits_replace(
            "cap-old",
            &[commit_row("cap-old", "s-dup", 0, Some("deadbee"), None)],
        )
        .unwrap();
        db.session_commits_replace(
            "cap-new",
            &[commit_row("cap-new", "s-dup", 0, Some("deadbee"), None)],
        )
        .unwrap();
        let matches = db.session_commits_by_sha_prefix("deadbee").unwrap();
        assert_eq!(matches.len(), 1, "only the newest capture's row matches");
        assert_eq!(matches[0].commit.artifact_id_session, "cap-new");
    }

    #[test]
    fn commits_by_sha_prefix_returns_empty_on_no_match() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s-a1", 1_700_000_000))
            .unwrap();
        db.session_commits_replace("a1", &[commit_row("a1", "s-a1", 0, Some("cafebabe"), None)])
            .unwrap();
        assert!(db
            .session_commits_by_sha_prefix("0000000")
            .unwrap()
            .is_empty());
    }

    // --- session_commits_page (Wave 0 / W0.6 bulk feed) ---------------------

    #[test]
    fn commits_page_paginates_and_scopes_to_newest_capture() {
        let mut db = db();
        // Three distinct sessions, newest-first by started_at, one commit each.
        db.sessions_upsert(&session_row("a1", "s-a", 1_700_000_300))
            .unwrap();
        db.sessions_upsert(&session_row("b1", "s-b", 1_700_000_200))
            .unwrap();
        db.sessions_upsert(&session_row("c1", "s-c", 1_700_000_100))
            .unwrap();
        for (aid, sid) in [("a1", "s-a"), ("b1", "s-b"), ("c1", "s-c")] {
            db.session_commits_replace(aid, &[commit_row(aid, sid, 0, Some("abc0001"), None)])
                .unwrap();
        }
        // A duplicate OLDER capture of s-a must not double-count in the page.
        db.sessions_upsert(&session_row("a0", "s-a", 1_700_000_050))
            .unwrap();
        db.session_commits_replace("a0", &[commit_row("a0", "s-a", 0, Some("abc0001"), None)])
            .unwrap();

        let page1 = db.session_commits_page(None, 2, 0).unwrap();
        assert_eq!(page1.len(), 2, "limit caps the page");
        assert_eq!(page1[0].commit.session_id, "s-a", "newest-first");
        assert_eq!(
            page1[0].commit.artifact_id_session, "a1",
            "newest capture, not a0"
        );
        assert_eq!(page1[1].commit.session_id, "s-b");

        let page2 = db.session_commits_page(None, 2, 2).unwrap();
        assert_eq!(page2.len(), 1, "third row on the second page");
        assert_eq!(page2[0].commit.session_id, "s-c");

        // Total across pages is 3 rows — the duplicate older capture of s-a
        // never contributes a 4th.
        let all = db.session_commits_page(None, 10, 0).unwrap();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn commits_page_since_filters_by_session_started_at() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s-a", 1_700_000_300))
            .unwrap();
        db.sessions_upsert(&session_row("b1", "s-b", 1_700_000_100))
            .unwrap();
        db.session_commits_replace("a1", &[commit_row("a1", "s-a", 0, Some("aaa0001"), None)])
            .unwrap();
        db.session_commits_replace("b1", &[commit_row("b1", "s-b", 0, Some("bbb0001"), None)])
            .unwrap();

        let all = db.session_commits_page(None, 10, 0).unwrap();
        assert_eq!(all.len(), 2);
        let since = db.session_commits_page(Some(1_700_000_200), 10, 0).unwrap();
        assert_eq!(since.len(), 1);
        assert_eq!(since[0].commit.session_id, "s-a");
    }

    #[test]
    fn sessions_funnel_counts_overall_and_per_folder() {
        let mut db = db();
        let row = |aid: &str, sid: &str, cwd: &str| SessionRow {
            cwd: Some(cwd.into()),
            ..session_row(aid, sid, 1_700_000_000)
        };
        db.sessions_upsert(&row("a1", "s-a1", "/p/a")).unwrap();
        db.sessions_upsert(&row("b1", "s-b1", "/p/b")).unwrap();
        let file = |aid: &str, sid: &str, path: &str, action: &str| SessionFileRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            path: path.into(),
            basename: path.into(),
            action: action.into(),
            in_corpus: false,
            target_kb: None,
            target_artifact_id: None,
            via_subagent: false,
        };
        // s-a1: 2 searches, 3 reads, 2 distinct edited paths (e1 edit+write, e2 edit), 1 commit.
        db.session_research_replace(
            "a1",
            &[
                SessionResearchRow {
                    artifact_id_session: "a1".into(),
                    session_id: "s-a1".into(),
                    seq: 0,
                    kind: "kb_search".into(),
                    query: "x".into(),
                },
                SessionResearchRow {
                    artifact_id_session: "a1".into(),
                    session_id: "s-a1".into(),
                    seq: 1,
                    kind: "web".into(),
                    query: "y".into(),
                },
            ],
        )
        .unwrap();
        db.session_files_replace(
            "a1",
            &[
                file("a1", "s-a1", "r1", "read"),
                file("a1", "s-a1", "r2", "read"),
                file("a1", "s-a1", "r3", "read"),
                file("a1", "s-a1", "e1", "edit"),
                file("a1", "s-a1", "e2", "edit"),
                file("a1", "s-a1", "e1", "write"),
            ],
        )
        .unwrap();
        db.session_commits_replace(
            "a1",
            &[SessionCommitRow {
                artifact_id_session: "a1".into(),
                session_id: "s-a1".into(),
                seq: 0,
                kind: "commit".into(),
                sha: Some("abc".into()),
                subject: Some("x".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        // s-b1: one search (different folder).
        db.session_research_replace(
            "b1",
            &[SessionResearchRow {
                artifact_id_session: "b1".into(),
                session_id: "s-b1".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "z".into(),
            }],
        )
        .unwrap();

        let overall = db
            .sessions_funnel_counts(None, &Default::default(), &[])
            .unwrap();
        assert_eq!(overall.searched_events, 3, "a:2 + b:1");
        assert_eq!(overall.searched_sessions, 2);

        let a = db
            .sessions_funnel_counts(Some("/p/a"), &Default::default(), &[])
            .unwrap();
        assert_eq!(a.searched_events, 2);
        assert_eq!(a.searched_sessions, 1);
        assert_eq!(a.opened_events, 3, "3 file reads");
        assert_eq!(a.edited_events, 2, "distinct edited paths e1,e2");
        assert_eq!(a.committed_events, 1);
        // Folder narrows: /p/b sees only its own search.
        let b = db
            .sessions_funnel_counts(Some("/p/b"), &Default::default(), &[])
            .unwrap();
        assert_eq!(b.searched_events, 1);
        assert_eq!(b.edited_events, 0);
    }

    /// PF-R1 — every field the collapsed single-pass funnel query can
    /// produce, hand-computed against a fixture the OLD 9-statement
    /// implementation would have answered identically. Closes the gap the
    /// sibling test above leaves: it never exercises `opened_events` as a
    /// genuine SUM of TWO sources (`session_research.kind='artifact_open'`
    /// plus `session_files.action='read'`) landing on the SAME session,
    /// nor asserts `opened_sessions`/`edited_sessions`/`committed_sessions`
    /// at all.
    #[test]
    fn sessions_funnel_counts_every_field_matches_hand_computed_totals() {
        let mut db = db();
        let row = |aid: &str, sid: &str, cwd: &str| SessionRow {
            cwd: Some(cwd.into()),
            ..session_row(aid, sid, 1_700_000_000)
        };
        let file = |aid: &str, sid: &str, path: &str, action: &str| SessionFileRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            path: path.into(),
            basename: path.into(),
            action: action.into(),
            in_corpus: false,
            target_kb: None,
            target_artifact_id: None,
            via_subagent: false,
        };
        let research = |aid: &str, sid: &str, kind: &str| SessionResearchRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            seq: 0,
            kind: kind.into(),
            query: "q".into(),
        };
        let commit = |aid: &str, sid: &str| SessionCommitRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            seq: 0,
            kind: "commit".into(),
            sha: Some("abc".into()),
            subject: Some("x".into()),
            ..Default::default()
        };

        // Session A (/p/x): 1 artifact_open "open" + 2 file reads + 2
        // distinct edited paths (e1 edit, e2 write) + 1 commit.
        db.sessions_upsert(&row("a1", "s-a", "/p/x")).unwrap();
        db.session_research_replace("a1", &[research("a1", "s-a", "artifact_open")])
            .unwrap();
        db.session_files_replace(
            "a1",
            &[
                file("a1", "s-a", "r1", "read"),
                file("a1", "s-a", "r2", "read"),
                file("a1", "s-a", "e1", "edit"),
                file("a1", "s-a", "e2", "write"),
            ],
        )
        .unwrap();
        db.session_commits_replace("a1", &[commit("a1", "s-a")])
            .unwrap();

        // Session B (/p/x): 1 file read + 1 commit, no research, no edits.
        db.sessions_upsert(&row("b1", "s-b", "/p/x")).unwrap();
        db.session_files_replace("b1", &[file("b1", "s-b", "r3", "read")])
            .unwrap();
        db.session_commits_replace("b1", &[commit("b1", "s-b")])
            .unwrap();

        // Session C (/p/y, a DIFFERENT folder): 1 kb_search + 1 edit, no
        // reads, no commits — exercises folder narrowing on every field.
        db.sessions_upsert(&row("c1", "s-c", "/p/y")).unwrap();
        db.session_research_replace("c1", &[research("c1", "s-c", "kb_search")])
            .unwrap();
        db.session_files_replace("c1", &[file("c1", "s-c", "e9", "edit")])
            .unwrap();

        // --- /p/x only (A + B) ---
        let x = db
            .sessions_funnel_counts(Some("/p/x"), &Default::default(), &[])
            .unwrap();
        assert_eq!(x.searched_events, 0, "neither A nor B searched");
        assert_eq!(x.searched_sessions, 0);
        assert_eq!(
            x.opened_events, 4,
            "1 artifact_open (A) + 2 reads (A) + 1 read (B) = 4"
        );
        assert_eq!(x.opened_sessions, 2, "A and B both read something");
        assert_eq!(x.edited_events, 2, "distinct edited paths e1,e2 (A only)");
        assert_eq!(x.edited_sessions, 1, "only A edited");
        assert_eq!(x.committed_events, 2, "A:1 + B:1");
        assert_eq!(x.committed_sessions, 2, "A and B both committed");

        // --- overall (A + B + C) ---
        let overall = db
            .sessions_funnel_counts(None, &Default::default(), &[])
            .unwrap();
        assert_eq!(overall.searched_events, 1, "only C searched");
        assert_eq!(overall.searched_sessions, 1);
        assert_eq!(
            overall.opened_events, 4,
            "C's read-less edit contributes nothing to opened"
        );
        assert_eq!(overall.opened_sessions, 2);
        assert_eq!(
            overall.edited_events, 3,
            "e1,e2 (A) + e9 (C) — three distinct paths corpus-wide"
        );
        assert_eq!(overall.edited_sessions, 2, "A and C edited; B did not");
        assert_eq!(overall.committed_events, 2, "C committed nothing");
        assert_eq!(overall.committed_sessions, 2);
    }

    #[test]
    fn session_decisions_replace_round_trips_in_order() {
        let mut db = db();
        // The detail queries resolve the newest capture via the `sessions`
        // table (#11), so the parent row must exist (it always does in prod —
        // the enrich hook upserts it before the children).
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.session_decisions_replace(
            "art-1",
            &[
                SessionDecisionRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "sid-a".into(),
                    seq: 0,
                    kind: "question".into(),
                    prompt: "Scope?".into(),
                    answer: Some("Full".into()),
                },
                SessionDecisionRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "sid-a".into(),
                    seq: 1,
                    kind: "plan".into(),
                    prompt: "plan approved".into(),
                    answer: None,
                },
            ],
        )
        .unwrap();
        let got = db.session_decisions_for_session("sid-a").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].prompt, "Scope?");
        assert_eq!(got[0].answer.as_deref(), Some("Full"));
        assert_eq!(got[1].kind, "plan");
        // Wholesale replace + cascade on sessions_delete.
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        assert_eq!(db.sessions_delete("art-1").unwrap(), 1);
        assert!(db
            .session_decisions_for_session("sid-a")
            .unwrap()
            .is_empty());
    }

    fn session_file(art: &str, sid: &str, path: &str, action: &str) -> SessionFileRow {
        let basename = path.rsplit('/').next().unwrap_or(path).to_string();
        SessionFileRow {
            artifact_id_session: art.into(),
            session_id: sid.into(),
            path: path.into(),
            basename,
            action: action.into(),
            in_corpus: false,
            target_kb: None,
            target_artifact_id: None,
            via_subagent: false,
        }
    }

    #[test]
    fn sessions_list_folder_filter_with_compound_cursor_paginates() {
        // Adversarial: cursor + folder together — the only path where the
        // reused `?p` cursor placeholder co-exists with a separate folder
        // placeholder. Two cwds share one started_at; paginating within one
        // folder via the compound cursor must not drop/duplicate.
        let mut db = db();
        let mut mk = |art: &str, cwd: &str| {
            let mut r = session_row(art, art, 1_700_000_000);
            r.cwd = Some(cwd.into());
            db.sessions_upsert(&r).unwrap();
        };
        mk("a-alpha", "/p/alpha");
        mk("b-alpha", "/p/alpha");
        mk("c-alpha", "/p/alpha");
        mk("z-beta", "/p/beta"); // same started_at, different folder — excluded
        let p1 = db
            .sessions_list(
                2,
                None,
                None,
                Some("/p/alpha"),
                None,
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(p1.len(), 2);
        assert!(p1.iter().all(|r| r.cwd.as_deref() == Some("/p/alpha")));
        let last = p1.last().unwrap();
        let p2 = db
            .sessions_list(
                2,
                Some(last.started_at),
                Some(last.artifact_id.clone()),
                Some("/p/alpha"),
                None,
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(p2.len(), 1, "third alpha row only; beta excluded");
        assert_eq!(p2[0].artifact_id, "c-alpha");
        let ids1: Vec<_> = p1.iter().map(|r| r.artifact_id.as_str()).collect();
        assert!(!ids1.contains(&"c-alpha"), "no overlap across pages");
    }

    #[test]
    fn sessions_list_keyword_search_filters_title_prompt_cwd() {
        let mut db = db();
        let mut r1 = session_row("art-1", "sid-1", 1_700_000_100);
        r1.title = Some("Refactor the indexer".into());
        r1.first_user_prompt = Some("speed up reconcile".into());
        r1.cwd = Some("/p/kb".into());
        db.sessions_upsert(&r1).unwrap();
        let mut r2 = session_row("art-2", "sid-2", 1_700_000_200);
        r2.title = Some("Write the docs".into());
        r2.first_user_prompt = Some("authoring guide".into());
        r2.cwd = Some("/p/research".into());
        db.sessions_upsert(&r2).unwrap();
        // Matches title.
        let hits = db
            .sessions_list(
                10,
                None,
                None,
                None,
                Some("indexer"),
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].artifact_id, "art-1");
        // Matches first_user_prompt.
        let hits = db
            .sessions_list(
                10,
                None,
                None,
                None,
                Some("authoring"),
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].artifact_id, "art-2");
        // Matches cwd.
        let hits = db
            .sessions_list(
                10,
                None,
                None,
                None,
                Some("research"),
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        // Empty query = no filter.
        assert_eq!(
            db.sessions_list(
                10,
                None,
                None,
                None,
                Some("  "),
                &Default::default(),
                &[],
                &[]
            )
            .unwrap()
            .len(),
            2
        );
        // A `%` in the query is escaped, not a wildcard.
        assert!(db
            .sessions_list(
                10,
                None,
                None,
                None,
                Some("%"),
                &Default::default(),
                &[],
                &[]
            )
            .unwrap()
            .is_empty());
    }

    // W5/I — harness facet
    #[test]
    fn sessions_list_harness_filter_narrows_the_set() {
        let mut db = db();
        let mut r1 = session_row("art-claude", "sid-claude", 1_700_000_100);
        r1.harness = "claude".into();
        db.sessions_upsert(&r1).unwrap();
        let mut r2 = session_row("art-grok", "sid-grok", 1_700_000_200);
        r2.harness = "grok".into();
        db.sessions_upsert(&r2).unwrap();
        let mut r3 = session_row("art-codex", "sid-codex", 1_700_000_300);
        r3.harness = "codex".into();
        db.sessions_upsert(&r3).unwrap();

        // A single harness.
        let hits = db
            .sessions_list(
                10,
                None,
                None,
                None,
                None,
                &Default::default(),
                &[],
                &["grok".to_string()],
            )
            .unwrap();
        assert_eq!(
            hits.iter()
                .map(|r| r.artifact_id.as_str())
                .collect::<Vec<_>>(),
            vec!["art-grok"]
        );

        // A csv set of two — OR semantics.
        let hits = db
            .sessions_list(
                10,
                None,
                None,
                None,
                None,
                &Default::default(),
                &[],
                &["grok".to_string(), "codex".to_string()],
            )
            .unwrap();
        let mut ids: Vec<&str> = hits.iter().map(|r| r.artifact_id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["art-codex", "art-grok"]);

        // Empty harness slice = no filter (all three).
        assert_eq!(
            db.sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
                .unwrap()
                .len(),
            3
        );

        // Composes (AND) with substance/folder/q — here just re-confirm it
        // ANDs with a keyset limit rather than silently ignoring it.
        let hits = db
            .sessions_list(
                1,
                None,
                None,
                None,
                None,
                &Default::default(),
                &[],
                &["grok".to_string(), "codex".to_string()],
            )
            .unwrap();
        assert_eq!(
            hits.len(),
            1,
            "limit still applies under the harness filter"
        );
    }

    /// NOKIMI — kimi support was removed, but a row whose stored harness is
    /// `kimi` (a deployed corpus; no migration rewrites it) still round-trips
    /// through the list, the detail read and the harness-mix rollup, with the
    /// label verbatim.
    #[test]
    fn a_legacy_kimi_harness_row_stays_readable() {
        let mut db = db();
        let mut r = session_row("art-kimi", "sid-kimi", 1_700_000_100);
        r.harness = "kimi".into();
        db.sessions_upsert(&r).unwrap();
        let listed = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].harness, "kimi");
        assert_eq!(
            db.sessions_get("sid-kimi").unwrap().unwrap().harness,
            "kimi"
        );
        // The harness-mix rollup groups by the stored string, no closed-set join.
        let stats = db
            .sessions_projects_stats(&Default::default(), &HashMap::new())
            .unwrap();
        assert_eq!(stats[0].harness_mix.get("kimi"), Some(&1), "{stats:?}");
        // The shared resume table gives it an honest not-resumable sentence.
        assert!(crate::sessions::resume_command("kimi", "sid-kimi", None).contains("not resumable"));
    }

    // invariant:11 newest-capture
    #[test]
    fn multi_capture_collapses_to_newest_in_list_and_detail() {
        // #11 — one long session captured twice: same session_id, two
        // artifact_ids (the newer is a superset). The list must show it once,
        // and the per-session detail queries must return ONLY the newest
        // capture's rows — never the union, which double-lists every file /
        // decision (the "repeated edited/created" inflation).
        let mut db = db();
        let sid = "sid-multi";
        db.sessions_upsert(&session_row("cap-old", sid, 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", sid, 1_700_000_500))
            .unwrap();

        // Both captures re-record the same two file touches…
        for cap in ["cap-old", "cap-new"] {
            db.session_files_replace(
                cap,
                &[
                    session_file(cap, sid, "/p/a.rs", "edit"),
                    session_file(cap, sid, "/p/a.rs", "read"),
                ],
            )
            .unwrap();
            db.session_decisions_replace(
                cap,
                &[SessionDecisionRow {
                    artifact_id_session: cap.into(),
                    session_id: sid.into(),
                    seq: 0,
                    kind: "plan".into(),
                    prompt: "plan approved".into(),
                    answer: None,
                }],
            )
            .unwrap();
        }

        // Detail queries return the newest capture only (2 files, not 4).
        let files = db.session_files_for_session(sid).unwrap();
        assert_eq!(files.len(), 2, "newest capture's rows only, not the union");
        assert!(files.iter().all(|f| f.artifact_id_session == "cap-new"));
        let decs = db.session_decisions_for_session(sid).unwrap();
        assert_eq!(decs.len(), 1, "decisions from the newest capture only");
        assert_eq!(decs[0].artifact_id_session, "cap-new");

        // The list collapses the two captures to one row (the newest).
        let list = db
            .sessions_list(50, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        let mine: Vec<_> = list.iter().filter(|r| r.session_id == sid).collect();
        assert_eq!(mine.len(), 1, "one list row per session_id");
        assert_eq!(mine[0].artifact_id, "cap-new", "the newest capture");
    }

    #[test]
    fn session_commits_replace_round_trips_and_cascades() {
        let mut db = db();
        // Parent session row must exist — the detail query resolves the newest
        // capture via `sessions` (#11). Prod always has it (enrich hook order).
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.session_commits_replace(
            "art-1",
            &[
                // V0025 — a fully resolved row (every new column populated).
                SessionCommitRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "sid-a".into(),
                    seq: 0,
                    kind: "commit".into(),
                    sha: Some("abc1234".into()),
                    subject: Some("feat: x".into()),
                    sha_full: Some("abc1234def5678".into()),
                    repo_root: Some("/home/u/proj".into()),
                    resolved: true,
                    author: Some("kb-test <test@kb>".into()),
                    parents: Some(1),
                    trailers: Some("Kb-Session: sid-a".into()),
                },
                // An unresolved row (legacy/backfill shape) — every V0025
                // column defaults untouched.
                SessionCommitRow {
                    artifact_id_session: "art-1".into(),
                    session_id: "sid-a".into(),
                    seq: 1,
                    kind: "push".into(),
                    sha: None,
                    subject: Some("push".into()),
                    ..Default::default()
                },
            ],
        )
        .unwrap();
        let got = db.session_commits_for_session("sid-a").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].sha.as_deref(), Some("abc1234"));
        assert_eq!(got[0].sha_full.as_deref(), Some("abc1234def5678"));
        assert_eq!(got[0].repo_root.as_deref(), Some("/home/u/proj"));
        assert!(got[0].resolved);
        assert_eq!(got[0].author.as_deref(), Some("kb-test <test@kb>"));
        assert_eq!(got[0].parents, Some(1));
        assert_eq!(got[0].trailers.as_deref(), Some("Kb-Session: sid-a"));
        assert!(!got[1].resolved, "unresolved row keeps resolved=0");
        assert!(got[1].sha_full.is_none());
        assert!(got[1].trailers.is_none());
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        assert_eq!(db.sessions_delete("art-1").unwrap(), 1);
        assert!(db.session_commits_for_session("sid-a").unwrap().is_empty());
    }

    fn memory_recall_row(
        memory_kb: &str,
        memory_id: &str,
        sid: &str,
        turn_id: &str,
        recalled_at: Option<i64>,
        artifact_id: &str,
    ) -> MemoryRecallRow {
        MemoryRecallRow {
            memory_kb: memory_kb.into(),
            memory_id: memory_id.into(),
            session_id: sid.into(),
            turn_id: Some(turn_id.into()),
            recalled_at,
            artifact_id: artifact_id.into(),
            used: false,
            pos: None,
        }
    }

    /// MI-W1.1 (revised) — `memory_recalls_replace` is delete-then-insert BY
    /// CAPTURE (`artifact_id`), exactly like `session_files_replace`:
    /// re-running it for the same capture (a re-index of the identical
    /// content) must replace that capture's row set wholesale, never
    /// accumulate duplicates — and a DIFFERENT capture's rows (a different
    /// session, or a different capture of the SAME session) must survive
    /// untouched by another capture's replace.
    #[test]
    fn memory_recalls_replace_round_trips_and_is_wholesale() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[
                memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-1", Some(100), "cap-1"),
                memory_recall_row("notes", "bbbbbbbbbbbb", "sid-a", "t-1", Some(100), "cap-1"),
            ],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-9", "sid-b", 1_700_000_200))
            .unwrap();
        db.memory_recalls_replace(
            "cap-9",
            &[memory_recall_row(
                "notes",
                "cccccccccccc",
                "sid-b",
                "t-9",
                Some(200),
                "cap-9",
            )],
        )
        .unwrap();
        assert_eq!(db.memory_recalls_for_session("sid-a").unwrap().len(), 2);
        assert_eq!(db.memory_recalls_for_session("sid-b").unwrap().len(), 1);

        // sid-a gets re-captured — a NEWER capture (later started_at) with a
        // SMALLER derived set. The stale "cap-1" rows must stop being
        // surfaced, replaced by "cap-2"'s single row, not merged into 3.
        db.sessions_upsert(&session_row("cap-2", "sid-a", 1_700_000_150))
            .unwrap();
        db.memory_recalls_replace(
            "cap-2",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(150),
                "cap-2",
            )],
        )
        .unwrap();
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(rows.len(), 1, "replace, not accumulate");
        assert_eq!(rows[0].artifact_id, "cap-2", "the NEWEST capture wins");
        // sid-b's rows are a different session_id — untouched by sid-a's replace.
        assert_eq!(db.memory_recalls_for_session("sid-b").unwrap().len(), 1);
    }

    /// M7 — ONE injection must be ONE ledger row. The recall route's live
    /// serve and the Stop-hook capture both write a row for the same
    /// (session, memory, pos); the census and `/recalls` OR the two sources,
    /// so before the capture retired its serve rows the count was 2.
    #[test]
    fn memory_recalls_capture_retires_the_serve_row_for_the_same_injection() {
        let mut db = db();
        let t = 1_700_000_000_i64;
        let serve = |memory_id: &str, pos: u32, at: i64| ServedRecallRow {
            memory_kb: "notes".into(),
            memory_id: memory_id.into(),
            pos,
            title: "t".into(),
            injected_chars: 1,
            served_at: at,
        };
        db.memory_recalls_append(
            "sid-m7",
            &[
                serve("aaaaaaaaaaaa", 1, t + 1),
                serve("bbbbbbbbbbbb", 2, t + 1),
                // same memory, same pos, but a different turn far outside
                // the capture row's slack: a distinct injection
                serve("aaaaaaaaaaaa", 1, t + 10_000),
            ],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-m7", "sid-m7", t))
            .unwrap();
        let mut cap =
            memory_recall_row("notes", "aaaaaaaaaaaa", "sid-m7", "t-1", Some(t), "cap-m7");
        cap.pos = Some(1);
        db.memory_recalls_replace("cap-m7", &[cap]).unwrap();

        let rows = db.memory_recalls_for_session("sid-m7").unwrap();
        let of = |id: &str| rows.iter().filter(|r| r.memory_id == id).count();
        assert_eq!(
            of("aaaaaaaaaaaa"),
            2,
            "the capture row plus the LATER, distinct serve; the covered serve is gone"
        );
        assert_eq!(of("bbbbbbbbbbbb"), 1, "an uncaptured serve survives");
        assert_eq!(
            rows.iter()
                .filter(|r| r.memory_id == "aaaaaaaaaaaa" && r.artifact_id == "cap-m7")
                .count(),
            1
        );
        let counts = db
            .memory_recalls_counts_for_ids(Some("notes"), &["aaaaaaaaaaaa".to_string()], None)
            .unwrap();
        assert_eq!(
            counts[0].count, 2,
            "census: capture + the distinct later serve, not 3"
        );

        // Re-capturing the identical transcript is idempotent.
        let mut cap =
            memory_recall_row("notes", "aaaaaaaaaaaa", "sid-m7", "t-1", Some(t), "cap-m7");
        cap.pos = Some(1);
        db.memory_recalls_replace("cap-m7", &[cap]).unwrap();
        assert_eq!(db.memory_recalls_for_session("sid-m7").unwrap().len(), 3);
    }

    /// A3.f2 — every `memory_recalls` statement keyed on `artifact_id`
    /// (replace, cascade, relocate, sweep) must be served by an index.
    #[test]
    fn memory_recalls_artifact_id_is_indexed() {
        let db = db();
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index' AND name = 'idx_memory_recalls_artifact_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        let plan: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN DELETE FROM memory_recalls WHERE artifact_id = 'x'",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(
            plan.contains("idx_memory_recalls_artifact_id"),
            "plan: {plan}"
        );
    }

    /// A served row's coverage check runs once per served row of every ledger
    /// read, so it must seek on the memory AND the session: a seek on the
    /// memory alone walks every recall of a popular memory each time.
    #[test]
    fn served_coverage_seeks_the_ledger_by_memory_and_session() {
        let db = db();
        let plan = query_plan(
            &db,
            &format!(
                "SELECT COUNT(*) FROM memory_recalls WHERE memory_id IN (?, ?) AND ({} OR {})",
                newest_capture_pred("artifact_id", "memory_recalls.session_id"),
                served_uncovered_pred("memory_recalls"),
            ),
        );
        assert!(
            plan.contains(
                "SEARCH cap USING INDEX idx_memory_recalls_memory_session \
                 (memory_id=? AND session_id=?)"
            ),
            "{plan}"
        );
        // The lookup by memory alone uses the same index.
        assert!(
            plan.contains(
                "SEARCH memory_recalls USING INDEX idx_memory_recalls_memory_session (memory_id=?)"
            ),
            "{plan}"
        );
        assert!(!plan.contains("SCAN memory_recalls"), "{plan}");
    }

    /// An update that stops half way leaves the volume as it was, so the next
    /// start does all of it. A table in the way stands for the interruption.
    #[test]
    fn a_stopped_migration_run_leaves_nothing_half_done() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        let mut conn = Connection::open(&path).unwrap();
        embedded::migrations::runner()
            .set_target(refinery::Target::Version(36))
            .run(&mut conn)
            .unwrap();
        conn.execute_batch("CREATE TABLE memory_commits (x)")
            .unwrap();
        // V0037 goes in, V0038 finds its table there.
        assert!(Db::open(&path).is_err());
        let epoch = |conn: &Connection| -> u32 {
            conn.query_row(
                "SELECT MAX(version) FROM refinery_schema_history",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(epoch(&conn), 36);
        conn.execute_batch("DROP TABLE memory_commits").unwrap();
        Db::open(&path).unwrap();
        assert_eq!(epoch(&conn), schema_epoch());
    }

    /// V0050 on a ledger that already holds rows: the index changes, the rows
    /// and the counts read from them do not.
    #[test]
    fn v0050_reindexes_a_populated_ledger_without_changing_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            embedded::migrations::runner()
                .set_target(refinery::Target::Version(49))
                .run(&mut conn)
                .unwrap();
            // One capture, the serve it covers and a serve it does not.
            conn.execute_batch(
                "INSERT INTO sessions (artifact_id, session_id, started_at, ended_at,
                                       message_count, source_relative, is_newest)
                 VALUES ('cap-1', 'sid-1', 100, 200, 1, 'a.html', 1);
                 INSERT INTO memory_recalls (memory_kb, memory_id, session_id, recalled_at,
                                             artifact_id, pos)
                 VALUES ('notes', 'aaaaaaaaaaaa', 'sid-1', 150, 'cap-1', 1),
                        ('notes', 'aaaaaaaaaaaa', 'sid-1', 151, 'served-1', 1),
                        ('notes', 'aaaaaaaaaaaa', 'sid-1', 9000, 'served-2', 1);",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let mut stmt = db
            .conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'index' AND tbl_name = 'memory_recalls' ORDER BY name",
            )
            .unwrap();
        let names: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            names,
            [
                "idx_memory_recalls_artifact_id",
                "idx_memory_recalls_memory_session",
                "idx_memory_recalls_session_id",
            ]
        );
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM memory_recalls", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 3);
        let counts = db
            .memory_recalls_counts_for_ids(Some("notes"), &["aaaaaaaaaaaa".to_string()], None)
            .unwrap();
        assert_eq!(counts[0].count, 2, "the covered serve is not counted twice");
    }

    /// CT-C5 (V0037) — `used` round-trips through `memory_recalls_replace` +
    /// `memory_recalls_for_session` exactly like every other column.
    #[test]
    fn memory_recalls_replace_round_trips_used() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[
                MemoryRecallRow {
                    used: true,
                    ..memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-1", Some(100), "cap-1")
                },
                memory_recall_row("notes", "bbbbbbbbbbbb", "sid-a", "t-1", Some(100), "cap-1"),
            ],
        )
        .unwrap();
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(rows.len(), 2);
        let a = rows.iter().find(|r| r.memory_id == "aaaaaaaaaaaa").unwrap();
        let b = rows.iter().find(|r| r.memory_id == "bbbbbbbbbbbb").unwrap();
        assert!(a.used);
        assert!(!b.used);
    }

    /// MR1 (V0041) — `pos` round-trips through the ledger on BOTH per-row
    /// reads, and a `None` stays `None` rather than becoming a 0. The
    /// migration is ALTER-only with no default, so every pre-MR1 row reads
    /// back as an honest "rank unknown".
    #[test]
    fn memory_recalls_round_trip_pos_and_keep_none_none() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[
                MemoryRecallRow {
                    pos: Some(1),
                    ..memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-1", Some(100), "cap-1")
                },
                MemoryRecallRow {
                    pos: Some(5),
                    ..memory_recall_row("notes", "bbbbbbbbbbbb", "sid-a", "t-1", Some(101), "cap-1")
                },
                // A pre-MR1 / fallback-parsed hit: no rank to record.
                memory_recall_row("notes", "cccccccccccc", "sid-a", "t-1", Some(102), "cap-1"),
            ],
        )
        .unwrap();
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(rows.len(), 3);
        let by = |id: &str| rows.iter().find(|r| r.memory_id == id).unwrap().pos;
        assert_eq!(by("aaaaaaaaaaaa"), Some(1));
        assert_eq!(by("bbbbbbbbbbbb"), Some(5));
        assert_eq!(
            by("cccccccccccc"),
            None,
            "absent rank stays absent, never 0"
        );

        // The memory-side reverse read carries it too (→ `recalled-by`).
        let back = db
            .memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 10)
            .unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].pos, Some(1));
        let back_none = db
            .memory_recalls_for_memory("notes", "cccccccccccc", 10)
            .unwrap();
        assert_eq!(back_none.len(), 1);
        assert_eq!(back_none[0].pos, None);
    }

    /// MR1 (V0040) — the UPGRADE path: a row written by a pre-MR1 binary
    /// (which knew nothing of the `pos` column) reads back as
    /// `pos: None`, not `Some(0)`. Simulated the only way an in-tree test
    /// can — refinery always migrates a fresh DB to HEAD, so the "old
    /// binary" is modelled by an INSERT with the pre-V0040 column list,
    /// which is byte-for-byte the statement `memory_recalls_replace` used
    /// before this change. That the ALTER is nullable with no DEFAULT is
    /// what makes this hold; a `NOT NULL DEFAULT 0` would have silently
    /// claimed every legacy recall was the top hit.
    #[test]
    fn memory_recalls_pre_mr1_rows_read_back_as_pos_none() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-legacy", "sid-legacy", 1_700_000_000))
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO memory_recalls
                    (memory_kb, memory_id, session_id, turn_id, recalled_at, artifact_id, used)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-legacy",
                    "t-1",
                    100_i64,
                    "cap-legacy",
                    0_i64
                ],
            )
            .unwrap();
        let rows = db.memory_recalls_for_session("sid-legacy").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].pos, None,
            "a legacy row's rank is unknown, never a fabricated 0"
        );
        let back = db
            .memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 10)
            .unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].pos, None);
    }

    /// A recall after `until_unix` neither counts nor dates the memory; an
    /// undated one counts either way.
    #[test]
    fn memory_recalls_counts_for_ids_stops_at_until() {
        let mut db = db();
        let row = |turn: &str, at: Option<i64>| {
            memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", turn, at, "cap-1")
        };
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[
                row("t-1", Some(100)),
                row("t-2", Some(200)),
                row("t-3", Some(300)),
                row("t-4", None),
            ],
        )
        .unwrap();
        let ids = ["aaaaaaaaaaaa".to_string()];
        let read = |until: Option<i64>| {
            let rows = db
                .memory_recalls_counts_for_ids(Some("notes"), &ids, until)
                .unwrap();
            (rows[0].count, rows[0].last_recalled_at)
        };
        assert_eq!(read(None), (4, Some(300)));
        assert_eq!(read(Some(200)), (3, Some(200)));
    }

    /// Only dated, recent capture rows are "checked": a live serve was never
    /// examined for a reference, and an old recall has left the window.
    #[test]
    fn memory_recalls_counts_for_ids_counts_recent_captures_as_checked() {
        let mut db = db();
        let now = chrono::Utc::now().timestamp();
        let old = now - (crate::triage::NEVER_USED_WINDOW_DAYS + 1) * 86_400;
        let row = |turn: &str, at: Option<i64>| {
            memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", turn, at, "cap-1")
        };
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[
                row("t-1", Some(now - 60)),
                row("t-2", Some(old)),
                row("t-3", None),
            ],
        )
        .unwrap();
        db.memory_recalls_append(
            "sid-served",
            &[ServedRecallRow {
                memory_kb: "notes".into(),
                memory_id: "aaaaaaaaaaaa".into(),
                pos: 1,
                title: "t".into(),
                injected_chars: 1,
                served_at: now,
            }],
        )
        .unwrap();
        let ids = ["aaaaaaaaaaaa".to_string()];
        let rows = db
            .memory_recalls_counts_for_ids(Some("notes"), &ids, None)
            .unwrap();
        assert_eq!((rows[0].count, rows[0].checked_recent_count), (4, 1));
    }

    /// V0042 — a live serve appends rows and must not delete any other
    /// `artifact_id`. Capture rows (written by `memory_recalls_replace`,
    /// which does not name `title`/`injected_chars`) still read, and a
    /// later replace of that capture cannot delete the served rows: their
    /// `artifact_id` is `served-{session_id}-{served_at}-{pos}`, not the
    /// capture id. `memory_recalls_for_session` returns that served row
    /// beside the newest capture row.
    #[test]
    fn memory_recalls_append_inserts_without_deleting_other_artifact_ids() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(100),
                "cap-1",
            )],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-9", "sid-b", 1_700_000_200))
            .unwrap();
        db.memory_recalls_replace(
            "cap-9",
            &[memory_recall_row(
                "notes",
                "bbbbbbbbbbbb",
                "sid-b",
                "t-9",
                Some(200),
                "cap-9",
            )],
        )
        .unwrap();

        // Empty append is a no-op, not a wipe.
        db.memory_recalls_append("sid-a", &[]).unwrap();

        db.memory_recalls_append(
            "sid-a",
            &[
                ServedRecallRow {
                    memory_kb: "notes".into(),
                    memory_id: "cccccccccccc".into(),
                    pos: 1,
                    title: "retry cap".into(),
                    injected_chars: 42,
                    served_at: 1_700_000_500,
                },
                ServedRecallRow {
                    memory_kb: "main".into(),
                    memory_id: "dddddddddddd".into(),
                    pos: 2,
                    title: "other".into(),
                    injected_chars: 7,
                    served_at: 1_700_000_500,
                },
            ],
        )
        .unwrap();

        let raw_count = |db: &Db, artifact_id: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_recalls WHERE artifact_id = ?1",
                    params![artifact_id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(raw_count(&db, "cap-1"), 1, "append must not delete cap-1");
        assert_eq!(raw_count(&db, "cap-9"), 1, "append must not delete cap-9");
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-1"), 1);
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-2"), 1);

        // Capture rows stay readable. A served row for this session is
        // visible; another session's serves are not.
        let cap = db.memory_recalls_for_session("sid-a").unwrap();
        assert!(
            cap.iter()
                .any(|r| r.artifact_id == "cap-1" && r.memory_id == "aaaaaaaaaaaa"),
            "append must not delete or hide the capture row"
        );
        assert!(
            cap.iter()
                .any(|r| r.artifact_id == "served-sid-a-1700000500-1"),
            "a served row for this session is visible"
        );
        assert_eq!(cap.len(), 3, "newest capture plus both served rows");
        let cap_row = cap.iter().find(|r| r.artifact_id == "cap-1").unwrap();
        assert_eq!(cap_row.pos, None);
        assert!(!cap_row.used);
        let sid_b = db.memory_recalls_for_session("sid-b").unwrap();
        assert_eq!(sid_b.len(), 1, "sid-b must not see sid-a's serves");
        assert_eq!(sid_b[0].artifact_id, "cap-9");

        type RecallCols = (
            String,
            String,
            String,
            Option<String>,
            Option<i64>,
            i64,
            Option<i64>,
            Option<String>,
            Option<i64>,
        );
        let (
            memory_kb,
            memory_id,
            session_id,
            turn_id,
            recalled_at,
            used,
            pos,
            title,
            injected_chars,
        ): RecallCols = db
            .conn
            .query_row(
                "SELECT memory_kb, memory_id, session_id, turn_id, recalled_at,
                        used, pos, title, injected_chars
                 FROM memory_recalls WHERE artifact_id = ?1",
                params!["served-sid-a-1700000500-1"],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(memory_kb, "notes");
        assert_eq!(memory_id, "cccccccccccc");
        assert_eq!(session_id, "sid-a");
        assert_eq!(turn_id, None, "turn_id is nullable; a live serve has none");
        assert_eq!(recalled_at, Some(1_700_000_500));
        assert_eq!(used, 0);
        assert_eq!(pos, Some(1));
        assert_eq!(title.as_deref(), Some("retry cap"));
        assert_eq!(injected_chars, Some(42));

        // Capture rows written without the new columns stay NULL, and still read.
        let (legacy_title, legacy_chars): (Option<String>, Option<i64>) = db
            .conn
            .query_row(
                "SELECT title, injected_chars FROM memory_recalls WHERE artifact_id = ?1",
                params!["cap-9"],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(legacy_title, None);
        assert_eq!(legacy_chars, None);

        // A later capture replace deletes only its own artifact_id.
        db.memory_recalls_replace(
            "cap-1",
            &[memory_recall_row(
                "notes",
                "eeeeeeeeeeee",
                "sid-a",
                "t-2",
                Some(300),
                "cap-1",
            )],
        )
        .unwrap();
        assert_eq!(raw_count(&db, "cap-1"), 1);
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-1"), 1);
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-2"), 1);
        assert_eq!(raw_count(&db, "cap-9"), 1);
        let cap = db.memory_recalls_for_session("sid-a").unwrap();
        assert!(
            cap.iter()
                .any(|r| r.memory_id == "eeeeeeeeeeee" && r.artifact_id == "cap-1"),
            "replace rewrites the capture row and does not delete it"
        );
        assert!(
            cap.iter()
                .any(|r| r.artifact_id == "served-sid-a-1700000500-1"),
            "replace must not hide the served row"
        );
        assert_eq!(cap.len(), 3);
        // Equal cutoff is not older-than. A later cutoff drops only serves.
        assert_eq!(db.memory_recalls_prune_served(1_700_000_500).unwrap(), 0);
        assert_eq!(db.memory_recalls_prune_served(1_700_000_501).unwrap(), 2);
        assert_eq!(
            raw_count(&db, "cap-1"),
            1,
            "prune must not delete capture rows"
        );
        assert_eq!(raw_count(&db, "cap-9"), 1);
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-1"), 0);
        assert_eq!(raw_count(&db, "served-sid-a-1700000500-2"), 0);
        let after = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].artifact_id, "cap-1");
    }

    /// v0.44 H1/I1 (M7 reader side + lagging-capture race) — an injection that
    /// is BOTH a live serve and a row of the session's landed capture counts
    /// ONCE on every reader, even when the serve was appended AFTER the
    /// capture replace (so the write-side retire in `memory_recalls_replace`
    /// never saw it). A serve the capture does not cover — other memory, or
    /// the same memory outside `SERVE_CAPTURE_SLACK_SECS` — still counts.
    #[test]
    fn served_row_covered_by_a_landed_capture_is_counted_once_on_every_reader() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        let mut captured = memory_recall_row(
            "notes",
            "aaaaaaaaaaaa",
            "sid-a",
            "t-1",
            Some(1_700_000_100),
            "cap-1",
        );
        captured.pos = Some(1);
        db.memory_recalls_replace("cap-1", &[captured]).unwrap();
        // The capture has landed; NOW the hook's serve for the same injection
        // arrives (30 s after the turn ts), plus an unrelated serve.
        let served = |id: &str, pos: u32, at: i64| ServedRecallRow {
            memory_kb: "notes".into(),
            memory_id: id.into(),
            pos,
            title: "t".into(),
            injected_chars: 1,
            served_at: at,
        };
        db.memory_recalls_append(
            "sid-a",
            &[
                served("aaaaaaaaaaaa", 1, 1_700_000_130),
                served("bbbbbbbbbbbb", 2, 1_700_000_131),
            ],
        )
        .unwrap();
        let ids = |db: &Db| -> Vec<String> {
            db.memory_recalls_for_session("sid-a")
                .unwrap()
                .into_iter()
                .map(|r| r.memory_id)
                .collect()
        };
        assert_eq!(
            ids(&db),
            vec!["aaaaaaaaaaaa".to_string(), "bbbbbbbbbbbb".to_string()],
            "the covered serve must not duplicate the capture row; the uncovered one stays"
        );
        let counts = |db: &Db, id: &str| -> u32 {
            db.memory_recalls_counts_for_ids(None, &[id.to_string()], None)
                .unwrap()
                .first()
                .map_or(0, |c| c.count)
        };
        assert_eq!(
            counts(&db, "aaaaaaaaaaaa"),
            1,
            "census counts the injection once"
        );
        assert_eq!(counts(&db, "bbbbbbbbbbbb"), 1);
        let weekly: u32 = db
            .memory_recalls_weekly_for_ids(None, &["aaaaaaaaaaaa".to_string()], 1_700_000_200)
            .unwrap()
            .iter()
            .map(|w| w.count)
            .sum();
        assert_eq!(weekly, 1, "the weekly histogram counts the injection once");
        assert_eq!(
            db.memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 10)
                .unwrap()
                .len(),
            1,
            "recalled-by lists the injection once"
        );

        // Same memory + pos but far outside the slack: a different injection.
        db.memory_recalls_append("sid-a", &[served("aaaaaaaaaaaa", 1, 1_700_001_000)])
            .unwrap();
        assert_eq!(counts(&db, "aaaaaaaaaaaa"), 2);
    }

    /// v044-X3 — ids collide across corpora (invariant #7 v2: the id hashes the
    /// source-relative path), so a capture row for `notes`/X must neither hide
    /// nor retire a live serve of `other`/X in the same session at the same
    /// pos and time. Covers BOTH the read-side predicate and the write-side
    /// retire rule, which must agree.
    #[test]
    fn served_coverage_and_retire_key_on_memory_kb_as_well_as_id() {
        let served = |kb: &str, id: &str, at: i64| ServedRecallRow {
            memory_kb: kb.into(),
            memory_id: id.into(),
            pos: 1,
            title: "t".into(),
            injected_chars: 1,
            served_at: at,
        };
        let capture = |db: &mut Db| {
            let mut c = memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(1_700_000_100),
                "cap-1",
            );
            c.pos = Some(1);
            db.memory_recalls_replace("cap-1", &[c]).unwrap();
        };
        // Read side: serve appended AFTER the capture landed.
        let mut db_r = db();
        db_r.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        capture(&mut db_r);
        db_r.memory_recalls_append(
            "sid-a",
            &[
                served("notes", "aaaaaaaaaaaa", 1_700_000_130),
                served("other", "aaaaaaaaaaaa", 1_700_000_130),
            ],
        )
        .unwrap();
        let kbs: Vec<String> = db_r
            .memory_recalls_for_session("sid-a")
            .unwrap()
            .into_iter()
            .map(|r| r.memory_kb)
            .collect();
        assert_eq!(
            kbs,
            vec!["notes".to_string(), "other".to_string()],
            "the capture covers notes/X only; other/X's serve is a different memory"
        );

        // Write side: serves appended BEFORE the capture replace.
        let mut db_w = db();
        db_w.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db_w.memory_recalls_append(
            "sid-a",
            &[
                served("notes", "aaaaaaaaaaaa", 1_700_000_130),
                served("other", "aaaaaaaaaaaa", 1_700_000_130),
            ],
        )
        .unwrap();
        capture(&mut db_w);
        let raw: Vec<String> = db_w
            .memory_recalls_for_session("sid-a")
            .unwrap()
            .into_iter()
            .map(|r| format!("{}:{}", r.memory_kb, r.artifact_id.starts_with("served-")))
            .collect();
        assert_eq!(
            raw,
            vec!["notes:false".to_string(), "other:true".to_string()],
            "replace retires notes/X's serve only; other/X's serve survives"
        );
    }

    /// v0.44 F10 — recall coverage: landed turns come from the newest
    /// capture's `turn_id`s, lost turns are serve instants NO capture row
    /// covers; a stale capture's rows and an out-of-window session do not
    /// count.
    #[test]
    fn sessions_recall_coverage_splits_landed_from_lost() {
        let mut db = db();
        let mut old = session_row("cap-old", "sid-a", 1_700_000_000);
        old.user_turns = 4;
        db.sessions_upsert(&old).unwrap();
        let mut new = session_row("cap-new", "sid-a", 1_700_000_100);
        new.user_turns = 10;
        db.sessions_upsert(&new).unwrap();
        let mut outside = session_row("cap-out", "sid-b", 1_600_000_000);
        outside.user_turns = 99;
        db.sessions_upsert(&outside).unwrap();
        let row = |turn: &str, art: &str, at: i64, id: &str, pos: u32| {
            let mut r = memory_recall_row("notes", id, "sid-a", turn, Some(at), art);
            r.pos = Some(pos);
            r
        };
        // Stale capture: its turn must NOT count.
        db.memory_recalls_replace(
            "cap-old",
            &[row("t-stale", "cap-old", 1_700_000_010, "aaaaaaaaaaaa", 1)],
        )
        .unwrap();
        // Newest capture: two hits on t-1 (one turn) + one on t-2.
        db.memory_recalls_replace(
            "cap-new",
            &[
                row("t-1", "cap-new", 1_700_000_200, "aaaaaaaaaaaa", 1),
                row("t-1", "cap-new", 1_700_000_200, "bbbbbbbbbbbb", 2),
                row("t-2", "cap-new", 1_700_000_300, "cccccccccccc", 1),
            ],
        )
        .unwrap();
        let served = |id: &str, pos: u32, at: i64| ServedRecallRow {
            memory_kb: "notes".into(),
            memory_id: id.into(),
            pos,
            title: "t".into(),
            injected_chars: 1,
            served_at: at,
        };
        db.memory_recalls_append(
            "sid-a",
            &[
                // covered by the t-1 capture row (same memory + pos, close)
                served("aaaaaaaaaaaa", 1, 1_700_000_210),
                // not covered by anything: the harness never injected it
                served("dddddddddddd", 1, 1_700_000_900),
                served("eeeeeeeeeeee", 2, 1_700_000_900),
            ],
        )
        .unwrap();
        let rows = db.sessions_recall_coverage(1_700_000_000).unwrap();
        assert_eq!(rows.len(), 1, "one newest capture in the window: {rows:?}");
        let r = &rows[0];
        assert_eq!(r.session_id, "sid-a");
        assert_eq!(
            r.user_turns, 10,
            "newest capture's user_turns, not the stale one"
        );
        assert_eq!(
            r.landed_turns, 2,
            "t-1 and t-2; the stale capture's turn excluded"
        );
        assert_eq!(
            r.lost_turns, 1,
            "two uncovered serves share one instant = one turn"
        );
    }

    /// A subagent's capture (tree root stamped) is marked as one; a parent id
    /// alone is not, matching what `GET /api/sessions` hides by default.
    #[test]
    fn sessions_recall_coverage_marks_subagent_captures() {
        let mut db = db();
        let main = session_row("cap-main", "sid-main", 1_700_000_000);
        db.sessions_upsert(&main).unwrap();
        let mut child = session_row("cap-child", "sid-child", 1_700_000_100);
        child.parent_session_id = Some("sid-main".into());
        child.root_session_id = Some("sid-main".into());
        db.sessions_upsert(&child).unwrap();
        let mut stray = session_row("cap-stray", "sid-stray", 1_700_000_200);
        stray.parent_session_id = Some("sid-main".into());
        db.sessions_upsert(&stray).unwrap();
        let mut rows: Vec<(String, bool)> = db
            .sessions_recall_coverage(0)
            .unwrap()
            .into_iter()
            .map(|r| (r.session_id, r.is_subagent))
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                ("sid-child".to_string(), true),
                ("sid-main".to_string(), false),
                ("sid-stray".to_string(), false),
            ]
        );
    }

    /// v0.44 H1/I1 (A3.f9) — deleting a session's LAST capture drops its
    /// live-serve rows (tied to no artifact, so neither the cascade nor the
    /// sweep reached them); deleting one of several captures keeps them.
    #[test]
    fn deleting_the_last_capture_drops_served_rows_but_not_while_another_remains() {
        use crate::cascade::CascadeMode;
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-2", "sid-a", 1_700_000_500))
            .unwrap();
        db.sessions_upsert(&session_row("cap-9", "sid-b", 1_700_000_000))
            .unwrap();
        let served = |sid: &str| {
            let rows = [ServedRecallRow {
                memory_kb: "notes".into(),
                memory_id: "cccccccccccc".into(),
                pos: 1,
                title: "t".into(),
                injected_chars: 1,
                served_at: 1_700_000_900,
            }];
            (sid.to_string(), rows)
        };
        for sid in ["sid-a", "sid-b"] {
            let (sid, rows) = served(sid);
            db.memory_recalls_append(&sid, &rows).unwrap();
        }
        let served_left = |db: &Db, sid: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_recalls \
                     WHERE session_id = ?1 AND artifact_id LIKE 'served-%'",
                    params![sid],
                    |r| r.get(0),
                )
                .unwrap()
        };
        db.cascade_delete_doc("cap-1", CascadeMode::Full).unwrap();
        assert_eq!(
            served_left(&db, "sid-a"),
            1,
            "cap-2 still holds the session"
        );
        db.cascade_delete_doc("cap-2", CascadeMode::Full).unwrap();
        assert_eq!(
            served_left(&db, "sid-a"),
            0,
            "last capture gone: serves go too"
        );
        assert_eq!(served_left(&db, "sid-b"), 1, "another session is untouched");
        assert_eq!(db.sessions_delete("cap-9").unwrap(), 1);
        assert_eq!(
            served_left(&db, "sid-b"),
            0,
            "sessions_delete drops them too"
        );
    }

    /// CT-C5 — the CT-B2 "recalled by" read surfaces `used` per row and
    /// stays scoped to each row's OWN session's newest capture (a stale
    /// re-capture's rows must not leak in).
    #[test]
    fn memory_recalls_for_memory_surfaces_used_per_row_and_scopes_to_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-a", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-a",
            &[MemoryRecallRow {
                used: true,
                ..memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-1", Some(100), "cap-a")
            }],
        )
        .unwrap();
        // sid-b's stale capture — must never surface once superseded.
        db.sessions_upsert(&session_row("cap-b-stale", "sid-b", 1_700_000_100))
            .unwrap();
        db.memory_recalls_replace(
            "cap-b-stale",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-b",
                "t-1",
                Some(9_999),
                "cap-b-stale",
            )],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-b-live", "sid-b", 1_700_000_200))
            .unwrap();
        db.memory_recalls_replace(
            "cap-b-live",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-b",
                "t-1",
                Some(300),
                "cap-b-live",
            )],
        )
        .unwrap();

        let rows = db
            .memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 50)
            .unwrap();
        assert_eq!(rows.len(), 2, "sid-a's row + sid-b's LIVE capture only");
        // The stale capture's row (recalled_at 9_999) must be gone — sid-b
        // contributes only its live capture's row (recalled_at 300).
        let sid_b = rows.iter().find(|r| r.session_id == "sid-b").unwrap();
        assert_eq!(sid_b.recalled_at, Some(300));
        let used_flags: std::collections::HashSet<bool> = rows.iter().map(|r| r.used).collect();
        assert_eq!(used_flags, std::collections::HashSet::from([true, false]));

        // A different memory id: nothing.
        assert!(db
            .memory_recalls_for_memory("notes", "zzzzzzzzzzzz", 50)
            .unwrap()
            .is_empty());
        // A mismatched memory_kb filter: nothing.
        assert!(db
            .memory_recalls_for_memory("other-kb", "aaaaaaaaaaaa", 50)
            .unwrap()
            .is_empty());
    }

    /// The bug this milestone's revision fixes: captures for one session do
    /// NOT necessarily arrive/replace in monotonic `started_at` order (the
    /// original `memory_recalls_replace` assumed they did, keying the
    /// delete on `session_id` alone). Even when the STALE capture's own
    /// `memory_recalls_replace` call runs SECOND (after the newer one),
    /// `memory_recalls_for_session` must still resolve to whichever capture
    /// has the larger `started_at` — never "whichever was written last".
    #[test]
    fn memory_recalls_for_session_resolves_newest_by_started_at_not_write_order() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-late", "sid-a", 1_700_000_200))
            .unwrap();
        db.sessions_upsert(&session_row("cap-early", "sid-a", 1_700_000_100))
            .unwrap();

        // Write the LATER-started capture FIRST, the EARLIER-started one
        // SECOND — the opposite of wall-clock/insertion order.
        db.memory_recalls_replace(
            "cap-late",
            &[memory_recall_row(
                "notes",
                "bbbbbbbbbbbb",
                "sid-a",
                "t-2",
                Some(200),
                "cap-late",
            )],
        )
        .unwrap();
        db.memory_recalls_replace(
            "cap-early",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(100),
                "cap-early",
            )],
        )
        .unwrap();

        // Both captures' rows are alive in the table (neither delete
        // touched the other's artifact_id) — the READ must still pick
        // "cap-late" by started_at, even though "cap-early" was written
        // most recently.
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(rows.len(), 1, "read scopes to ONE capture's rows");
        assert_eq!(
            rows[0].artifact_id, "cap-late",
            "started_at DESC picks the newest capture regardless of write order"
        );
        assert_eq!(rows[0].memory_id, "bbbbbbbbbbbb");
    }

    fn served(kb: &str, id: &str, pos: u32, at: i64) -> ServedRecallRow {
        ServedRecallRow {
            memory_kb: kb.into(),
            memory_id: id.into(),
            pos,
            title: "t".into(),
            injected_chars: 1,
            served_at: at,
        }
    }

    /// SG-Q3 — a serve row alone counts; other sessions do not; the T cutoff
    /// applies; an id collision across two memory kbs stays two pairs.
    #[test]
    fn served_to_session_serve_only_cutoff_other_session_and_kb_collision() {
        let mut db = db();
        db.memory_recalls_append(
            "sid-a",
            &[
                served("notes", "aaaaaaaaaaaa", 1, 1_000),
                served("main", "aaaaaaaaaaaa", 2, 1_000),
            ],
        )
        .unwrap();
        db.memory_recalls_append("sid-a", &[served("notes", "oldoldoldold", 1, 100)])
            .unwrap();
        db.memory_recalls_append("sid-b", &[served("notes", "bbbbbbbbbbbb", 1, 1_000)])
            .unwrap();
        let got = db.memory_recalls_served_to_session("sid-a", 500).unwrap();
        assert_eq!(
            got,
            vec![
                ("main".to_string(), "aaaaaaaaaaaa".to_string()),
                ("notes".to_string(), "aaaaaaaaaaaa".to_string())
            ]
        );
        let all = db.memory_recalls_served_to_session("sid-a", 0).unwrap();
        assert_eq!(all.len(), 3);
        assert!(db
            .memory_recalls_served_to_session("sid-none", 0)
            .unwrap()
            .is_empty());
    }

    /// SG-Q3 — NULL `recalled_at` capture rows: all count at since=0; with a
    /// cutoff they are judged by the owning session's `ended_at`.
    #[test]
    fn served_to_session_null_recalled_at_judged_by_capture_time() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "sid-a", 1_000))
            .unwrap(); // ended_at 1_600
        db.memory_recalls_replace(
            "cap-old",
            &[memory_recall_row(
                "notes",
                "beforebefore",
                "sid-a",
                "t-0",
                None,
                "cap-old",
            )],
        )
        .unwrap();
        let got = db.memory_recalls_served_to_session("sid-a", 0).unwrap();
        assert_eq!(got.len(), 1);
        // cutoff after the capture ended: not served
        assert!(db
            .memory_recalls_served_to_session("sid-a", 2_000)
            .unwrap()
            .is_empty());
        // cutoff before the capture ended: served
        assert_eq!(
            db.memory_recalls_served_to_session("sid-a", 1_500)
                .unwrap()
                .len(),
            1
        );
    }

    /// SG-Q3 — a capture row counts, and a serve it covers is not a second
    /// pair (distinct), while a stale capture's rows do not count.
    #[test]
    fn served_to_session_capture_covered_and_stale_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-old",
            &[memory_recall_row(
                "notes",
                "staleaaaaaaa",
                "sid-a",
                "t-0",
                Some(1_700_000_010),
                "cap-old",
            )],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-new", "sid-a", 1_700_000_100))
            .unwrap();
        db.memory_recalls_replace(
            "cap-new",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(1_700_000_120),
                "cap-new",
            )],
        )
        .unwrap();
        db.memory_recalls_append(
            "sid-a",
            &[served("notes", "aaaaaaaaaaaa", 1, 1_700_000_121)],
        )
        .unwrap();
        let got = db.memory_recalls_served_to_session("sid-a", 0).unwrap();
        assert_eq!(got, vec![("notes".to_string(), "aaaaaaaaaaaa".to_string())]);
    }

    /// SG-Q3 — a segment chain: serves stamped with the raw id and capture
    /// rows of a part (`segment_of = raw`) both count for the logical id.
    #[test]
    fn served_to_session_spans_segment_chain() {
        let mut db = db();
        let mut part = session_row("cap-p1", "sid-a-p01", 1_700_000_100);
        part.segment_of = Some("sid-a".into());
        db.sessions_upsert(&part).unwrap();
        db.memory_recalls_replace(
            "cap-p1",
            &[memory_recall_row(
                "notes",
                "partaaaaaaaa",
                "sid-a-p01",
                "t-1",
                Some(1_700_000_120),
                "cap-p1",
            )],
        )
        .unwrap();
        db.memory_recalls_append(
            "sid-a",
            &[served("notes", "rawaaaaaaaaa", 1, 1_700_000_050)],
        )
        .unwrap();
        let got = db.memory_recalls_served_to_session("sid-a", 0).unwrap();
        let ids: Vec<&str> = got.iter().map(|(_, i)| i.as_str()).collect();
        assert_eq!(ids, vec!["partaaaaaaaa", "rawaaaaaaaaa"]);
        assert!(db
            .memory_recalls_served_to_session("sid-other", 0)
            .unwrap()
            .is_empty());
    }

    /// MI-W1.1 (revised) — `sessions_delete` cascades to `memory_recalls`,
    /// scoped to exactly the deleted capture's own `artifact_id` — a STALE
    /// capture being unlinked drops ONLY its own rows (verified via a raw
    /// count, since a read-time filter alone wouldn't distinguish "hidden"
    /// from "actually deleted") and never touches a different, live
    /// capture's rows for the same session_id.
    #[test]
    fn sessions_delete_drops_memory_recalls_for_that_capture_only() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-old",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(100),
                "cap-old",
            )],
        )
        .unwrap();
        // A newer capture arrives (its own `sessions` row lands first, same
        // as production's session-capture → memory-recall-ledger hook
        // order) — its rows carry "cap-new", and "cap-old"'s rows are
        // UNTOUCHED (a different artifact_id, never deleted by another
        // capture's replace).
        db.sessions_upsert(&session_row("cap-new", "sid-a", 1_700_000_100))
            .unwrap();
        db.memory_recalls_replace(
            "cap-new",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(150),
                "cap-new",
            )],
        )
        .unwrap();

        // Both captures' rows exist in the table right now.
        let raw_count = |db: &Db, artifact_id: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_recalls WHERE artifact_id = ?1",
                    params![artifact_id],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(raw_count(&db, "cap-old"), 1);
        assert_eq!(raw_count(&db, "cap-new"), 1);

        // Unlinking the STALE "cap-old" capture removes exactly its own row
        // and must NOT drop the live "cap-new" row.
        db.sessions_delete("cap-old").unwrap();
        assert_eq!(
            raw_count(&db, "cap-old"),
            0,
            "the stale capture's row is truly gone"
        );
        assert_eq!(
            raw_count(&db, "cap-new"),
            1,
            "the live capture's row survives"
        );
        assert_eq!(
            db.memory_recalls_for_session("sid-a").unwrap().len(),
            1,
            "read still resolves to the live capture"
        );

        // Unlinking the LIVE capture does drop it too.
        db.sessions_delete("cap-new").unwrap();
        assert_eq!(raw_count(&db, "cap-new"), 0);
        assert!(db.memory_recalls_for_session("sid-a").unwrap().is_empty());
    }

    /// MI-W1.2/W1.3 (revised) — `memory_recalls_counts_for_ids` groups by
    /// memory_id, SUMS the count across multiple recalling sessions'
    /// NEWEST captures, and takes the MAX `recalled_at`; the `memory_kb`
    /// filter narrows to one target corpus. A stale, superseded capture's
    /// rows must never contribute to the count (the double-count class this
    /// revision fixes) — proven here by giving the stale capture rows with
    /// a LARGER `recalled_at` than anything live: if the stale-exclusion
    /// were broken, `last_recalled_at`/`count` would pick them up and the
    /// test would catch it immediately.
    #[test]
    fn memory_recalls_counts_for_ids_sums_and_maxes() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-a", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-a",
            &[MemoryRecallRow {
                used: true,
                ..memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-1", Some(100), "cap-a")
            }],
        )
        .unwrap();
        // sid-b's FIRST (now stale) capture — deliberately carries the
        // LARGEST `recalled_at` values of the whole test, so a broken
        // stale-exclusion would surface as a wrong max/count below.
        db.sessions_upsert(&session_row("cap-b-stale", "sid-b", 1_700_000_100))
            .unwrap();
        db.memory_recalls_replace(
            "cap-b-stale",
            &[
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-b",
                    "t-1",
                    Some(9_999),
                    "cap-b-stale",
                ),
                memory_recall_row(
                    "other-kb",
                    "aaaaaaaaaaaa",
                    "sid-b",
                    "t-2",
                    Some(9_998),
                    "cap-b-stale",
                ),
            ],
        )
        .unwrap();
        // sid-b's LATER (live) re-capture — a newer `started_at`, supersedes
        // "cap-b-stale" for reads even though every row it wrote has a
        // SMALLER `recalled_at` than the stale rows above.
        db.sessions_upsert(&session_row("cap-b-live", "sid-b", 1_700_000_200))
            .unwrap();
        db.memory_recalls_replace(
            "cap-b-live",
            &[
                // used=false — proves used_count doesn't just mirror count.
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-b",
                    "t-1",
                    Some(300),
                    "cap-b-live",
                ),
                // A DIFFERENT memory_kb — must be excluded when the caller
                // filters to "notes", but counted when unfiltered.
                MemoryRecallRow {
                    used: true,
                    ..memory_recall_row(
                        "other-kb",
                        "aaaaaaaaaaaa",
                        "sid-b",
                        "t-2",
                        Some(500),
                        "cap-b-live",
                    )
                },
            ],
        )
        .unwrap();

        let counts = db
            .memory_recalls_counts_for_ids(Some("notes"), &["aaaaaaaaaaaa".to_string()], None)
            .unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].memory_id, "aaaaaaaaaaaa");
        assert_eq!(
            counts[0].count, 2,
            "summed across sid-a's row + sid-b's LIVE capture's notes row only"
        );
        assert_eq!(
            counts[0].last_recalled_at,
            Some(300),
            "max recalled_at across the two LIVE rows — the stale 9999/9998 never leak in"
        );
        // CT-C5 — used_count sums only the `used=true` rows, NOT count:
        // sid-a's row is used, sid-b-live's "notes" row is not.
        assert_eq!(
            counts[0].used_count, 1,
            "used_count must not just mirror count"
        );

        // No filter — widens to also count sid-b's live "other-kb" row.
        let unfiltered = db
            .memory_recalls_counts_for_ids(None, &["aaaaaaaaaaaa".to_string()], None)
            .unwrap();
        assert_eq!(
            unfiltered[0].count, 3,
            "sid-a + sid-b-live's notes row + sid-b-live's other-kb row"
        );
        assert_eq!(
            unfiltered[0].last_recalled_at,
            Some(500),
            "the stale capture's 9999/9998 recalled_at values never win the MAX"
        );
        assert_eq!(
            unfiltered[0].used_count, 2,
            "sid-a's row + sid-b-live's other-kb row are used; sid-b-live's notes row is not"
        );

        // An id with zero rows is simply absent, not a zero-count entry.
        let empty = db
            .memory_recalls_counts_for_ids(Some("notes"), &["zzzzzzzzzzzz".to_string()], None)
            .unwrap();
        assert!(empty.is_empty());
    }

    /// CT-B2 — `memory_recalls_for_memory` must collapse a re-captured
    /// session down to ONE row, not double-count across its stale and live
    /// captures. Mirrors `memory_recalls_counts_for_ids_sums_and_maxes`'s
    /// stale-vs-live setup but asserts on the per-row read instead of an
    /// aggregate.
    #[test]
    fn memory_recalls_for_memory_collapses_multi_capture_to_newest() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-stale", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-stale",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(9_999),
                "cap-stale",
            )],
        )
        .unwrap();
        // A later re-capture of the SAME session — supersedes "cap-stale"
        // for reads even though its own row's `recalled_at` is smaller.
        db.sessions_upsert(&session_row("cap-live", "sid-a", 1_700_000_200))
            .unwrap();
        db.memory_recalls_replace(
            "cap-live",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-2",
                Some(100),
                "cap-live",
            )],
        )
        .unwrap();

        let rows = db
            .memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 50)
            .unwrap();
        assert_eq!(
            rows.len(),
            1,
            "sid-a's stale capture must not surface a second row"
        );
        assert_eq!(rows[0].session_id, "sid-a");
        assert_eq!(rows[0].turn_id.as_deref(), Some("t-2"));
        assert_eq!(rows[0].recalled_at, Some(100));
        assert_eq!(rows[0].title.as_deref(), Some("a readable title"));
    }

    /// CT-B2 — multiple DIFFERENT sessions recalling the same memory come
    /// back newest-`recalled_at`-first.
    #[test]
    fn memory_recalls_for_memory_orders_across_sessions_newest_first() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-a", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-a",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(100),
                "cap-a",
            )],
        )
        .unwrap();
        db.sessions_upsert(&session_row("cap-b", "sid-b", 1_700_000_100))
            .unwrap();
        db.memory_recalls_replace(
            "cap-b",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-b",
                "t-1",
                Some(500),
                "cap-b",
            )],
        )
        .unwrap();
        // A different memory entirely — must never show up.
        db.memory_recalls_replace(
            "cap-b",
            &[
                memory_recall_row("notes", "aaaaaaaaaaaa", "sid-b", "t-1", Some(500), "cap-b"),
                memory_recall_row("notes", "bbbbbbbbbbbb", "sid-b", "t-2", Some(900), "cap-b"),
            ],
        )
        .unwrap();

        let rows = db
            .memory_recalls_for_memory("notes", "aaaaaaaaaaaa", 50)
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session_id, "sid-b", "recalled_at 500 sorts first");
        assert_eq!(rows[1].session_id, "sid-a", "recalled_at 100 sorts second");

        // A memory_kb that doesn't match returns nothing.
        let wrong_kb = db
            .memory_recalls_for_memory("other-kb", "aaaaaaaaaaaa", 50)
            .unwrap();
        assert!(wrong_kb.is_empty());
    }

    /// CT-B2 — a memory id with zero ledger rows returns an empty vec, not
    /// an error.
    #[test]
    fn memory_recalls_for_memory_absent_memory_is_empty() {
        let db = db();
        let rows = db
            .memory_recalls_for_memory("notes", "zzzzzzzzzzzz", 50)
            .unwrap();
        assert!(rows.is_empty());
    }

    /// MI-W4.2a — `memory_recalls_weekly_for_ids` buckets by weeks-ago,
    /// clamps far-past rows into the LAST bucket instead of growing the
    /// histogram, and lands a null `recalled_at` in bucket 0 rather than
    /// dropping it.
    #[test]
    fn memory_recalls_weekly_for_ids_buckets_clamps_and_handles_null() {
        let mut db = db();
        let now = 1_700_000_000_i64;
        const WEEK: i64 = 604_800;
        db.sessions_upsert(&session_row("cap-a", "sid-a", now))
            .unwrap();
        db.memory_recalls_replace(
            "cap-a",
            &[
                // This week.
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-a",
                    "t-1",
                    Some(now - 100),
                    "cap-a",
                ),
                // ~2 weeks ago.
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-a",
                    "t-2",
                    Some(now - 2 * WEEK - 100),
                    "cap-a",
                ),
                // Far past (50 weeks ago) — must clamp into the LAST bucket,
                // never grow the histogram width.
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-a",
                    "t-3",
                    Some(now - 50 * WEEK),
                    "cap-a",
                ),
                // No timestamp at all — must land in bucket 0, not be dropped.
                memory_recall_row("notes", "aaaaaaaaaaaa", "sid-a", "t-4", None, "cap-a"),
            ],
        )
        .unwrap();

        let rows = db
            .memory_recalls_weekly_for_ids(Some("notes"), &["aaaaaaaaaaaa".to_string()], now)
            .unwrap();
        let bucket = |wk: i64| {
            rows.iter()
                .find(|r| r.weeks_ago == wk)
                .map(|r| r.count)
                .unwrap_or(0)
        };
        assert_eq!(
            bucket(0),
            2,
            "this-week row + the null-timestamp row: {rows:?}"
        );
        assert_eq!(bucket(2), 1, "the ~2-weeks-ago row: {rows:?}");
        assert_eq!(
            bucket(MEMORY_RECALL_WEEKLY_BUCKETS - 1),
            1,
            "the 50-weeks-ago row clamps into the last bucket: {rows:?}"
        );
        let total: u32 = rows.iter().map(|r| r.count).sum();
        assert_eq!(total, 4, "every row accounted for exactly once: {rows:?}");

        // Empty id list short-circuits without querying.
        assert!(db
            .memory_recalls_weekly_for_ids(None, &[], now)
            .unwrap()
            .is_empty());

        // An id with zero rows is simply absent.
        let empty = db
            .memory_recalls_weekly_for_ids(Some("notes"), &["zzzzzzzzzzzz".to_string()], now)
            .unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn session_files_replace_round_trips_and_is_wholesale() {
        let mut db = db();
        // Parent session row must exist — the manifest query resolves the newest
        // capture via `sessions` (#11). Prod always has it (enrich hook order).
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.session_files_replace(
            "art-1",
            &[
                session_file("art-1", "sid-a", "/p/a.rs", "read"),
                session_file("art-1", "sid-a", "/p/b.rs", "edit"),
            ],
        )
        .unwrap();
        assert_eq!(db.session_files_for_session("sid-a").unwrap().len(), 2);
        // Replace is wholesale: the old set is gone, only the new one remains.
        db.session_files_replace(
            "art-1",
            &[session_file("art-1", "sid-a", "/p/c.rs", "write")],
        )
        .unwrap();
        let files = db.session_files_for_session("sid-a").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "/p/c.rs");
    }

    /// V0026/W0.5 — `via_subagent` round-trips through `session_files_replace`
    /// and every read path (`for_session`/`for_artifact`/`for_basename`); a
    /// plain `session_file(...)` fixture (via_subagent: false, the default)
    /// must never be misread as subagent-sourced.
    #[test]
    fn session_files_via_subagent_round_trips_on_every_read_path() {
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        let mut from_agent = session_file("art-1", "sid-a", "kb/sub.html", "edit");
        from_agent.via_subagent = true;
        from_agent.in_corpus = true;
        from_agent.target_kb = Some("kb".into());
        from_agent.target_artifact_id = Some("abc123def456".into());
        let from_main = session_file("art-1", "sid-a", "/p/main.rs", "read");
        db.session_files_replace("art-1", &[from_agent, from_main])
            .unwrap();

        let by_session = db.session_files_for_session("sid-a").unwrap();
        let agent_row = by_session.iter().find(|f| f.path == "kb/sub.html").unwrap();
        assert!(agent_row.via_subagent);
        let main_row = by_session.iter().find(|f| f.path == "/p/main.rs").unwrap();
        assert!(!main_row.via_subagent);

        let by_artifact = db.session_files_for_artifact("kb", "abc123def456").unwrap();
        assert_eq!(by_artifact.len(), 1);
        assert!(by_artifact[0].via_subagent);

        let by_basename = db.session_files_for_basename("sub.html").unwrap();
        assert_eq!(by_basename.len(), 1);
        assert!(by_basename[0].via_subagent);
    }

    fn linked(
        art: &str,
        sid: &str,
        path: &str,
        action: &str,
        kb: &str,
        id: &str,
    ) -> SessionFileRow {
        SessionFileRow {
            in_corpus: true,
            target_kb: Some(kb.into()),
            target_artifact_id: Some(id.into()),
            ..session_file(art, sid, path, action)
        }
    }

    /// `README.md` has one id in every corpus.
    #[test]
    fn session_files_for_artifact_keeps_two_corpora_with_one_id_apart() {
        let mut db = db();
        for (art, sid, kb) in [("art-1", "sid-a", "notes"), ("art-2", "sid-b", "docs")] {
            db.sessions_upsert(&session_row(art, sid, 1_700_000_000))
                .unwrap();
            let row = linked(
                art,
                sid,
                &format!("/srv/{kb}/same.html"),
                "edit",
                kb,
                "same",
            );
            db.session_files_replace(art, &[row]).unwrap();
        }
        let who = |kb: &str| -> Vec<String> {
            db.session_files_for_artifact(kb, "same")
                .unwrap()
                .into_iter()
                .map(|r| r.session_id)
                .collect()
        };
        assert_eq!(who("notes"), ["sid-a"]);
        assert_eq!(who("docs"), ["sid-b"]);
        assert!(who("other").is_empty());
    }

    #[test]
    fn changed_files_are_counted_per_corpus_and_per_whole_session() {
        let mut db = db();
        db.sessions_upsert(&session_row("p1", "sid-a", 1_700_000_000))
            .unwrap();
        let mut part = session_row("p2", "sid-a-p02", 1_700_000_100);
        part.segment_of = Some("sid-a".into());
        part.segment_idx = Some(2);
        db.sessions_upsert(&part).unwrap();
        db.session_files_replace(
            "p1",
            &[
                linked("p1", "sid-a", "/n/a", "write", "notes", "a"),
                linked("p1", "sid-a", "/n/r", "read", "notes", "r"),
                linked("p1", "sid-a", "/d/x", "write", "docs", "x"),
            ],
        )
        .unwrap();
        db.session_files_replace(
            "p2",
            &[
                linked("p2", "sid-a-p02", "/n/a", "edit", "notes", "a"),
                linked("p2", "sid-a-p02", "/n/b", "edit", "notes", "b"),
            ],
        )
        .unwrap();
        let ids = ["sid-a".to_string(), "sid-unknown".to_string()];
        let pair = |id: &str| ("sid-a".to_string(), id.to_string());
        assert_eq!(
            db.session_files_changed_in_kb("notes", &ids).unwrap(),
            [pair("a"), pair("b")]
        );
    }

    fn all_links(db: &Db) -> Vec<StoredFileLink> {
        db.session_files_page(None, 100).unwrap()
    }

    #[test]
    fn relink_pages_in_key_order_and_a_second_pass_changes_nothing() {
        let mut db = db();
        for art in ["art-1", "art-2"] {
            db.sessions_upsert(&session_row(art, art, 1_700_000_000))
                .unwrap();
            let rows: Vec<_> = ["/h/a", "/h/b"]
                .iter()
                .map(|p| session_file(art, art, p, "edit"))
                .collect();
            db.session_files_replace(art, &rows).unwrap();
        }
        let mut seen = Vec::new();
        let mut after = None;
        loop {
            let page = db.session_files_page(after.as_ref(), 3).unwrap();
            let Some(last) = page.last() else { break };
            after = Some(last.key.clone());
            seen.extend(page);
        }
        assert_eq!(seen, all_links(&db));
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0].cwd.as_deref(), Some("/home/user/project/kb"));

        for row in &mut seen {
            row.link = FileLink {
                in_corpus: true,
                target_kb: Some("notes".into()),
                target_artifact_id: Some(row.key.path.clone()),
            };
        }
        assert_eq!(db.session_files_relink(&seen).unwrap(), 4);
        assert_eq!(all_links(&db), seen);
        assert_eq!(db.session_files_relink(&seen).unwrap(), 0);
        // Reading a page never writes, and `path` stays what it was.
        assert_eq!(all_links(&db)[0].key.path, "/h/a");
    }

    /// A capture can replace the rows between the page and the write.
    #[test]
    fn relink_leaves_a_row_that_was_replaced_in_between_alone() {
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        let old = [
            session_file("art-1", "sid-a", "gone.html", "edit"),
            session_file("art-1", "sid-a", "kept.html", "edit"),
        ];
        db.session_files_replace("art-1", &old).unwrap();
        let mut page = all_links(&db);
        for row in &mut page {
            row.link = FileLink {
                in_corpus: true,
                target_kb: Some("notes".into()),
                target_artifact_id: Some("stale".into()),
            };
        }
        // The new capture has other files, and another working folder.
        let mut newer = session_row("art-1", "sid-a", 1_700_000_000);
        newer.cwd = Some("/home/user/elsewhere".into());
        db.sessions_upsert(&newer).unwrap();
        let new = [
            session_file("art-1", "sid-a", "kept.html", "edit"),
            session_file("art-1", "sid-a", "new.html", "write"),
        ];
        db.session_files_replace("art-1", &new).unwrap();
        let before = all_links(&db);
        assert_eq!(db.session_files_relink(&page).unwrap(), 0);
        assert_eq!(all_links(&db), before);
    }

    #[test]
    fn a_documents_names_go_back_through_its_moves() {
        let mut db = db();
        let mut mv = |old: &str, new: &str, at: i64, done: i64| {
            let row = db
                .moves_insert_intent(old, new, &format!("{old}.html"), &format!("{new}.html"), at)
                .unwrap();
            db.moves_mark_completed(row, done).unwrap();
        };
        mv("a", "b", 100, 101);
        mv("b", "c", 200, 201);
        // Never took place.
        mv("x", "c", 300, crate::relocate::MOVE_ABANDONED_AT);
        let name = |id: &str, from: Option<i64>, until: Option<i64>| DocName {
            id: id.into(),
            from,
            until,
        };
        assert_eq!(
            db.moves_names_of("c").unwrap(),
            [
                name("c", None, None),
                name("b", None, Some(200)),
                name("a", None, Some(100)),
            ]
        );
        assert_eq!(
            db.moves_names_of("never").unwrap(),
            [name("never", None, None)]
        );
        // A new document at `a` is not the one that left it.
        assert_eq!(
            db.moves_names_of("a").unwrap(),
            [name("a", Some(100), None)]
        );
        let now = |from: i64, until: i64| {
            db.moves_named_between(&["a".into(), "c".into(), "never".into()], from, until)
                .unwrap()
                .into_iter()
                .map(|(_, now)| now)
                .collect::<Vec<_>>()
        };
        assert_eq!(now(10, 20), ["c", "c", "never"]);
        // After the move `a` is a new document, not the one that left.
        assert_eq!(now(150, 160), ["a", "c", "never"]);
        // A session that was at work during the move may have meant both.
        assert_eq!(now(90, 110), ["c", "a", "c", "never"]);
    }

    /// `plan` is put aside as `old`, then `draft` becomes the new `plan`.
    #[test]
    fn a_document_moved_to_a_used_name_does_not_inherit_its_past() {
        let mut db = db();
        for (old, new, at) in [("plan", "old", 100), ("draft", "plan", 200)] {
            let row = db
                .moves_insert_intent(old, new, &format!("{old}.html"), &format!("{new}.html"), at)
                .unwrap();
            db.moves_mark_completed(row, at).unwrap();
        }
        let names = db.moves_names_of("plan").unwrap();
        assert_eq!((names[0].id.as_str(), names[0].from), ("plan", Some(100)));
        assert_eq!((names[1].id.as_str(), names[1].until), ("draft", Some(200)));
        // The other direction agrees: a session of before 100 wrote `old`.
        let one = |id: &str, from: i64, until: i64| {
            db.moves_named_between(&[id.to_string()], from, until)
                .unwrap()
        };
        let pair = |a: &str, b: &str| [(a.to_string(), b.to_string())];
        assert_eq!(one("plan", 10, 20), pair("plan", "old"));
        assert_eq!(one("plan", 300, 310), pair("plan", "plan"));
        assert_eq!(one("draft", 10, 20), pair("draft", "plan"));
    }

    #[test]
    fn a_documents_names_end_on_a_cycle_and_at_a_reused_name() {
        let mut db = db();
        let mut mv = |old: &str, new: &str, at: i64| {
            let row = db
                .moves_insert_intent(old, new, &format!("{old}.html"), &format!("{new}.html"), at)
                .unwrap();
            db.moves_mark_completed(row, at).unwrap();
        };
        mv("a", "b", 100);
        mv("b", "a", 200);
        // Then `a` leaves again, and the new document at `a` goes to `d`.
        mv("a", "c", 300);
        mv("a", "d", 400);
        let ids = |id: &str| -> Vec<(String, Option<i64>)> {
            db.moves_names_of(id)
                .unwrap()
                .into_iter()
                .map(|n| (n.id, n.until))
                .collect()
        };
        let at = |id: &str, until: Option<i64>| (id.to_string(), until);
        assert_eq!(
            ids("c"),
            [
                at("c", None),
                at("a", Some(300)),
                at("b", Some(200)),
                at("a", Some(100))
            ]
        );
        assert_eq!(ids("d"), [at("d", None), at("a", Some(400))]);
    }

    #[test]
    fn session_files_for_artifact_filters_to_in_corpus_target() {
        let mut db = db();
        // Parent session required — newest-capture pred (#11) joins sessions.
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        let mut in_corpus = session_file("art-1", "sid-a", "kb/x.html", "edit");
        in_corpus.in_corpus = true;
        in_corpus.target_kb = Some("kb".into());
        in_corpus.target_artifact_id = Some("abc123def456".into());
        let out_of_corpus = session_file("art-1", "sid-a", "/tmp/scratch.txt", "read");
        db.session_files_replace("art-1", &[in_corpus, out_of_corpus])
            .unwrap();
        // Reverse lookup finds the in-corpus edge only.
        let hits = db.session_files_for_artifact("kb", "abc123def456").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].target_kb.as_deref(), Some("kb"));
    }

    /// Regression for the same pre-existing invariant #11 self-correlation
    /// bug the MI-W1.R review pass found in `memory_recalls_counts_for_ids`
    /// (see `session_research_for_sessions_scopes_each_session_to_its_own_newest_capture`
    /// for the full mechanism). `session_files_for_artifact` is a reverse
    /// lookup with NO `session_id` filter of its own — it can legitimately
    /// span every session that ever touched `target_artifact_id`, which is
    /// exactly the multi-session trigger condition. Two DIFFERENT sessions
    /// touch the same target: `sid-b`'s single capture is the GLOBAL-newest
    /// row in the whole `sessions` table; `sid-a` has an older STALE capture
    /// (deliberately carrying a suspicious path so a leak is unmistakable)
    /// plus its own true-newest capture, which is NOT the global newest. A
    /// bare `session_id` self-correlates against the subquery's own
    /// `sessions AS s2`, so the predicate collapses to "whichever session in
    /// the ENTIRE table is globally newest" (`sid-b`) — `sid-a`'s edge then
    /// silently vanishes from the reverse lookup entirely.
    #[test]
    fn session_files_for_artifact_scopes_each_session_to_its_own_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_100))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        // sid-b's ONLY capture — also the GLOBAL max `started_at` in the table.
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_900))
            .unwrap();
        let mut stale = session_file("a-old", "sid-a", "/stale/should-not-leak.rs", "edit");
        stale.in_corpus = true;
        stale.target_kb = Some("kb".into());
        stale.target_artifact_id = Some("shared-target".into());
        db.session_files_replace("a-old", &[stale]).unwrap();
        let mut live_a = session_file("a-new", "sid-a", "/live/a-live.rs", "edit");
        live_a.in_corpus = true;
        live_a.target_kb = Some("kb".into());
        live_a.target_artifact_id = Some("shared-target".into());
        db.session_files_replace("a-new", &[live_a]).unwrap();
        let mut live_b = session_file("b-only", "sid-b", "/live/b-live.rs", "edit");
        live_b.in_corpus = true;
        live_b.target_kb = Some("kb".into());
        live_b.target_artifact_id = Some("shared-target".into());
        db.session_files_replace("b-only", &[live_b]).unwrap();

        let hits = db
            .session_files_for_artifact("kb", "shared-target")
            .unwrap();
        let paths: std::collections::BTreeSet<&str> =
            hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(
            hits.len(),
            2,
            "sid-a's own-newest edge must NOT be dropped just because sid-b \
             happens to be globally newest; got {paths:?}"
        );
        assert!(paths.contains("/live/a-live.rs"));
        assert!(paths.contains("/live/b-live.rs"));
        assert!(!paths.contains("/stale/should-not-leak.rs"));
    }

    #[test]
    fn sessions_delete_also_drops_session_files() {
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.session_files_replace(
            "art-1",
            &[session_file("art-1", "sid-a", "/p/a.rs", "read")],
        )
        .unwrap();
        assert_eq!(db.sessions_delete("art-1").unwrap(), 1);
        assert!(db.session_files_for_session("sid-a").unwrap().is_empty());
    }

    #[test]
    fn session_files_for_basename_matches_and_uses_index() {
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.session_files_replace(
            "art-1",
            &[
                session_file("art-1", "sid-a", "/p/a.rs", "read"),
                session_file("art-1", "sid-a", "/other/a.rs", "edit"),
                session_file("art-1", "sid-a", "/p/b.rs", "write"),
            ],
        )
        .unwrap();
        // basename join is path-agnostic: both a.rs rows match, b.rs does not.
        let hits = db.session_files_for_basename("a.rs").unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.basename == "a.rs"));
        // The V0021 index must serve the equality lookup (SEARCH, not SCAN).
        let plan: String = db
            .conn
            .query_row(
                "EXPLAIN QUERY PLAN
                 SELECT artifact_id_session FROM session_files WHERE basename = ?1",
                params!["a.rs"],
                |r| r.get::<_, String>(3),
            )
            .unwrap();
        assert!(
            plan.contains("USING INDEX idx_session_files_basename"),
            "expected basename index seek, got: {plan}"
        );
    }

    /// Regression for the same pre-existing invariant #11 self-correlation
    /// bug as `session_files_for_artifact_scopes_each_session_to_its_own_newest_capture`
    /// (see that test's doc comment for the mechanism), applied to the
    /// basename reverse lookup. Two DIFFERENT sessions each edited a file
    /// with the same basename: `sid-b`'s single capture is the GLOBAL-newest
    /// row in the whole `sessions` table; `sid-a` has an older STALE capture
    /// (a suspicious path so a leak is unmistakable) plus its own
    /// true-newest capture, which is NOT the global newest.
    #[test]
    fn session_files_for_basename_scopes_each_session_to_its_own_newest_capture() {
        let mut db = db();
        db.sessions_upsert(&session_row("a-old", "sid-a", 1_700_000_100))
            .unwrap();
        db.sessions_upsert(&session_row("a-new", "sid-a", 1_700_000_500))
            .unwrap();
        // sid-b's ONLY capture — also the GLOBAL max `started_at` in the table.
        db.sessions_upsert(&session_row("b-only", "sid-b", 1_700_000_900))
            .unwrap();
        db.session_files_replace(
            "a-old",
            &[session_file(
                "a-old",
                "sid-a",
                "/stale/should-not-leak/shared.rs",
                "edit",
            )],
        )
        .unwrap();
        db.session_files_replace(
            "a-new",
            &[session_file("a-new", "sid-a", "/live/a/shared.rs", "edit")],
        )
        .unwrap();
        db.session_files_replace(
            "b-only",
            &[session_file("b-only", "sid-b", "/live/b/shared.rs", "edit")],
        )
        .unwrap();

        let hits = db.session_files_for_basename("shared.rs").unwrap();
        let paths: std::collections::BTreeSet<&str> =
            hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(
            hits.len(),
            2,
            "sid-a's own-newest edge must NOT be dropped just because sid-b \
             happens to be globally newest; got {paths:?}"
        );
        assert!(paths.contains("/live/a/shared.rs"));
        assert!(paths.contains("/live/b/shared.rs"));
        assert!(!paths.contains("/stale/should-not-leak/shared.rs"));
    }

    #[test]
    fn sessions_upsert_then_list_round_trips() {
        let mut db = db();
        let r = session_row("art-1", "sid-a", 1_700_000_000);
        db.sessions_upsert(&r).unwrap();
        let list = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], r);
    }

    #[test]
    fn sessions_upsert_is_idempotent_and_replaces_metadata() {
        let mut db = db();
        let mut r = session_row("art-1", "sid-a", 1_700_000_000);
        db.sessions_upsert(&r).unwrap();
        // Re-index bumps message_count + prompt preview; same artifact_id.
        r.message_count = 99;
        r.first_user_prompt = Some("rewritten".into());
        db.sessions_upsert(&r).unwrap();
        let list = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].message_count, 99);
        assert_eq!(list[0].first_user_prompt.as_deref(), Some("rewritten"));
    }

    #[test]
    fn sessions_delete_removes_row_and_is_idempotent() {
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        assert_eq!(db.sessions_delete("art-1").unwrap(), 1);
        assert!(db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap()
            .is_empty());
        assert_eq!(db.sessions_delete("art-1").unwrap(), 0);
    }

    /// PF-R1 (V0040) — raw `is_newest` read, bypassing every read-side
    /// collapse so these tests exercise the MATERIALIZED flag itself, not a
    /// query that would still pass if maintenance silently no-opped.
    fn is_newest(db: &Db, artifact_id: &str) -> bool {
        db.conn
            .query_row(
                "SELECT is_newest FROM sessions WHERE artifact_id = ?1",
                params![artifact_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
            != 0
    }

    // invariant:11 PF-R1-is-newest
    #[test]
    fn sessions_upsert_maintains_is_newest_across_multi_capture() {
        let mut db = db();
        // Three captures of ONE session, arriving OUT OF ORDER — invariant
        // #11 is explicit that nothing guarantees captures land in
        // started_at order, so maintenance must re-derive the winner by the
        // tie-break every time, not just trust write order.
        db.sessions_upsert(&session_row("cap-mid", "s-dup", 1_700_000_200))
            .unwrap();
        assert!(is_newest(&db, "cap-mid"), "the only capture so far");
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        assert!(
            is_newest(&db, "cap-mid"),
            "an OLDER capture arriving later must not steal the flag"
        );
        assert!(!is_newest(&db, "cap-old"));
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        assert!(
            is_newest(&db, "cap-new"),
            "the truly-newest capture wins regardless of arrival order"
        );
        assert!(!is_newest(&db, "cap-mid"));
        assert!(!is_newest(&db, "cap-old"));
        // The materialized flag agrees with what a read collapses to.
        assert_eq!(
            db.sessions_get("s-dup").unwrap().unwrap().artifact_id,
            "cap-new"
        );
        let list = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(
            list.len(),
            1,
            "3 captures collapse to 1 session in the list"
        );
        assert_eq!(list[0].artifact_id, "cap-new");
    }

    // invariant:11 PF-R1-is-newest
    #[test]
    fn sessions_upsert_reindex_repair_promotes_the_old_groups_remaining_row() {
        // A reindex can REPAIR an existing artifact_id's session_id (the
        // truncated-meta bug's fix path, invariant #11). Two captures start
        // in the SAME (truncated) group — "cap-new" is its flagged newest —
        // then a reindex repairs ONLY "cap-new"'s session_id to the full
        // id, leaving "cap-old" as the truncated group's sole remaining
        // member. That group must be RE-DERIVED, promoting "cap-old", or it
        // would be left with no flagged row at all despite still being a
        // live, readable session.
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "sid-truncated", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "sid-truncated", 1_700_000_500))
            .unwrap();
        assert!(is_newest(&db, "cap-new"));
        assert!(!is_newest(&db, "cap-old"));
        // Re-index recovers the FULL session id for "cap-new" only.
        db.sessions_upsert(&session_row(
            "cap-new",
            "sid-full-uuid-recovered",
            1_700_000_500,
        ))
        .unwrap();
        assert!(
            is_newest(&db, "cap-new"),
            "still its (new) group's only member"
        );
        assert!(
            is_newest(&db, "cap-old"),
            "the truncated group's remaining row must be promoted, not left flagless"
        );
        assert_eq!(
            db.sessions_get("sid-truncated")
                .unwrap()
                .unwrap()
                .artifact_id,
            "cap-old"
        );
        assert_eq!(
            db.sessions_get("sid-full-uuid-recovered")
                .unwrap()
                .unwrap()
                .artifact_id,
            "cap-new"
        );
    }

    // invariant:11 PF-R1-is-newest
    #[test]
    fn sessions_delete_of_newest_promotes_next_newest() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        assert!(is_newest(&db, "cap-new"));
        db.sessions_delete("cap-new").unwrap();
        assert!(
            is_newest(&db, "cap-old"),
            "deleting the flagged newest promotes the next-newest"
        );
        assert_eq!(
            db.sessions_get("s-dup").unwrap().unwrap().artifact_id,
            "cap-old"
        );
        // Deleting the last remaining capture empties the group cleanly —
        // no panic, no orphan flag left behind.
        db.sessions_delete("cap-old").unwrap();
        assert!(db.sessions_get("s-dup").unwrap().is_none());
    }

    // invariant:11 PF-R1-is-newest
    #[test]
    fn sessions_delete_of_a_stale_capture_leaves_the_newest_flag_untouched() {
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        db.sessions_delete("cap-old").unwrap();
        assert!(
            is_newest(&db, "cap-new"),
            "the live capture's flag survives an unrelated stale-capture delete"
        );
    }

    // invariant:11 PF-R1-is-newest
    #[test]
    fn cascade_delete_doc_of_newest_capture_promotes_next_newest() {
        // The `sessions` step of `cascade_delete_doc`'s `CASCADE_STEPS` loop
        // is a SEPARATE code path from `sessions_delete` (the indexer's
        // unlink cascade, invariant #2's per-artifact delete) — it needs its
        // own maintenance hook, tested independently here.
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        let out = db
            .cascade_delete_doc("cap-new", crate::cascade::CascadeMode::Full)
            .unwrap();
        assert_eq!(out.sessions_removed, 1);
        assert!(
            is_newest(&db, "cap-old"),
            "cascade_delete_doc's sessions step also promotes the next-newest"
        );
        assert_eq!(
            db.sessions_get("s-dup").unwrap().unwrap().artifact_id,
            "cap-old"
        );
    }

    // invariant:11 PF-R1-is-newest invariant:2 relocate-never-reindexes
    #[test]
    fn cascade_relocate_doc_preserves_is_newest_flag() {
        // `cascade_relocate_doc` only ever rekeys `artifact_id` on the
        // `sessions` row (plus `source_relative`) — `is_newest`/`session_id`
        // must ride along untouched, never re-derived by the relocate tx.
        let mut db = db();
        db.sessions_upsert(&session_row("cap-old", "s-dup", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("cap-new", "s-dup", 1_700_000_500))
            .unwrap();
        assert!(is_newest(&db, "cap-new"));
        let mid = db
            .moves_insert_intent("cap-new", "cap-relocated", "old.html", "new.html", 1_000)
            .unwrap();
        db.cascade_relocate_doc(
            "cap-new",
            "cap-relocated",
            "old.html",
            "new.html",
            mid,
            1_001,
        )
        .unwrap();
        assert!(
            is_newest(&db, "cap-relocated"),
            "the flag rides the rekeyed row"
        );
        let session_id: String = db
            .conn
            .query_row(
                "SELECT session_id FROM sessions WHERE artifact_id = ?1",
                params!["cap-relocated"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(session_id, "s-dup", "session_id also rides the row");
        assert_eq!(
            db.sessions_get("s-dup").unwrap().unwrap().artifact_id,
            "cap-relocated",
            "the collapsed read now resolves through the new id"
        );
        // The stale capture is untouched by the relocate of its sibling.
        assert!(!is_newest(&db, "cap-old"));
    }

    /// PF-R1 (V0040) — exercises the ACTUAL migration file's backfill SQL
    /// (via `include_str!`, never a hand-duplicated copy that could drift)
    /// against a hand-seeded pre-V0040 `sessions` shape, bypassing
    /// `Db::open`/refinery entirely (refinery's `embed_migrations!` bundles
    /// the whole embedded set atomically — there is no supported seam to
    /// stop the runner short of V0040 on a real `Db`). Pins the exact
    /// tie-break — `started_at DESC, artifact_id ASC` — every pre-existing
    /// read relied on before materialization.
    #[test]
    fn migration_v0040_backfill_matches_the_pre_materialization_tie_break() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                artifact_id TEXT PRIMARY KEY,
                session_id  TEXT NOT NULL,
                started_at  INTEGER NOT NULL
             );
             INSERT INTO sessions (artifact_id, session_id, started_at) VALUES
                ('cap-old', 'sid-a', 1700000000),
                ('cap-new', 'sid-a', 1700000500),
                ('cap-tie-a', 'sid-b', 1700000200),
                ('cap-tie-b', 'sid-b', 1700000200),
                ('solo', 'sid-c', 1700000300);",
        )
        .unwrap();
        conn.execute_batch(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/migrations/V0040__sessions_is_newest.sql"
        )))
        .unwrap();
        let flagged = |id: &str| -> i64 {
            conn.query_row(
                "SELECT is_newest FROM sessions WHERE artifact_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(flagged("cap-old"), 0);
        assert_eq!(flagged("cap-new"), 1, "later started_at wins");
        // sid-b: a started_at TIE breaks on artifact_id ASC —
        // "cap-tie-a" < "cap-tie-b" lexicographically.
        assert_eq!(flagged("cap-tie-a"), 1);
        assert_eq!(flagged("cap-tie-b"), 0);
        assert_eq!(
            flagged("solo"),
            1,
            "a session with one capture flags its only row"
        );
    }

    // invariant:11 recollect-R3
    #[test]
    fn sessions_get_by_artifact_ids_is_the_identity_join_not_session_id() {
        // #11 — `artifact_id` is the PK, `session_id` is a separate, possibly
        // dirty (capture-hook-truncated) column. The lookup must key on
        // `artifact_id` alone: two artifacts sharing a session_id (multi-
        // capture) each resolve to their OWN row, and an unknown id is
        // dropped rather than erroring.
        let mut db = db();
        db.sessions_upsert(&session_row("art-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("art-2", "sid-b", 1_700_000_500))
            .unwrap();
        let rows = db
            .sessions_get_by_artifact_ids(&[
                "art-2".to_string(),
                "art-1".to_string(),
                "no-such-artifact".to_string(),
            ])
            .unwrap();
        assert_eq!(rows.len(), 2);
        let by_id: std::collections::BTreeMap<&str, &str> = rows
            .iter()
            .map(|r| (r.artifact_id.as_str(), r.session_id.as_str()))
            .collect();
        assert_eq!(by_id.get("art-1"), Some(&"sid-a"));
        assert_eq!(by_id.get("art-2"), Some(&"sid-b"));
        assert!(db.sessions_get_by_artifact_ids(&[]).unwrap().is_empty());
    }

    #[test]
    fn sessions_list_sorts_newest_first_with_id_tiebreak() {
        let mut db = db();
        db.sessions_upsert(&session_row("aaa", "sa", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("bbb", "sb", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("ccc", "sc", 1_700_000_500))
            .unwrap();
        let list = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.artifact_id.as_str()).collect();
        assert_eq!(ids, vec!["ccc", "aaa", "bbb"]);
    }

    #[test]
    fn sessions_list_compound_cursor_paginates_same_second_without_loss() {
        // X1 — three sessions share one started_at; a page-1 of size 2 ends
        // mid-group. The keyset cursor (started_at, artifact_id) must carry
        // page 2 forward without dropping or repeating the boundary row.
        let mut db = db();
        let t = 1_700_000_000;
        db.sessions_upsert(&session_row("aaa", "sa", t)).unwrap();
        db.sessions_upsert(&session_row("bbb", "sb", t)).unwrap();
        db.sessions_upsert(&session_row("ccc", "sc", t)).unwrap();
        // Within one started_at the order is artifact_id ASC → aaa, bbb, ccc.
        let p1 = db
            .sessions_list(2, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        let ids1: Vec<&str> = p1.iter().map(|r| r.artifact_id.as_str()).collect();
        assert_eq!(ids1, vec!["aaa", "bbb"]);
        let last = &p1[1];
        // Page 2 via the compound cursor → exactly the tail (ccc).
        let p2 = db
            .sessions_list(
                2,
                Some(last.started_at),
                Some(last.artifact_id.clone()),
                None,
                None,
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        let ids2: Vec<&str> = p2.iter().map(|r| r.artifact_id.as_str()).collect();
        assert_eq!(
            ids2,
            vec!["ccc"],
            "compound cursor carries the same-second tail"
        );
        // The OLD strict `started_at < t` cursor would WRONGLY drop ccc
        // (it excludes every row at the boundary second) — the bug X1 fixes.
        let strict = db
            .sessions_list(
                2,
                Some(last.started_at),
                None,
                None,
                None,
                &Default::default(),
                &[],
                &[],
            )
            .unwrap();
        assert!(
            strict.is_empty(),
            "strict started_at<t drops the same-second tail (the pre-fix bug)"
        );
    }

    // invariant:11 newest-capture
    #[test]
    fn sessions_get_returns_latest_when_session_id_collides() {
        let mut db = db();
        db.sessions_upsert(&session_row("older", "sid-x", 1_700_000_000))
            .unwrap();
        db.sessions_upsert(&session_row("newer", "sid-x", 1_700_001_000))
            .unwrap();
        let row = db.sessions_get("sid-x").unwrap().unwrap();
        assert_eq!(row.artifact_id, "newer");
    }

    #[test]
    fn sessions_get_returns_none_for_unknown_session_id() {
        let db = db();
        assert!(db.sessions_get("never-existed").unwrap().is_none());
    }

    // --- Artifact snapshots (V0013, Track V) ---

    #[test]
    fn snapshot_insert_list_and_latest_hash() {
        let mut db = db();
        assert!(db.snapshot_latest_hash("art-1").unwrap().is_none());
        db.snapshot_insert("art-1", "hash-aaa", "<p>one</p>", 1_700_000_000)
            .unwrap();
        db.snapshot_insert("art-1", "hash-bbb", "<p>two</p>", 1_700_000_100)
            .unwrap();
        // latest = newest captured_at.
        assert_eq!(
            db.snapshot_latest_hash("art-1").unwrap().as_deref(),
            Some("hash-bbb")
        );
        let rows = db.snapshot_list("art-1", 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content_hash, "hash-bbb"); // newest first
        assert_eq!(rows[1].content_hash, "hash-aaa");
        // raw body fetched by id.
        assert_eq!(
            db.snapshot_raw("art-1", rows[1].id).unwrap().as_deref(),
            Some("<p>one</p>")
        );
    }

    #[test]
    fn snapshot_prune_keeps_newest_n() {
        let mut db = db();
        for i in 0..5 {
            db.snapshot_insert("art-1", &format!("h{i}"), "body", 1_700_000_000 + i)
                .unwrap();
        }
        let deleted = db.snapshot_prune("art-1", 2).unwrap();
        assert_eq!(deleted, 3);
        let rows = db.snapshot_list("art-1", 10).unwrap();
        assert_eq!(rows.len(), 2);
        // The two newest (h4, h3) survive.
        assert_eq!(rows[0].content_hash, "h4");
        assert_eq!(rows[1].content_hash, "h3");
    }

    #[test]
    fn snapshots_delete_for_artifact_is_scoped_and_idempotent() {
        let mut db = db();
        db.snapshot_insert("art-1", "h1", "a", 1_700_000_000)
            .unwrap();
        db.snapshot_insert("art-2", "h2", "b", 1_700_000_000)
            .unwrap();
        assert_eq!(db.snapshots_delete_for_artifact("art-1").unwrap(), 1);
        assert_eq!(db.snapshots_delete_for_artifact("art-1").unwrap(), 0);
        // art-2 untouched.
        assert_eq!(db.snapshot_list("art-2", 10).unwrap().len(), 1);
    }

    #[test]
    fn snapshot_raw_none_for_missing_id() {
        let db = db();
        assert!(db.snapshot_raw("art-1", 99999).unwrap().is_none());
    }

    // --- Reading lists (V0015, RL-track) ---------------------------------

    fn nle(id: &str, list: &str, artifact: &str, anchor: Option<&str>) -> NewListEntry {
        NewListEntry {
            id: id.into(),
            list_id: list.into(),
            kb: "canon".into(),
            artifact_id: artifact.into(),
            anchor_json: anchor.map(str::to_string),
            note: None,
            words: None,
            read_override: None,
        }
    }

    fn order_of(db: &Db, list: &str) -> Vec<(String, i64)> {
        db.list_entries_for_list(list)
            .unwrap()
            .into_iter()
            .map(|e| (e.id, e.position))
            .collect()
    }

    #[test]
    fn list_crud_round_trip() {
        let mut db = db();
        let row = db
            .list_create("l_aaa", "Async Rust", Some("in order"), false, 100)
            .unwrap();
        assert_eq!(row.title, "Async Rust");
        assert_eq!(row.description.as_deref(), Some("in order"));
        assert!(!row.pinned && !row.archived);
        assert_eq!((row.created_at_unix, row.updated_at_unix), (100, 100));

        db.list_create("l_bbb", "Later", None, true, 50).unwrap();
        // pinned first, then newest-touched.
        let all = db.lists_all().unwrap();
        assert_eq!(
            all.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            vec!["l_bbb", "l_aaa"]
        );

        let up = db
            .list_update(
                "l_aaa",
                Some("Async Rust, properly"),
                &Patch::Clear,
                Some(true),
                Some(true),
                200,
            )
            .unwrap()
            .unwrap();
        assert_eq!(up.title, "Async Rust, properly");
        assert!(up.description.is_none());
        assert!(up.pinned && up.archived);
        assert_eq!(up.updated_at_unix, 200);
        assert_eq!(up.created_at_unix, 100);

        // Patch::Keep preserves; missing list is Ok(None).
        let kept = db
            .list_update("l_aaa", None, &Patch::Keep, None, None, 300)
            .unwrap()
            .unwrap();
        assert_eq!(kept.title, "Async Rust, properly");
        assert!(db
            .list_update("l_nope", None, &Patch::Keep, None, None, 300)
            .unwrap()
            .is_none());

        assert!(db.list_delete("l_aaa").unwrap());
        assert!(!db.list_delete("l_aaa").unwrap());
        assert!(db.list_get("l_aaa").unwrap().is_none());
    }

    #[test]
    fn list_title_unique_nocase_conflicts() {
        let mut db = db();
        db.list_create("l_aaa", "Reading", None, false, 100)
            .unwrap();
        let err = db
            .list_create("l_bbb", "reading", None, false, 100)
            .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");

        db.list_create("l_ccc", "Other", None, false, 100).unwrap();
        let err = db
            .list_update("l_ccc", Some("READING"), &Patch::Keep, None, None, 200)
            .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        // Renaming to its own title (case change) is allowed.
        db.list_update("l_aaa", Some("READING"), &Patch::Keep, None, None, 200)
            .unwrap()
            .unwrap();
    }

    #[test]
    fn entry_append_before_after_positions() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_b", "l_aaa", "art2", None),
            &PositionSpec::Last,
            "operator",
            101,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_c", "l_aaa", "art3", None),
            &PositionSpec::Before("le_b".into()),
            "operator",
            102,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_d", "l_aaa", "art4", None),
            &PositionSpec::First,
            "operator",
            103,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_e", "l_aaa", "art5", None),
            &PositionSpec::At(2),
            "operator",
            104,
        )
        .unwrap();
        assert_eq!(
            order_of(&db, "l_aaa"),
            vec![
                ("le_d".to_string(), 0),
                ("le_a".to_string(), 1),
                ("le_e".to_string(), 2),
                ("le_c".to_string(), 3),
                ("le_b".to_string(), 4),
            ]
        );
        // Structural mutations bump the parent list.
        assert_eq!(db.list_get("l_aaa").unwrap().unwrap().updated_at_unix, 104);

        // Unknown list / unknown sibling are NotFound.
        let err = db
            .list_entry_add(
                &nle("le_x", "l_nope", "a", None),
                &PositionSpec::Last,
                "operator",
                105,
            )
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
        let err = db
            .list_entry_add(
                &nle("le_x", "l_aaa", "art9", None),
                &PositionSpec::After("le_nope".into()),
                "operator",
                105,
            )
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    #[test]
    fn entry_move_renumbers_dense() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        for (i, id) in ["le_a", "le_b", "le_c", "le_d"].iter().enumerate() {
            db.list_entry_add(
                &nle(id, "l_aaa", &format!("art{i}"), None),
                &PositionSpec::Last,
                "operator",
                100,
            )
            .unwrap();
        }
        db.list_entry_move("l_aaa", "le_d", &PositionSpec::Before("le_b".into()), 200)
            .unwrap()
            .unwrap();
        assert_eq!(
            order_of(&db, "l_aaa"),
            vec![
                ("le_a".to_string(), 0),
                ("le_d".to_string(), 1),
                ("le_b".to_string(), 2),
                ("le_c".to_string(), 3),
            ]
        );
        db.list_entry_move("l_aaa", "le_a", &PositionSpec::Last, 201)
            .unwrap()
            .unwrap();
        assert_eq!(
            order_of(&db, "l_aaa")
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            vec!["le_d", "le_b", "le_c", "le_a"]
        );
        // Entry not in this list → Ok(None), no writes.
        assert!(db
            .list_entry_move("l_aaa", "le_nope", &PositionSpec::First, 202)
            .unwrap()
            .is_none());
    }

    #[test]
    fn entry_dedupe_unique_anchor_distinguishes() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        // Same artifact, whole-artifact again → Conflict.
        let err = db
            .list_entry_add(
                &nle("le_b", "l_aaa", "art1", None),
                &PositionSpec::Last,
                "operator",
                101,
            )
            .unwrap_err();
        assert!(err.to_string().contains("already in the list"), "{err}");
        // Same artifact with a section anchor → fine.
        let sect = r#"{"kind":"section","id":"tuning","tag":null,"snippet":null}"#;
        db.list_entry_add(
            &nle("le_c", "l_aaa", "art1", Some(sect)),
            &PositionSpec::Last,
            "operator",
            102,
        )
        .unwrap();
        // Identical anchor again → Conflict.
        let err = db
            .list_entry_add(
                &nle("le_d", "l_aaa", "art1", Some(sect)),
                &PositionSpec::Last,
                "operator",
                103,
            )
            .unwrap_err();
        assert!(err.to_string().contains("already in the list"), "{err}");
        // Re-anchoring onto an existing target conflicts too.
        let err = db
            .list_entry_update(
                "le_a",
                &Patch::Keep,
                &Patch::Set((sect.to_string(), Some(40))),
                &Patch::Keep,
                "operator",
                104,
            )
            .unwrap_err();
        assert!(err.to_string().contains("already has that target"), "{err}");
        // The same target in a DIFFERENT list is fine.
        db.list_create("l_bbb", "M", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_e", "l_bbb", "art1", Some(sect)),
            &PositionSpec::Last,
            "operator",
            105,
        )
        .unwrap();
    }

    #[test]
    fn entry_update_patches_fields() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        let sect = r#"{"kind":"section","id":"tuning","tag":null,"snippet":null}"#;
        let up = db
            .list_entry_update(
                "le_a",
                &Patch::Set("read §tuning first".to_string()),
                &Patch::Set((sect.to_string(), Some(120))),
                &Patch::Set("read".to_string()),
                "operator",
                200,
            )
            .unwrap()
            .unwrap();
        assert_eq!(up.note.as_deref(), Some("read §tuning first"));
        assert_eq!(up.anchor_json.as_deref(), Some(sect));
        assert_eq!(up.words, Some(120));
        // Legacy column stays NULL; override lives in list_entry_user_state.
        assert!(up.read_override.is_none());
        assert!(!up.anchor_stale);
        assert_eq!(up.updated_at_unix, 200);
        let ovs = db
            .list_entry_user_overrides_for_list("l_aaa", "operator")
            .unwrap();
        assert_eq!(ovs.get("le_a").map(String::as_str), Some("read"));

        // Clear note + anchor + override; words reset with the anchor.
        let up = db
            .list_entry_update(
                "le_a",
                &Patch::Clear,
                &Patch::Clear,
                &Patch::Clear,
                "operator",
                300,
            )
            .unwrap()
            .unwrap();
        assert!(up.note.is_none() && up.anchor_json.is_none() && up.read_override.is_none());
        assert!(up.words.is_none());
        assert!(db
            .list_entry_user_overrides_for_list("l_aaa", "operator")
            .unwrap()
            .is_empty());
        // Missing entry → Ok(None).
        assert!(db
            .list_entry_update(
                "le_nope",
                &Patch::Keep,
                &Patch::Keep,
                &Patch::Keep,
                "operator",
                300
            )
            .unwrap()
            .is_none());
    }

    #[test]
    fn list_entries_remove_many_prunes_and_renumbers() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        for (i, id) in ["le_a", "le_b", "le_c", "le_d"].iter().enumerate() {
            db.list_entry_add(
                &nle(id, "l_aaa", &format!("art{i}"), None),
                &PositionSpec::Last,
                "operator",
                100,
            )
            .unwrap();
        }
        let removed = db
            .list_entries_remove_many(
                "l_aaa",
                &["le_b".into(), "le_d".into(), "le_nope".into()],
                200,
            )
            .unwrap();
        assert_eq!(removed.len(), 2);
        assert_eq!(
            order_of(&db, "l_aaa"),
            vec![("le_a".to_string(), 0), ("le_c".to_string(), 1)]
        );
        // Empty set is a no-op.
        assert!(db
            .list_entries_remove_many("l_aaa", &[], 201)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn entry_remove_preserves_order() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        for (i, id) in ["le_a", "le_b", "le_c"].iter().enumerate() {
            db.list_entry_add(
                &nle(id, "l_aaa", &format!("art{i}"), None),
                &PositionSpec::Last,
                "operator",
                100,
            )
            .unwrap();
        }
        let removed = db.list_entry_remove("l_aaa", "le_b", 200).unwrap().unwrap();
        assert_eq!(removed.id, "le_b");
        assert_eq!(
            order_of(&db, "l_aaa"),
            vec![("le_a".to_string(), 0), ("le_c".to_string(), 1)]
        );
        // Idempotent: gone → Ok(None). Wrong list → Ok(None).
        assert!(db
            .list_entry_remove("l_aaa", "le_b", 201)
            .unwrap()
            .is_none());
        db.list_create("l_bbb", "M", None, false, 100).unwrap();
        assert!(db
            .list_entry_remove("l_bbb", "le_a", 202)
            .unwrap()
            .is_none());
        assert!(db.list_entry_get("le_a").unwrap().is_some());
    }

    #[test]
    fn entries_for_artifact_lookup() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_create("l_bbb", "M", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        let sect = r#"{"kind":"section","id":"x","tag":null,"snippet":null}"#;
        db.list_entry_add(
            &nle("le_b", "l_bbb", "art1", Some(sect)),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_c", "l_bbb", "art2", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        let hits = db.list_entries_for_artifact("art1").unwrap();
        assert_eq!(
            hits.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["le_a", "le_b"]
        );
        assert!(db.list_entries_for_artifact("art9").unwrap().is_empty());
    }

    #[test]
    fn sync_resolution_sets_stale_and_words_without_touching_updated_at() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        let sect = r#"{"kind":"section","id":"x","tag":null,"snippet":null}"#;
        let mut e = nle("le_a", "l_aaa", "art1", Some(sect));
        e.words = Some(50);
        db.list_entry_add(&e, &PositionSpec::Last, "operator", 100)
            .unwrap();

        let n = db
            .list_entries_sync_resolution(&[ResolutionUpdate {
                entry_id: "le_a".into(),
                anchor_stale: true,
                words: Some(42),
            }])
            .unwrap();
        assert_eq!(n, 1);
        let row = db.list_entry_get("le_a").unwrap().unwrap();
        assert!(row.anchor_stale);
        assert_eq!(row.words, Some(42));
        // Machine write never bumps updated_at (entry OR list).
        assert_eq!(row.updated_at_unix, 100);
        assert_eq!(db.list_get("l_aaa").unwrap().unwrap().updated_at_unix, 100);

        // words: None keeps the last-known estimate.
        db.list_entries_sync_resolution(&[ResolutionUpdate {
            entry_id: "le_a".into(),
            anchor_stale: false,
            words: None,
        }])
        .unwrap();
        let row = db.list_entry_get("le_a").unwrap().unwrap();
        assert!(!row.anchor_stale);
        assert_eq!(row.words, Some(42));
    }

    #[test]
    fn import_replace_and_append_modes() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();

        // Replace: wipes, loads in order, preserves created_at for a
        // round-tripped id, dedupes within the batch.
        let batch = vec![
            nle("le_b", "l_aaa", "art2", None),
            nle("le_a", "l_aaa", "art1", None), // same id as pre-import row
            nle("le_dup", "l_aaa", "art2", None), // duplicate target in batch
        ];
        let n = db
            .list_import_entries("l_aaa", ImportMode::Replace, &batch, "operator", 200)
            .unwrap();
        assert_eq!(n, 2);
        let rows = db.list_entries_for_list("l_aaa").unwrap();
        assert_eq!(
            rows.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["le_b", "le_a"]
        );
        assert_eq!(rows[0].created_at_unix, 200);
        assert_eq!(
            rows[1].created_at_unix, 100,
            "round-trip id keeps created_at"
        );
        assert_eq!(
            rows.iter().map(|e| e.position).collect::<Vec<_>>(),
            vec![0, 1]
        );

        // Append: keeps existing, skips duplicate targets, appends fresh.
        let batch = vec![
            nle("le_c", "l_aaa", "art2", None), // duplicate target → skipped
            nle("le_d", "l_aaa", "art3", None),
        ];
        let n = db
            .list_import_entries("l_aaa", ImportMode::Append, &batch, "operator", 300)
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            order_of(&db, "l_aaa")
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            vec!["le_b", "le_a", "le_d"]
        );
        // Unknown list → NotFound.
        let err = db
            .list_import_entries("l_nope", ImportMode::Replace, &[], "operator", 400)
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    #[test]
    fn import_remints_ids_that_live_in_another_list() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_create("l_bbb", "M", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        // Importing l_aaa's exported entries (same ids) into l_bbb must
        // not trip the table-wide PK — it remints.
        let n = db
            .list_import_entries(
                "l_bbb",
                ImportMode::Replace,
                &[nle("le_a", "l_bbb", "art1", None)],
                "operator",
                200,
            )
            .unwrap();
        assert_eq!(n, 1);
        let rows = db.list_entries_for_list("l_bbb").unwrap();
        assert_eq!(rows.len(), 1);
        assert_ne!(rows[0].id, "le_a", "cross-list import remints the id");
        assert!(rows[0].id.starts_with("le_"));
        // The original is untouched.
        assert_eq!(db.list_entry_get("le_a").unwrap().unwrap().list_id, "l_aaa");
    }

    #[test]
    fn list_delete_cascades_entries() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        assert!(db.list_delete("l_aaa").unwrap());
        assert!(db.list_entry_get("le_a").unwrap().is_none());
        assert!(db.list_entries_all().unwrap().is_empty());
    }

    #[test]
    fn bookmarks_table_is_gone() {
        // V0016 dropped the v0.13 table; a fresh DB must not recreate it.
        let db = db();
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='bookmarks'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn purge_kb_data_leaves_lists() {
        let mut db = db();
        db.list_create("l_aaa", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_a", "l_aaa", "art1", None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        db.purge_kb_data().unwrap();
        // Lists are user-curated state — they survive the transient purge.
        assert!(db.list_get("l_aaa").unwrap().is_some());
        assert!(db.list_entry_get("le_a").unwrap().is_some());
    }

    // --- R2 delete cascade + orphan sweep -------------------------------

    /// Seed exactly one artifact-referencing row into every table the Full
    /// cascade touches (edges in BOTH directions), so a cascade can be asserted
    /// to leave nothing behind.
    fn seed_all_cascade_tables(db: &mut Db, id: &str) {
        db.record_edges(id, &[link("other_dst")]).unwrap(); // src = id
        db.record_edges("other_src", &[link(id)]).unwrap(); // dst = id
        db.corkboard_add(id, 100).unwrap();
        db.pinned_memory_add(id, 100).unwrap();
        db.memory_links_replace(id, &["kbx".to_string()], true, 100)
            .unwrap();
        db.memory_links_seeded_mark(id, 100).unwrap();
        db.memory_verdict_set(&verdict(id, "", MemoryVerdictKind::Wrong, None))
            .unwrap();
        db.snapshot_insert(id, "deadbeef0001", "raw", 100).unwrap();
        db.sessions_upsert(&SessionRow {
            artifact_id: id.into(),
            session_id: "sid-1".into(),
            started_at: 100,
            ended_at: 200,
            message_count: 3,
            first_user_prompt: Some("hi".into()),
            source_relative: "s.html".into(),
            title: None,
            cwd: None,
            git_branch: None,
            files_read_count: 0,
            files_edited_count: 0,
            token_total: 0,
            tool_calls: 0,
            model: None,
            error_count: 0,
            subagent_count: 0,
            subagent_tokens: 0,
            subagent_tool_calls: 0,
            subagent_files_edited: 0,
            subagent_launched_unstatted: 0,
            project_key: None,
            repo_root: None,
            harness: "claude".into(),
            cc_version: None,
            last_assistant_text: None,
            all_cwds: None,
            commit_count: 0,
            user_turns: 0,
            active_secs: 0,
            substance: None,
            segment_of: None,
            segment_idx: None,
            evidence_json: None,
            ..Default::default()
        })
        .unwrap();
        db.session_files_replace(
            id,
            &[SessionFileRow {
                artifact_id_session: id.into(),
                session_id: "sid-1".into(),
                path: "/p/a.rs".into(),
                basename: "a.rs".into(),
                action: "read".into(),
                in_corpus: false,
                target_kb: None,
                target_artifact_id: None,
                via_subagent: false,
            }],
        )
        .unwrap();
        db.session_decisions_replace(
            id,
            &[SessionDecisionRow {
                artifact_id_session: id.into(),
                session_id: "sid-1".into(),
                seq: 0,
                kind: "question".into(),
                prompt: "q".into(),
                answer: Some("a".into()),
            }],
        )
        .unwrap();
        db.session_commits_replace(
            id,
            &[SessionCommitRow {
                artifact_id_session: id.into(),
                session_id: "sid-1".into(),
                seq: 0,
                kind: "commit".into(),
                sha: Some("abc123".into()),
                subject: Some("s".into()),
                ..Default::default()
            }],
        )
        .unwrap();
        db.session_research_replace(
            id,
            &[SessionResearchRow {
                artifact_id_session: id.into(),
                session_id: "sid-1".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "q".into(),
            }],
        )
        .unwrap();
        // The capture's recall ledger (O3) — keyed on this capture's own
        // `artifact_id`, so it must die with the capture in both modes.
        db.memory_recalls_replace(
            id,
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-1",
                "t-1",
                Some(100),
                id,
            )],
        )
        .unwrap();
        let visit = db.history_record_open(id, 100, None, "operator").unwrap();
        db.reading_upsert_sections(visit.id, id, &[dwell("s1", 0, 10, 1_000, 1)], 100)
            .unwrap();
        db.reading_mark(id, "operator", Some(ReadMark::Read), 100)
            .unwrap();
        db.list_create("l_1", "R2 List", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_1", "l_1", id, None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
    }

    fn count_where(db: &Db, table: &str, col: &str, id: &str) -> i64 {
        db.conn
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE {col} = ?1"),
                params![id],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Sum of every artifact-referencing row across the Full cascade tables.
    fn total_cascade_rows_for(db: &Db, id: &str) -> i64 {
        count_where(db, "edges", "src_artifact", id)
            + count_where(db, "edges", "dst_artifact", id)
            + count_where(db, "corkboard", "artifact_id", id)
            + count_where(db, "pinned_memories", "artifact_id", id)
            + count_where(db, "memory_links", "artifact_id", id)
            + count_where(db, "memory_links_seeded", "artifact_id", id)
            + count_where(db, "artifact_snapshots", "artifact_id", id)
            + count_where(db, "sessions", "artifact_id", id)
            + count_where(db, "session_files", "artifact_id_session", id)
            + count_where(db, "session_decisions", "artifact_id_session", id)
            + count_where(db, "session_commits", "artifact_id_session", id)
            + count_where(db, "session_research", "artifact_id_session", id)
            + count_where(db, "memory_recalls", "artifact_id", id)
            + count_where(db, "reading_sections", "artifact_id", id)
            + count_where(db, "history", "artifact_id", id)
            + count_where(db, "reading_places", "artifact_id", id)
            + count_where(db, "memory_verdicts", "artifact_id", id)
    }

    fn verdict(
        id: &str,
        project: &str,
        verdict: MemoryVerdictKind,
        note: Option<&str>,
    ) -> MemoryVerdictRow {
        MemoryVerdictRow {
            artifact_id: id.into(),
            project: project.into(),
            verdict,
            note: note.map(str::to_string),
            by_name: "operator".into(),
            at: 100,
        }
    }

    #[test]
    fn verdicts_of_one_memory_are_kept_and_taken_back_one_by_one() {
        use MemoryVerdictKind::{NotHere, Useful, Wrong};
        let mut db = db();
        let id = "aaaaaaaaaaaa";
        for row in [
            verdict(id, "", Useful, None),
            verdict(id, "", Wrong, Some("it is 25 now")),
            verdict(id, "alpha", NotHere, None),
            verdict(id, "beta", NotHere, None),
        ] {
            assert!(db.memory_verdict_set(&row).unwrap());
        }
        assert_eq!(db.memory_verdicts_all().unwrap().len(), 4);

        // The same press again: no second row, the old time, the words stay.
        let mut again = verdict(id, "", Wrong, None);
        again.at = 900;
        assert!(!db.memory_verdict_set(&again).unwrap());
        let rows = db.memory_verdicts_all().unwrap();
        let wrong = rows.iter().find(|r| r.verdict == Wrong).unwrap();
        assert_eq!(
            (wrong.at, wrong.note.as_deref()),
            (100, Some("it is 25 now"))
        );
        assert_eq!(rows.len(), 4);
        assert!(db
            .memory_verdict_set(&verdict(id, "", Wrong, Some("")))
            .unwrap());
        let rows = db.memory_verdicts_all().unwrap();
        assert!(rows.iter().all(|r| r.note.is_none()), "{rows:?}");

        // Taken back in one project, it stands in the other.
        assert!(db.memory_verdict_remove(id, "alpha", NotHere).unwrap());
        assert!(!db.memory_verdict_remove(id, "alpha", NotHere).unwrap());
        let left: Vec<_> = db
            .memory_verdicts_all()
            .unwrap()
            .into_iter()
            .map(|r| (r.project, r.verdict))
            .collect();
        assert_eq!(
            left,
            [
                (String::new(), Useful),
                (String::new(), Wrong),
                ("beta".to_string(), NotHere),
            ]
        );
    }

    #[test]
    fn not_here_needs_a_project_and_the_others_take_none() {
        use MemoryVerdictKind::{NotHere, Useful, Wrong};
        let mut db = db();
        for (project, kind) in [("", NotHere), ("alpha", Wrong), ("alpha", Useful)] {
            let row = verdict("aaaaaaaaaaaa", project, kind, None);
            assert!(db.memory_verdict_set(&row).is_err(), "{project} {kind:?}");
        }
        assert!(db.memory_verdicts_all().unwrap().is_empty());
    }

    #[test]
    fn a_moved_memory_keeps_its_verdicts() {
        use MemoryVerdictKind::{NotHere, Wrong};
        let mut db = db();
        let (old, new) = ("aaaaaaaaaaaa", "bbbbbbbbbbbb");
        db.memory_verdict_set(&verdict(old, "", Wrong, Some("why")))
            .unwrap();
        db.memory_verdict_set(&verdict(old, "alpha", NotHere, None))
            .unwrap();
        // Both ids said the same: the one at the destination stays.
        db.memory_verdict_set(&verdict(new, "alpha", NotHere, None))
            .unwrap();
        let mid = db
            .moves_insert_intent(old, new, "old.html", "new.html", 1000)
            .unwrap();
        db.cascade_relocate_doc(old, new, "old.html", "new.html", mid, 1001)
            .unwrap();
        let rows = db.memory_verdicts_all().unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().all(|r| r.artifact_id == new), "{rows:?}");
    }

    #[test]
    fn cascade_full_removes_every_seeded_table() {
        let mut db = db();
        let id = "aaaaaaaaaaaa";
        seed_all_cascade_tables(&mut db, id);
        assert!(total_cascade_rows_for(&db, id) >= 16, "seed sanity");
        let out = db
            .cascade_delete_doc(id, crate::cascade::CascadeMode::Full)
            .unwrap();
        assert_eq!(
            total_cascade_rows_for(&db, id),
            0,
            "Full cascade removes a row from every cascaded table",
        );
        assert_eq!(out.sessions_removed, 1);
        // The list entry SURVIVES a Full delete — it renders as a tombstone
        // (invariant: artifact deletion never prunes list entries). The list
        // header survives too.
        assert_eq!(
            count_where(&db, "list_entries", "artifact_id", id),
            1,
            "list entry persists as a tombstone after Full delete",
        );
        assert!(db.list_get("l_1").unwrap().is_some());
    }

    #[test]
    fn cascade_keep_user_data_preserves_history_and_reading() {
        let mut db = db();
        let id = "bbbbbbbbbbbb";
        seed_all_cascade_tables(&mut db, id);
        db.cascade_delete_doc(id, crate::cascade::CascadeMode::KeepUserData)
            .unwrap();
        // Kept — the reading history, section dwell and the person's place.
        assert_eq!(count_where(&db, "history", "artifact_id", id), 1);
        assert_eq!(count_where(&db, "reading_places", "artifact_id", id), 1);
        assert_eq!(count_where(&db, "reading_sections", "artifact_id", id), 1);
        assert_eq!(count_where(&db, "memory_verdicts", "artifact_id", id), 1);
        // Everything else still goes, both edge directions included.
        assert_eq!(count_where(&db, "edges", "src_artifact", id), 0);
        assert_eq!(count_where(&db, "edges", "dst_artifact", id), 0);
        assert_eq!(count_where(&db, "corkboard", "artifact_id", id), 0);
        assert_eq!(count_where(&db, "sessions", "artifact_id", id), 0);
        // The list entry persists in BOTH modes — it is a tombstone, not data
        // the cascade owns.
        assert_eq!(count_where(&db, "list_entries", "artifact_id", id), 1);
    }

    #[test]
    fn cascade_cleanup_tables_are_pinned() {
        use crate::cascade::CascadeMode;
        // Golden: the exact set the transaction touches per mode. Adding an
        // artifact-referencing table to `CASCADE_STEPS` changes this output and
        // forces a conscious update here.
        assert_eq!(
            cascade_cleanup_tables(CascadeMode::Full),
            vec![
                "edges",
                "corkboard",
                "doc_first_seen",
                "doc_embedding_model",
                "index_follow_ups",
                "pinned_memories",
                "memory_links",
                "memory_links_seeded",
                "artifact_snapshots",
                // DCB W1.A — deliberate addition (invariant #2's lifecycle
                // registry pin); derived rows, so KeepUserData drops them too.
                "code_refs",
                "code_refs_docs",
                // CT-F1 — deliberate addition (same invariant #2 lifecycle
                // pin): derived from the capture's own commit trailers.
                "memory_commits",
                // O3 — deliberate addition (same invariant #2 lifecycle pin):
                // the capture's recall ledger, derived at index time from the
                // transcript's MemoryInjection items, so KeepUserData drops it
                // too. Its absence is what let a relocate silently strand a
                // session's whole ledger behind a dead artifact id.
                "memory_recalls",
                "sessions",
                "session_files",
                "session_decisions",
                "session_commits",
                "session_research",
                "reading_sections",
                "history",
                "reading_places",
                // The owner's word on a memory, kept by KeepUserData.
                "memory_verdicts",
            ]
        );
        assert_eq!(
            cascade_cleanup_tables(CascadeMode::KeepUserData),
            vec![
                "edges",
                "corkboard",
                "doc_first_seen",
                "doc_embedding_model",
                "index_follow_ups",
                "pinned_memories",
                "memory_links",
                "memory_links_seeded",
                "artifact_snapshots",
                "code_refs",
                "code_refs_docs",
                "memory_commits",
                "memory_recalls",
                "sessions",
                "session_files",
                "session_decisions",
                "session_commits",
                "session_research",
            ]
        );
        assert_eq!(
            sweep_cleanup_tables(),
            vec![
                "edges",
                "corkboard",
                "pinned_memories",
                "reading_sections",
                "history",
                "reading_places",
                "memory_verdicts",
                "doc_embedding_model",
                "index_follow_ups",
                // DCB W1.A — appended, matching SWEEP_TABLES' own order.
                "code_refs",
                "code_refs_docs",
                // CT-F1 — same class (derived rows), swept on the CAPTURE's
                // artifact_id only; `memory_id` is never a sweep key.
                "memory_commits",
                // O3 — same class (derived from a capture that may be gone),
                // swept on the CAPTURE's artifact_id only, and the `served-%`
                // live-serve rows are excluded by the registry's predicate.
                "memory_recalls",
            ]
        );
    }

    /// CT-F5 — `slo_snapshots` is deliberately ABSENT from all three
    /// artifact-id lifecycle registries, and this test exists so nobody
    /// "fixes" that.
    ///
    /// The rule (invariant #2) is that an ARTIFACT-ID-KEYED side table must be
    /// registered in `CASCADE_STEPS` + `SWEEP_TABLES` + the
    /// `cascade_relocate_doc` rekey tx, because none of them fires on an
    /// omission and relocate never re-indexes. `slo_snapshots` has no
    /// `artifact_id` and no artifact-derived key at all: a row is a
    /// WHOLE-CORPUS reading at a wall-clock instant. Deleting, moving or
    /// reindexing a document must NOT rewrite or reclaim a past reading —
    /// that would falsify the very history an append-only log exists to keep.
    /// So the absence IS the correct registration.
    // invariant:2 slo_snapshots is kb-keyed, not artifact-id-keyed
    #[test]
    fn slo_snapshots_is_deliberately_outside_the_artifact_id_lifecycle() {
        use crate::cascade::CascadeMode;
        for mode in [CascadeMode::Full, CascadeMode::KeepUserData] {
            assert!(
                !cascade_cleanup_tables(mode).contains(&"slo_snapshots"),
                "deleting a doc must never rewrite a past corpus-wide reading"
            );
        }
        assert!(
            !sweep_cleanup_tables().contains(&"slo_snapshots"),
            "an SLO reading is not an orphan just because no doc points at it"
        );
        // And the reading really does survive a cascade delete.
        let mut db = db();
        let r = crate::slo::build(
            "k",
            &crate::slo::SloInputs::default(),
            &crate::slo::SloTargets::default(),
            1_000,
        );
        db.slo_snapshot_append(1_000, &r.indicators).unwrap();
        db.cascade_delete_doc("aaaaaaaaaaaa", CascadeMode::Full)
            .unwrap();
        assert_eq!(
            db.slo_snapshots_list(100).unwrap().len(),
            crate::slo::SloKey::ALL.len(),
            "the log outlives every document it ever measured"
        );
    }

    // --- Code refs (DCB W1.A) ---------------------------------------------

    fn cr_header(id: &str, hash: &str, extracted_at: i64) -> CodeRefHeaderRow {
        CodeRefHeaderRow {
            artifact_id: id.to_string(),
            doc_hash: hash.to_string(),
            extracted_at,
            code_rev: Some("starchart@abc12def3".to_string()),
            ref_count: 1,
            group_count: 0,
            ungrouped_count: 1,
            truncated: false,
        }
    }

    fn cr_row(ordinal: u32, kind: &str, raw: &str) -> CodeRefRow {
        CodeRefRow {
            ordinal,
            kind: kind.to_string(),
            raw_text: raw.to_string(),
            path_hint: Some(raw.to_string()),
            line_start: None,
            line_end: None,
            line_spans: None,
            symbol_container: None,
            symbol_member: None,
            context: String::new(),
            context_tokens: String::new(),
            group_key: None,
            group_label: None,
            group_anchor: None,
            declared: false,
        }
    }

    #[test]
    fn record_code_refs_is_idempotent() {
        let mut db = db();
        let h = cr_header("aaaaaaaaaaaa", "hash1", 1_000);
        let rows = [cr_row(0, "path", "a.rb")];
        assert!(db.record_code_refs(&h, &rows).unwrap());
        // Byte-identical extraction, a LATER clock: nothing is written and
        // the stored `extracted_at` stays pinned to the first write (R4).
        let later = CodeRefHeaderRow {
            extracted_at: 9_999,
            ..h.clone()
        };
        assert!(!db.record_code_refs(&later, &rows).unwrap());
        let stored = db.code_refs_of("aaaaaaaaaaaa").unwrap().unwrap();
        assert_eq!(stored.header.extracted_at, 1_000);
    }

    #[test]
    fn record_code_refs_detects_change() {
        let mut db = db();
        let h = cr_header("aaaaaaaaaaaa", "hash1", 1_000);
        let rows = [cr_row(0, "path", "a.rb")];
        assert!(db.record_code_refs(&h, &rows).unwrap());
        // extracted_at ALONE is deliberately excluded from the comparison.
        assert!(!db
            .record_code_refs(
                &CodeRefHeaderRow {
                    extracted_at: 2_000,
                    ..h.clone()
                },
                &rows
            )
            .unwrap());
        // A changed doc_hash is a change.
        let h2 = CodeRefHeaderRow {
            doc_hash: "hash2".into(),
            extracted_at: 2_000,
            ..h.clone()
        };
        assert!(db.record_code_refs(&h2, &rows).unwrap());
        assert_eq!(
            db.code_refs_of("aaaaaaaaaaaa")
                .unwrap()
                .unwrap()
                .header
                .extracted_at,
            2_000
        );
        // So is a changed ref vector.
        assert!(db
            .record_code_refs(&h2, &[cr_row(0, "path", "b.rb")])
            .unwrap());
    }

    // --- CT-F5 corpus-health SLOs ---------------------------------------

    #[test]
    fn code_ref_shape_counts_splits_path_shapes_from_the_rest() {
        let mut db = db();
        // Four path-shaped kinds + four that name no local-tree path.
        let rows = vec![
            cr_row(0, "path", "a.rb"),
            cr_row(1, "path_line", "b.rb"),
            cr_row(2, "path_range", "c.rb"),
            cr_row(3, "path_list", "d.rb"),
            cr_row(4, "symbol_method", "Foo#bar"),
            cr_row(5, "symbol_const", "Foo::Bar"),
            cr_row(6, "issue", "o/r"),
            cr_row(7, "external", "gem-1.0/lib/a.rb"),
        ];
        let mut h = cr_header("aaaaaaaaaaaa", "hash1", 1_000);
        h.ref_count = rows.len() as u32;
        db.record_code_refs(&h, &rows).unwrap();
        assert_eq!(db.code_ref_shape_counts().unwrap(), (8, 4));
    }

    #[test]
    fn code_ref_shape_counts_are_zero_on_an_empty_table() {
        // The caller turns (0, 0) into an `unknown` indicator, never 0%.
        assert_eq!(db().code_ref_shape_counts().unwrap(), (0, 0));
    }

    #[test]
    fn sessions_newest_started_at_is_none_on_an_empty_table() {
        assert_eq!(db().sessions_newest_started_at().unwrap(), None);
    }

    #[test]
    fn sessions_newest_started_at_is_the_max() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s1", 1_000)).unwrap();
        db.sessions_upsert(&session_row("a2", "s2", 5_000)).unwrap();
        db.sessions_upsert(&session_row("a3", "s3", 3_000)).unwrap();
        assert_eq!(db.sessions_newest_started_at().unwrap(), Some(5_000));
    }

    #[test]
    fn session_ids_present_answers_membership_only() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s1", 1_000)).unwrap();
        // Multi-capture (invariant #11): two rows, one id — presence is
        // still one answer, never a duplicate.
        db.sessions_upsert(&session_row("a2", "s1", 2_000)).unwrap();
        let mut got = db
            .session_ids_present(&["s1".into(), "s-missing".into()])
            .unwrap();
        got.sort();
        assert_eq!(got, vec!["s1".to_string()]);
        assert!(db.session_ids_present(&[]).unwrap().is_empty());
    }

    #[test]
    fn recall_census_starts_null_and_reads_as_no_censused_captures() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s1", 1_000)).unwrap();
        // A capture with no census must NOT contribute a zero — the caller
        // needs (0,0,0,0) here so the indicator reads `unknown`.
        assert_eq!(
            db.sessions_recall_census_totals().unwrap(),
            (0, 0, 0, 0),
            "a NULL census is not a measured zero"
        );
    }

    #[test]
    fn recall_census_round_trips_and_sums() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s1", 1_000)).unwrap();
        db.sessions_upsert(&session_row("a2", "s2", 2_000)).unwrap();
        assert_eq!(db.sessions_set_recall_census("a1", 10, 2, 1).unwrap(), 1);
        assert_eq!(db.sessions_set_recall_census("a2", 5, 0, 0).unwrap(), 1);
        assert_eq!(db.sessions_recall_census_totals().unwrap(), (15, 2, 1, 2));
    }

    /// Invariant #11's multi-capture trap: one session captured twice must
    /// count ONCE, or a chatty session's injections weight the corpus-wide
    /// rate N times over.
    #[test]
    fn recall_census_totals_scope_to_the_newest_capture_per_session() {
        let mut db = db();
        db.sessions_upsert(&session_row("old", "s1", 1_000))
            .unwrap();
        db.sessions_upsert(&session_row("new", "s1", 9_000))
            .unwrap();
        db.sessions_set_recall_census("old", 3, 0, 3).unwrap();
        db.sessions_set_recall_census("new", 8, 1, 1).unwrap();
        assert_eq!(
            db.sessions_recall_census_totals().unwrap(),
            (8, 1, 1, 1),
            "only the newest capture of s1 may contribute"
        );
    }

    /// The designed no-op: no `sessions` row (its capture hook failed) means
    /// the UPDATE matches nothing and the census stays absent.
    #[test]
    fn setting_a_census_for_an_uncaptured_artifact_is_a_silent_no_op() {
        let mut db = db();
        assert_eq!(db.sessions_set_recall_census("ghost", 1, 1, 1).unwrap(), 0);
        assert_eq!(db.sessions_recall_census_totals().unwrap(), (0, 0, 0, 0));
    }

    /// `sessions_upsert` must never clobber the census back to NULL — the
    /// census columns are deliberately absent from its ON CONFLICT SET list,
    /// and a re-capture of the same artifact is the common case.
    #[test]
    fn a_recapture_upsert_does_not_clobber_the_census() {
        let mut db = db();
        db.sessions_upsert(&session_row("a1", "s1", 1_000)).unwrap();
        db.sessions_set_recall_census("a1", 7, 3, 2).unwrap();
        db.sessions_upsert(&session_row("a1", "s1", 1_500)).unwrap();
        assert_eq!(db.sessions_recall_census_totals().unwrap(), (7, 3, 2, 1));
    }

    #[test]
    fn slo_snapshots_append_only_and_read_newest_first() {
        use crate::slo::{SloInputs, SloTargets};
        let mut db = db();
        let n = crate::slo::SloKey::ALL.len();
        let first = crate::slo::build(
            "k",
            &SloInputs {
                coderef_total: 4,
                coderef_path_shaped: 3,
                ..Default::default()
            },
            &SloTargets {
                coderef_resolution_pct: Some(90.0),
                ..Default::default()
            },
            1_000,
        );
        assert_eq!(db.slo_snapshot_append(1_000, &first.indicators).unwrap(), n);
        let second = crate::slo::build("k", &SloInputs::default(), &SloTargets::default(), 2_000);
        assert_eq!(
            db.slo_snapshot_append(2_000, &second.indicators).unwrap(),
            n
        );

        let rows = db.slo_snapshots_list(100).unwrap();
        assert_eq!(
            rows.len(),
            2 * n,
            "every run lands; nothing is deduped away"
        );
        assert_eq!(rows[0].taken_at_unix, 2_000, "newest first");
        assert!(rows[..n].iter().all(|r| r.taken_at_unix == 2_000));

        // The identical-reading run is STILL appended (unlike atlas frames,
        // whose coord_hash skips a duplicate) — a flat line is the signal.
        assert_eq!(
            db.slo_snapshot_append(3_000, &second.indicators).unwrap(),
            n
        );
        assert_eq!(db.slo_snapshots_list(100).unwrap().len(), 3 * n);

        // An `unknown` indicator stores a NULL value, never a fabricated 0.
        let unknown = db
            .slo_snapshots_list(100)
            .unwrap()
            .into_iter()
            .find(|r| r.taken_at_unix == 2_000 && r.indicator == "coderef_resolution_pct")
            .expect("row present");
        assert_eq!(unknown.value, None);
        assert_eq!(unknown.status, "unknown");

        // The first run's target rode along, so an old row stays readable
        // against the target it was actually judged by.
        let judged = db
            .slo_snapshots_list(100)
            .unwrap()
            .into_iter()
            .find(|r| r.taken_at_unix == 1_000 && r.indicator == "coderef_resolution_pct")
            .expect("row present");
        assert_eq!(judged.value, Some(75.0));
        assert_eq!(judged.target, Some(90.0));
        assert_eq!(judged.status, "warn");
    }

    #[test]
    fn slo_snapshots_list_respects_its_limit() {
        let mut db = db();
        let r = crate::slo::build(
            "k",
            &crate::slo::SloInputs::default(),
            &crate::slo::SloTargets::default(),
            1,
        );
        db.slo_snapshot_append(1, &r.indicators).unwrap();
        assert_eq!(db.slo_snapshots_list(2).unwrap().len(), 2);
        assert!(db.slo_snapshots_list(0).unwrap().is_empty());
    }

    #[test]
    fn record_code_refs_replaces_atomically() {
        let mut db = db();
        let id = "aaaaaaaaaaaa";
        let five: Vec<CodeRefRow> = (0..5).map(|i| cr_row(i, "path", "a.rb")).collect();
        let mut h = cr_header(id, "hash1", 1_000);
        h.ref_count = 5;
        db.record_code_refs(&h, &five).unwrap();
        assert_eq!(count_where(&db, "code_refs", "artifact_id", id), 5);
        let two: Vec<CodeRefRow> = (0..2).map(|i| cr_row(i, "path", "b.rb")).collect();
        h.ref_count = 2;
        h.doc_hash = "hash2".into();
        db.record_code_refs(&h, &two).unwrap();
        assert_eq!(count_where(&db, "code_refs", "artifact_id", id), 2);
        let doc = db.code_refs_of(id).unwrap().unwrap();
        assert_eq!(doc.refs, two);
    }

    #[test]
    fn code_refs_of_distinguishes_never_scanned_from_empty() {
        let mut db = db();
        assert!(db.code_refs_of("aaaaaaaaaaaa").unwrap().is_none());
        let h = CodeRefHeaderRow {
            code_rev: None,
            ref_count: 0,
            ungrouped_count: 0,
            ..cr_header("aaaaaaaaaaaa", "hash1", 1_000)
        };
        db.record_code_refs(&h, &[]).unwrap();
        let doc = db.code_refs_of("aaaaaaaaaaaa").unwrap().expect("scanned");
        assert!(doc.refs.is_empty());
        assert_eq!(doc.header, h);
    }

    /// Full-fidelity round-trip: every one of the `code_refs` table's 16
    /// columns populated with a DISTINCT, recognizable value, then read back
    /// via `code_refs_of` and asserted byte-identical field by field. This
    /// pins the column order between the `INSERT` and `SELECT` in
    /// `record_code_refs`/`code_refs_of` — several adjacent pairs are
    /// same-typed TEXT (`symbol_container`/`symbol_member`,
    /// `context`/`context_tokens`, `group_key`/`group_label`/`group_anchor`),
    /// so a copy-paste reorder on one side would compile clean and silently
    /// swap values instead of erroring.
    #[test]
    fn code_refs_round_trip_is_full_fidelity() {
        let mut db = db();
        let header = CodeRefHeaderRow {
            artifact_id: "aaaaaaaaaaaa".to_string(),
            doc_hash: "deadbeef0001".to_string(),
            extracted_at: 1_700_000_000,
            code_rev: Some("starchart@abc12def3+dirty".to_string()),
            ref_count: 1,
            group_count: 1,
            ungrouped_count: 0,
            truncated: true,
        };
        let row = CodeRefRow {
            ordinal: 3,
            kind: "path_list".to_string(),
            raw_text: "chart.js.erb:12,40-44,90-97".to_string(),
            path_hint: Some("chart.js.erb".to_string()),
            line_start: Some(12),
            line_end: Some(97),
            line_spans: Some("12,40-44,90-97".to_string()),
            symbol_container: Some("Observer::SkyConditionLog".to_string()),
            symbol_member: Some("clear_hours_remaining".to_string()),
            context: "see the nightly condition log".to_string(),
            context_tokens: "sky sky_condition_log".to_string(),
            group_key: Some("kb-h-n1-clear-or-cloudy".to_string()),
            group_label: Some("Clear or cloudy".to_string()),
            group_anchor: Some("kb-h-n1-clear-or-cloudy".to_string()),
            declared: true,
        };
        assert!(db
            .record_code_refs(&header, std::slice::from_ref(&row))
            .unwrap());

        let stored = db.code_refs_of("aaaaaaaaaaaa").unwrap().expect("scanned");
        assert_eq!(stored.header, header);
        assert_eq!(stored.refs, vec![row.clone()]);
        // Field-by-field too, so a same-typed-column swap that happens to
        // still satisfy `PartialEq` on the struct as a whole (impossible
        // today, since every field differs, but this is the belt half of
        // belt-and-suspenders) can't hide.
        let got = &stored.refs[0];
        assert_eq!(got.ordinal, row.ordinal);
        assert_eq!(got.kind, row.kind);
        assert_eq!(got.raw_text, row.raw_text);
        assert_eq!(got.path_hint, row.path_hint);
        assert_eq!(got.line_start, row.line_start);
        assert_eq!(got.line_end, row.line_end);
        assert_eq!(got.line_spans, row.line_spans);
        assert_eq!(got.symbol_container, row.symbol_container);
        assert_eq!(got.symbol_member, row.symbol_member);
        assert_eq!(got.context, row.context);
        assert_eq!(got.context_tokens, row.context_tokens);
        assert_eq!(got.group_key, row.group_key);
        assert_eq!(got.group_label, row.group_label);
        assert_eq!(got.group_anchor, row.group_anchor);
        assert_eq!(got.declared, row.declared);
    }

    #[test]
    fn code_refs_feed_is_keyset_ordered() {
        let mut db = db();
        // Two docs share an `extracted_at` — the artifact_id tiebreak decides.
        for (id, ts) in [
            ("bbbbbbbbbbbb", 100),
            ("aaaaaaaaaaaa", 100),
            ("cccccccccccc", 200),
        ] {
            db.record_code_refs(&cr_header(id, "h", ts), &[cr_row(0, "path", "a.rb")])
                .unwrap();
        }
        let p1 = db.code_refs_feed(None, 2, true).unwrap();
        let ids1: Vec<&str> = p1.iter().map(|d| d.header.artifact_id.as_str()).collect();
        assert_eq!(ids1, vec!["aaaaaaaaaaaa", "bbbbbbbbbbbb"]);
        assert_eq!(p1[0].refs.len(), 1);
        let last = p1.last().unwrap();
        let p2 = db
            .code_refs_feed(
                Some((last.header.extracted_at, last.header.artifact_id.as_str())),
                2,
                true,
            )
            .unwrap();
        let ids2: Vec<&str> = p2.iter().map(|d| d.header.artifact_id.as_str()).collect();
        assert_eq!(
            ids2,
            vec!["cccccccccccc"],
            "no dup, no skip at the boundary"
        );
    }

    #[test]
    fn code_refs_feed_headers_only_mode() {
        let mut db = db();
        db.record_code_refs(
            &cr_header("aaaaaaaaaaaa", "h", 100),
            &[cr_row(0, "path", "a.rb")],
        )
        .unwrap();
        let page = db.code_refs_feed(None, 10, false).unwrap();
        assert_eq!(page.len(), 1);
        assert!(page[0].refs.is_empty(), "headers-only");
        assert_eq!(page[0].header.doc_hash, "h");
    }

    /// CT-B3 — `code_refs_by_target` is an exact `path_hint` match across
    /// the whole corpus: every doc citing `order.rb` comes back, a doc
    /// citing only `cart.rb` doesn't, and a doc with NO code_refs row at
    /// all is (correctly) invisible — this is a reverse index over
    /// EXTRACTED refs, not a corpus-wide doc scan.
    #[test]
    fn code_refs_by_target_is_an_exact_path_hint_match() {
        let mut db = db();
        db.record_code_refs(
            &cr_header("aaaaaaaaaaaa", "h1", 100),
            &[cr_row(0, "path", "order.rb")],
        )
        .unwrap();
        db.record_code_refs(
            &cr_header("bbbbbbbbbbbb", "h2", 200),
            &[cr_row(0, "path", "order.rb"), cr_row(1, "path", "cart.rb")],
        )
        .unwrap();
        db.record_code_refs(
            &cr_header("cccccccccccc", "h3", 300),
            &[cr_row(0, "path", "cart.rb")],
        )
        .unwrap();

        let hits = db.code_refs_by_target("order.rb", true).unwrap();
        let mut ids: Vec<&str> = hits.iter().map(|d| d.header.artifact_id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["aaaaaaaaaaaa", "bbbbbbbbbbbb"]);
        for d in &hits {
            assert!(
                d.refs
                    .iter()
                    .any(|r| r.path_hint.as_deref() == Some("order.rb")),
                "with_refs=true must populate each doc's refs"
            );
        }

        // A path nothing cites comes back empty, not an error.
        assert!(db.code_refs_by_target("nope.rb", true).unwrap().is_empty());

        // headers-only mode.
        let headers_only = db.code_refs_by_target("cart.rb", false).unwrap();
        assert_eq!(headers_only.len(), 2);
        assert!(headers_only.iter().all(|d| d.refs.is_empty()));
    }

    #[test]
    fn cascade_delete_removes_code_refs() {
        for mode in [
            crate::cascade::CascadeMode::Full,
            crate::cascade::CascadeMode::KeepUserData,
        ] {
            let mut db = db();
            let id = "aaaaaaaaaaaa";
            db.record_code_refs(&cr_header(id, "h", 100), &[cr_row(0, "path", "a.rb")])
                .unwrap();
            db.cascade_delete_doc(id, mode).unwrap();
            assert_eq!(
                count_where(&db, "code_refs", "artifact_id", id),
                0,
                "{mode:?}"
            );
            assert_eq!(
                count_where(&db, "code_refs_docs", "artifact_id", id),
                0,
                "{mode:?}"
            );
        }
    }

    // invariant:2 lifecycle-registries
    #[test]
    fn code_refs_rekey_on_relocate_cascade() {
        let mut db = db();
        db.record_code_refs(
            &cr_header("oldid0000001", "hash1", 42),
            &[cr_row(0, "path", "a.rb")],
        )
        .unwrap();
        let mid = db
            .moves_insert_intent("oldid0000001", "newid0000001", "old.html", "new.html", 1000)
            .unwrap();
        db.cascade_relocate_doc(
            "oldid0000001",
            "newid0000001",
            "old.html",
            "new.html",
            mid,
            1001,
        )
        .unwrap();
        assert!(db.code_refs_of("oldid0000001").unwrap().is_none());
        let moved = db.code_refs_of("newid0000001").unwrap().expect("rekeyed");
        assert_eq!(moved.refs.len(), 1);
        assert_eq!(moved.header.doc_hash, "hash1");
    }

    #[test]
    fn sweep_removes_orphan_code_refs() {
        let mut db = db();
        let live = "cccccccccccc";
        let orphan = "dddddddddddd";
        for id in [live, orphan] {
            db.record_code_refs(&cr_header(id, "h", 100), &[cr_row(0, "path", "a.rb")])
                .unwrap();
        }
        db.sweep_orphans(&std::collections::HashSet::from([live.to_string()]))
            .unwrap();
        assert_eq!(count_where(&db, "code_refs", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "code_refs_docs", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "code_refs", "artifact_id", live), 1);
        assert_eq!(count_where(&db, "code_refs_docs", "artifact_id", live), 1);
    }

    // --- CT-F1: memory_commits (V0038) ------------------------------------

    fn mc_row(memory_id: &str, sha_full: &str, artifact_id: &str) -> MemoryCommitRow {
        MemoryCommitRow {
            memory_id: memory_id.to_string(),
            sha_full: sha_full.to_string(),
            sha: Some(sha_full[..8.min(sha_full.len())].to_string()),
            subject: Some("fix the thing".to_string()),
            repo_root: Some("/home/user/project/kb".to_string()),
            session_id: "sess-1".to_string(),
            artifact_id: artifact_id.to_string(),
            recorded_at: 1_700_000_000,
        }
    }

    #[test]
    fn memory_commits_replace_round_trips_every_column() {
        let mut db = db();
        db.memory_commits_replace(
            "cap111111111",
            &[mc_row(
                "abc123def456",
                "deadbeef00112233445566778899aabbccddeeff",
                "cap111111111",
            )],
        )
        .unwrap();
        let got = db.memory_commits_for_memory("abc123def456", 10).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].sha_full, "deadbeef00112233445566778899aabbccddeeff");
        assert_eq!(got[0].sha.as_deref(), Some("deadbeef"));
        assert_eq!(got[0].subject.as_deref(), Some("fix the thing"));
        assert_eq!(got[0].repo_root.as_deref(), Some("/home/user/project/kb"));
        assert_eq!(got[0].session_id, "sess-1");
        assert_eq!(got[0].artifact_id, "cap111111111");
        assert_eq!(got[0].recorded_at, 1_700_000_000);
        // A memory nothing cites reads as an empty list, never an error.
        assert!(db
            .memory_commits_for_memory("ffffffffffff", 10)
            .unwrap()
            .is_empty());
    }

    /// Invariant #11's multi-capture fan-out: the SAME session is captured
    /// again (a new `artifact_id`) and re-derives the same trailer. The
    /// `(memory_id, sha_full)` PK must collapse that to ONE row — this is
    /// exactly why the reads need no `newest_capture_pred`.
    #[test]
    fn memory_commits_recapture_collapses_on_the_fact_pk() {
        let mut db = db();
        let sha = "deadbeef00112233445566778899aabbccddeeff";
        db.memory_commits_replace(
            "cap111111111",
            &[mc_row("abc123def456", sha, "cap111111111")],
        )
        .unwrap();
        let mut second = mc_row("abc123def456", sha, "cap222222222");
        second.recorded_at = 1_700_000_999;
        db.memory_commits_replace("cap222222222", &[second])
            .unwrap();

        let got = db.memory_commits_for_memory("abc123def456", 10).unwrap();
        assert_eq!(got.len(), 1, "one FACT, one row — never one per capture");
        assert_eq!(got[0].artifact_id, "cap222222222", "newest capture wins");
        assert_eq!(got[0].recorded_at, 1_700_000_999);
    }

    #[test]
    fn memory_commits_replace_is_scoped_to_this_capture() {
        let mut db = db();
        let sha_a = "aa00112233445566778899aabbccddeeff001122";
        let sha_b = "bb00112233445566778899aabbccddeeff001122";
        db.memory_commits_replace(
            "cap111111111",
            &[mc_row("aaaaaaaaaaaa", sha_a, "cap111111111")],
        )
        .unwrap();
        // A DIFFERENT capture's replace must not delete the first one's rows.
        db.memory_commits_replace(
            "cap222222222",
            &[mc_row("bbbbbbbbbbbb", sha_b, "cap222222222")],
        )
        .unwrap();
        assert_eq!(
            db.memory_commits_for_memory("aaaaaaaaaaaa", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            db.memory_commits_for_memory("bbbbbbbbbbbb", 10)
                .unwrap()
                .len(),
            1
        );
        // Re-running THIS capture with an empty set clears only its own rows.
        db.memory_commits_replace("cap222222222", &[]).unwrap();
        assert_eq!(
            db.memory_commits_for_memory("aaaaaaaaaaaa", 10)
                .unwrap()
                .len(),
            1
        );
        assert!(db
            .memory_commits_for_memory("bbbbbbbbbbbb", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn memory_commits_for_memory_is_newest_first_and_capped() {
        let mut db = db();
        let mut rows = Vec::new();
        for i in 0..5u32 {
            let sha = format!("{i:040}");
            let mut r = mc_row("abc123def456", &sha, "cap111111111");
            r.recorded_at = 1_700_000_000 + i as i64;
            rows.push(r);
        }
        db.memory_commits_replace("cap111111111", &rows).unwrap();
        let got = db.memory_commits_for_memory("abc123def456", 3).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].recorded_at, 1_700_000_004);
        assert_eq!(got[2].recorded_at, 1_700_000_002);
    }

    // invariant:2 lifecycle-registries
    #[test]
    fn cascade_delete_removes_memory_commits() {
        for mode in [
            crate::cascade::CascadeMode::Full,
            crate::cascade::CascadeMode::KeepUserData,
        ] {
            let mut db = db();
            let cap = "cap111111111";
            db.memory_commits_replace(
                cap,
                &[mc_row(
                    "abc123def456",
                    "deadbeef00112233445566778899aabbccddeeff",
                    cap,
                )],
            )
            .unwrap();
            db.cascade_delete_doc(cap, mode).unwrap();
            assert_eq!(
                count_where(&db, "memory_commits", "artifact_id", cap),
                0,
                "{mode:?}"
            );
        }
    }

    // invariant:2 lifecycle-registries
    #[test]
    fn memory_commits_rekey_on_relocate_cascade() {
        let mut db = db();
        db.memory_commits_replace(
            "oldid0000001",
            &[mc_row(
                "abc123def456",
                "deadbeef00112233445566778899aabbccddeeff",
                "oldid0000001",
            )],
        )
        .unwrap();
        let mid = db
            .moves_insert_intent("oldid0000001", "newid0000001", "old.html", "new.html", 1000)
            .unwrap();
        db.cascade_relocate_doc(
            "oldid0000001",
            "newid0000001",
            "old.html",
            "new.html",
            mid,
            1001,
        )
        .unwrap();
        assert_eq!(
            count_where(&db, "memory_commits", "artifact_id", "oldid0000001"),
            0,
            "relocate never re-indexes (#27/F3) — a stranded row is forever"
        );
        let moved = db.memory_commits_for_memory("abc123def456", 10).unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].artifact_id, "newid0000001");
        // `memory_id` is deliberately untouched by the rekey — see the
        // relocate tx's comment (cross-kb, and ids collide across corpora).
        assert_eq!(moved[0].memory_id, "abc123def456");
    }

    // invariant:2 lifecycle-registries
    #[test]
    fn sweep_removes_orphan_memory_commits() {
        let mut db = db();
        let live = "cccccccccccc";
        let orphan = "dddddddddddd";
        for cap in [live, orphan] {
            db.memory_commits_replace(cap, &[mc_row("abc123def456", &format!("{cap:0>40}"), cap)])
                .unwrap();
        }
        db.sweep_orphans(&std::collections::HashSet::from([live.to_string()]))
            .unwrap();
        assert_eq!(count_where(&db, "memory_commits", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "memory_commits", "artifact_id", live), 1);
        // The surviving row's `memory_id` is NOT in `keep` (the memory lives
        // in another kb) and must never be treated as an orphan key.
        assert_eq!(
            db.memory_commits_for_memory("abc123def456", 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn sweep_removes_orphans_keeps_live_and_search_rows() {
        let mut db = db();
        let live = "cccccccccccc";
        let orphan = "dddddddddddd";
        db.corkboard_add(live, 100).unwrap();
        db.corkboard_add(orphan, 100).unwrap();
        db.record_edges(orphan, &[link("x")]).unwrap(); // src = orphan
        db.record_edges(live, &[link("y")]).unwrap(); // src = live
        let vo = db
            .history_record_open(orphan, 100, None, "operator")
            .unwrap();
        db.reading_upsert_sections(vo.id, orphan, &[dwell("s", 0, 1, 1, 1)], 100)
            .unwrap();
        for id in [orphan, live] {
            db.reading_mark(id, "operator", Some(ReadMark::Read), 100)
                .unwrap();
            db.memory_verdict_set(&verdict(id, "", MemoryVerdictKind::Wrong, None))
                .unwrap();
        }
        // A search history row has a NULL artifact_id and must NEVER be swept.
        db.history_record_search("q", 100, "operator").unwrap();
        db.list_create("l_9", "L9", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_o", "l_9", orphan, None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();
        db.list_entry_add(
            &nle("le_l", "l_9", live, None),
            &PositionSpec::Last,
            "operator",
            100,
        )
        .unwrap();

        let keep: std::collections::HashSet<String> = [live.to_string()].into_iter().collect();
        let out = db.sweep_orphans(&keep).unwrap();

        // Orphan dependents reclaimed.
        assert_eq!(count_where(&db, "corkboard", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "edges", "src_artifact", orphan), 0);
        assert_eq!(count_where(&db, "history", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "reading_places", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "reading_places", "artifact_id", live), 1);
        assert_eq!(
            count_where(&db, "memory_verdicts", "artifact_id", orphan),
            0
        );
        assert_eq!(count_where(&db, "memory_verdicts", "artifact_id", live), 1);
        assert_eq!(
            count_where(&db, "reading_sections", "artifact_id", orphan),
            0
        );
        // The orphan's list entry PERSISTS — the sweep never reclaims list
        // entries; it survives as a tombstone.
        assert_eq!(count_where(&db, "list_entries", "artifact_id", orphan), 1);
        // Live dependents untouched.
        assert_eq!(count_where(&db, "corkboard", "artifact_id", live), 1);
        assert_eq!(count_where(&db, "edges", "src_artifact", live), 1);
        assert_eq!(count_where(&db, "list_entries", "artifact_id", live), 1);
        // The NULL-artifact search row is preserved.
        let searches: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM history WHERE kind = 'search'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(searches, 1);
        assert!(out.edges_removed >= 1 && out.corkboard_removed >= 1);
    }

    fn follow_up(id: &str, content_hash: &str) -> FollowUpRow {
        FollowUpRow {
            artifact_id: id.to_string(),
            rel_path: format!("{id}.html"),
            content_hash: content_hash.to_string(),
            retries: 0,
        }
    }

    /// The count of tries belongs to the bytes: it survives another try with
    /// the same ones and starts over with new ones.
    #[test]
    fn follow_up_tries_are_counted_per_content() {
        let mut db = db();
        let id = "aaaaaaaaaaaa";
        let row = follow_up(id, "h1");
        let same = std::slice::from_ref(&row);
        assert!(db.follow_ups_open(same).unwrap().is_empty());
        assert!(db.follow_ups_waiting().unwrap().is_empty(), "in hand");
        assert_eq!(db.follow_up_retry(id).unwrap(), 1);
        db.follow_up_defer(id).unwrap();
        let waiting = db.follow_ups_waiting().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].retries, 1);

        assert_eq!(db.follow_ups_open(same).unwrap(), [id]);
        assert!(db.follow_ups_waiting().unwrap().is_empty(), "in hand again");
        assert_eq!(db.follow_up_retry(id).unwrap(), 2);

        let edited = [follow_up(id, "h2")];
        assert!(db.follow_ups_open(&edited).unwrap().is_empty());
        assert_eq!(db.follow_up_retry(id).unwrap(), 1);
        db.follow_up_forget(id).unwrap();
        assert_eq!(db.follow_up_retry(id).unwrap(), 0, "nothing is owed");
    }

    /// Between the note and the lance commit a document has no row the sweep
    /// could know about, so only a note nobody works on may go.
    #[test]
    fn sweep_spares_a_follow_up_in_hand() {
        let mut db = db();
        let rows = [follow_up("inhand", "h"), follow_up("orphan", "h")];
        db.follow_ups_open(&rows).unwrap();
        db.follow_up_defer("orphan").unwrap();
        let out = db.sweep_orphans(&Default::default()).unwrap();
        assert_eq!(out.total_rows, 1);
        let left = db.follow_ups_take().unwrap().rows;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].artifact_id, "inhand");
    }

    #[test]
    fn sweep_is_a_noop_when_everything_is_live() {
        let mut db = db();
        let id = "eeeeeeeeeeee";
        db.corkboard_add(id, 100).unwrap();
        db.record_edges(id, &[link("z")]).unwrap();
        let keep: std::collections::HashSet<String> = [id.to_string()].into_iter().collect();
        let out = db.sweep_orphans(&keep).unwrap();
        assert_eq!(out.total_rows, 0);
        assert_eq!(count_where(&db, "corkboard", "artifact_id", id), 1);
    }

    /// O3 — invariant #2's rule, ENFORCED rather than documented. Every live
    /// table carrying an `artifact_id`/`artifact_id_session` column must be
    /// registered in `CASCADE_STEPS` (Full) or `SWEEP_TABLES`; the only
    /// exemptions are the two named below, each for a stated reason.
    ///
    /// Why this test exists: `memory_recalls` was absent from all three
    /// registries, and the omission was completely silent — every reader
    /// scoped through `newest_capture_pred`, so a relocate made a session's
    /// entire recall ledger unreadable (and a delete leaked the rows) with no
    /// error anywhere. A doc comment cannot catch the NEXT table; this can,
    /// because it reads the live schema and fails on any unregistered
    /// `artifact_id` column the moment a migration adds one.
    #[test]
    fn every_artifact_id_keyed_table_is_in_a_lifecycle_registry() {
        use crate::cascade::CascadeMode;
        use std::collections::HashSet;
        // (table, why it is legitimately exempt from the cascade)
        let exempt: &[(&str, &str)] = &[
            // A reading-list entry survives its artifact as a tombstone,
            // rendered at read time from the missing lance doc.
            (
                "list_entries",
                "tombstone, pruned only by explicit user action",
            ),
            // A frame is a HISTORICAL whole-corpus layout; its points are
            // pruned with the frame (`atlas_frames_prune`), never by a
            // single doc's deletion.
            (
                "atlas_snapshot_points",
                "whole-corpus frame, pruned by frame retention",
            ),
        ];
        let db = db();
        let mut stmt = db
            .conn
            .prepare(
                "SELECT m.name FROM sqlite_master m \
                 JOIN pragma_table_info(m.name) p \
                 WHERE m.type = 'table' AND p.name IN ('artifact_id', 'artifact_id_session')",
            )
            .unwrap();
        let keyed: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert!(
            keyed.len() >= 18,
            "schema probe found only {} artifact-id-keyed tables — the probe itself is broken",
            keyed.len()
        );
        let cascaded: HashSet<&str> = cascade_cleanup_tables(CascadeMode::Full)
            .into_iter()
            .collect();
        let swept: HashSet<&str> = sweep_cleanup_tables().into_iter().collect();
        for table in keyed {
            if exempt.iter().any(|(t, _)| *t == table) {
                continue;
            }
            assert!(
                cascaded.contains(table.as_str()) || swept.contains(table.as_str()),
                "invariant #2: `{table}` carries an artifact_id but is in NEITHER \
                 CASCADE_STEPS nor SWEEP_TABLES — a delete would leak it and a \
                 relocate would strand it under a dead id forever",
            );
        }
    }

    /// v0.44 I1 (I3 / A3-11 / A13-6) — the BEHAVIOURAL half of invariant #2.
    /// `every_artifact_id_keyed_table_is_in_a_lifecycle_registry` can only
    /// check list membership; `cascade_relocate_doc` is hand-written SQL with
    /// no list to inspect, and its omission is what stranded `memory_recalls`
    /// (O3). So: for EVERY (table, column) the live schema keys on an
    /// artifact id, synthesise one row from `pragma_table_info`, run a
    /// relocate OLD→NEW and assert the row moved (none left under OLD, one
    /// under NEW); then run the Full cascade delete on NEW and assert nothing
    /// survives except the two documented tombstone/frame exemptions and the
    /// reverse `session_files.target_artifact_id` pointer (a different
    /// session's row about this doc, owned by that session's lifecycle).
    /// A future table registered in CASCADE_STEPS but forgotten in the
    /// relocate tx fails here.
    #[test]
    fn every_artifact_id_keyed_table_follows_a_relocate() {
        use crate::cascade::CascadeMode;
        use rusqlite::types::Value;
        const OLD: &str = "oldoldoldold";
        const NEW: &str = "newnewnewnew";
        // Columns that are artifact ids for lifecycle purposes.
        const ID_COLS: &[&str] = &[
            "artifact_id",
            "artifact_id_session",
            "target_artifact_id",
            "src_artifact",
            "dst_artifact",
        ];
        // Tables the cascade DELETE deliberately leaves alone (same reasons
        // as the registry test's exemptions) — relocate still rekeys them.
        const DELETE_EXEMPT: &[&str] = &["list_entries", "atlas_snapshot_points"];
        // CHECK-constrained enum columns the generic placeholder cannot satisfy.
        let overrides: &[(&str, &str, &str)] = &[
            ("history", "kind", "open"),
            ("session_decisions", "kind", "plan"),
            ("session_commits", "kind", "commit"),
            ("session_research", "kind", "web"),
            ("session_files", "action", "read"),
            ("reading_places", "source", "web"),
            ("memory_verdicts", "verdict", "wrong"),
        ];

        let probe = db();
        let pairs: Vec<(String, String)> = {
            let mut stmt = probe
                .conn
                .prepare(
                    "SELECT m.name, p.name FROM sqlite_master m \
                     JOIN pragma_table_info(m.name) p \
                     WHERE m.type = 'table' AND m.name NOT LIKE 'sqlite_%' \
                     ORDER BY m.name, p.cid",
                )
                .unwrap();
            let all = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            all.into_iter()
                .filter(|(_, c)| ID_COLS.contains(&c.as_str()))
                .collect()
        };
        assert!(
            pairs.len() >= 20,
            "schema probe found only {} artifact-id columns — the probe itself is broken",
            pairs.len()
        );
        assert!(
            pairs
                .iter()
                .any(|(t, c)| t == "doc_embedding_model" && c == "artifact_id"),
            "the V0044 table must be visible to the probe"
        );

        for (table, col) in &pairs {
            let mut db = db();
            db.conn.pragma_update(None, "foreign_keys", "OFF").unwrap();

            // (name, declared type, notnull, has default)
            let info: Vec<(String, String, bool, bool)> = {
                let mut stmt = db
                    .conn
                    .prepare(
                        "SELECT name, type, \"notnull\", dflt_value IS NOT NULL \
                         FROM pragma_table_info(?1) ORDER BY cid",
                    )
                    .unwrap();
                stmt.query_map(params![table], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, i64>(3)? != 0,
                    ))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
            };
            let mut names: Vec<String> = Vec::new();
            let mut values: Vec<Value> = Vec::new();
            for (name, ty, notnull, has_default) in &info {
                let is_target = name == col;
                if !is_target && (!*notnull || *has_default) {
                    continue;
                }
                let v = if is_target {
                    Value::Text(OLD.to_string())
                } else if let Some((_, _, v)) = overrides
                    .iter()
                    .find(|(t, c, _)| *t == table.as_str() && *c == name.as_str())
                {
                    Value::Text((*v).to_string())
                } else {
                    let up = ty.to_ascii_uppercase();
                    if up.contains("INT") {
                        Value::Integer(0)
                    } else if up.contains("REAL") || up.contains("FLOA") || up.contains("DOUB") {
                        Value::Real(0.0)
                    } else if up.contains("BLOB") {
                        Value::Blob(vec![0])
                    } else {
                        Value::Text("x".to_string())
                    }
                };
                names.push(format!("\"{name}\""));
                values.push(v);
            }
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(","),
                vec!["?"; names.len()].join(",")
            );
            db.conn
                .execute(&sql, rusqlite::params_from_iter(values.iter()))
                .unwrap_or_else(|e| {
                    panic!(
                        "could not synthesise a row for {table}.{col}: {e} — add a placeholder \
                         override for the new constraint"
                    )
                });
            assert_eq!(count_where(&db, table, col, OLD), 1, "{table}.{col} seed");
            // Live-serve ledger rows (`served-%`) are tied to NO artifact: a
            // relocate must neither rekey nor drop them. Seed one beside the
            // generic row (the PK / uniqueness shape is the same, only the id
            // differs) and assert it is untouched below.
            const SERVED_ID: &str = "served-sid-1-1";
            let seeds_served = table == "memory_recalls" && col == "artifact_id";
            if seeds_served {
                let idx = info
                    .iter()
                    .filter(|(n, _, nn, d)| n == col || (*nn && !*d))
                    .position(|(n, _, _, _)| n == col)
                    .expect("target column is in the synthesised row");
                let mut served_values = values.clone();
                served_values[idx] = Value::Text(SERVED_ID.to_string());
                db.conn
                    .execute(&sql, rusqlite::params_from_iter(served_values.iter()))
                    .expect("seed a served-% ledger row");
            }

            let mid = db
                .moves_insert_intent(OLD, NEW, "old.html", "new.html", 1000)
                .unwrap();
            db.cascade_relocate_doc(OLD, NEW, "old.html", "new.html", mid, 2000)
                .unwrap();
            assert_eq!(
                count_where(&db, table, col, OLD),
                0,
                "invariant #2: a relocate left `{table}.{col}` rows stranded under the dead id"
            );
            assert_eq!(
                count_where(&db, table, col, NEW),
                1,
                "invariant #2: a relocate dropped `{table}.{col}` instead of rekeying it"
            );
            if seeds_served {
                assert_eq!(
                    count_where(&db, table, col, SERVED_ID),
                    1,
                    "a relocate must leave live-serve (`served-%`) ledger rows untouched"
                );
            }

            if *col == "target_artifact_id" || DELETE_EXEMPT.contains(&table.as_str()) {
                continue;
            }
            db.cascade_delete_doc(NEW, CascadeMode::Full).unwrap();
            assert_eq!(
                count_where(&db, table, col, NEW),
                0,
                "invariant #2: the Full cascade delete left `{table}.{col}` rows behind"
            );
        }
    }

    /// O3 — a relocate rekeys the recall ledger, so the session's recalls stay
    /// readable. This is the exact failure the omission caused: `sessions`
    /// moved to the new id, `memory_recalls` did not, and
    /// `newest_capture_pred` (which matches the two ids) hid every row. Read
    /// through the PUBLIC read path so the predicate is exercised, not just
    /// the raw table.
    #[test]
    fn memory_recalls_rekey_on_relocate_and_stay_readable() {
        let mut db = db();
        db.sessions_upsert(&session_row("oldid0000001", "sid-a", 1000))
            .unwrap();
        db.memory_recalls_replace(
            "oldid0000001",
            &[
                memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    "sid-a",
                    "t-1",
                    Some(100),
                    "oldid0000001",
                ),
                memory_recall_row(
                    "notes",
                    "bbbbbbbbbbbb",
                    "sid-a",
                    "t-2",
                    Some(200),
                    "oldid0000001",
                ),
            ],
        )
        .unwrap();
        assert_eq!(db.memory_recalls_for_session("sid-a").unwrap().len(), 2);

        let mid = db
            .moves_insert_intent("oldid0000001", "newid0000001", "old.html", "new.html", 1000)
            .unwrap();
        db.cascade_relocate_doc(
            "oldid0000001",
            "newid0000001",
            "old.html",
            "new.html",
            mid,
            1001,
        )
        .unwrap();

        assert_eq!(
            count_where(&db, "memory_recalls", "artifact_id", "oldid0000001"),
            0,
            "relocate never re-indexes (#27/F3) — a stranded row is gone forever",
        );
        assert_eq!(
            count_where(&db, "memory_recalls", "artifact_id", "newid0000001"),
            2
        );
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        assert_eq!(
            rows.len(),
            2,
            "the ledger must survive a relocate: `newest_capture_pred` compares \
             memory_recalls.artifact_id against sessions.artifact_id",
        );
        // And the census-shaped aggregate reads the same rekeyed rows.
        let counts = db
            .memory_recalls_counts_for_ids(Some("notes"), &["aaaaaaaaaaaa".to_string()], None)
            .unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].count, 1);
    }

    /// O3 — the cascade drops the ledger in BOTH modes (derived rows, like
    /// `memory_commits`), for a STALE capture too: those rows are invisible to
    /// reads but still occupy the table, and relocate never re-derives them.
    #[test]
    fn cascade_delete_removes_memory_recalls() {
        for mode in [
            crate::cascade::CascadeMode::Full,
            crate::cascade::CascadeMode::KeepUserData,
        ] {
            let mut db = db();
            for (cap, sid) in [("oldid0000001", "sid-a"), ("newid0000001", "sid-a")] {
                db.sessions_upsert(&session_row(cap, sid, 1000)).unwrap();
                db.memory_recalls_replace(
                    cap,
                    &[memory_recall_row(
                        "notes",
                        "aaaaaaaaaaaa",
                        sid,
                        "t-1",
                        Some(100),
                        cap,
                    )],
                )
                .unwrap();
            }
            db.cascade_delete_doc("oldid0000001", mode).unwrap();
            assert_eq!(
                count_where(&db, "memory_recalls", "artifact_id", "oldid0000001"),
                0,
                "{mode:?}"
            );
            assert_eq!(
                count_where(&db, "memory_recalls", "artifact_id", "newid0000001"),
                1,
                "a sibling capture's ledger is untouched — {mode:?}",
            );
        }
    }

    /// O3 — the sweep reclaims an orphaned CAPTURE ledger but must never touch
    /// the live-serve rows: their `artifact_id` is `served-…`, tied to no
    /// artifact, so it can never appear in `keep` and an unfiltered entry
    /// would classify the entire serve ledger as orphans on the first
    /// reconcile. Their lifecycle is `memory_recalls_prune_served`.
    #[test]
    fn sweep_reclaims_orphan_capture_recalls_but_spares_live_serves() {
        let mut db = db();
        let live = "cccccccccccc";
        let orphan = "dddddddddddd";
        for cap in [live, orphan] {
            db.sessions_upsert(&session_row(cap, &format!("sid-{cap}"), 1000))
                .unwrap();
            db.memory_recalls_replace(
                cap,
                &[memory_recall_row(
                    "notes",
                    "aaaaaaaaaaaa",
                    &format!("sid-{cap}"),
                    "t-1",
                    Some(100),
                    cap,
                )],
            )
            .unwrap();
        }
        db.memory_recalls_append(
            "sid-cccccccccc",
            &[ServedRecallRow {
                memory_kb: "notes".into(),
                memory_id: "eeeeeeeeeeee".into(),
                pos: 1,
                title: "t".into(),
                injected_chars: 10,
                served_at: 100,
            }],
        )
        .unwrap();

        let out = db
            .sweep_orphans(&std::collections::HashSet::from([live.to_string()]))
            .unwrap();
        assert!(
            out.total_rows >= 1,
            "the orphaned capture ledger is reclaimed"
        );
        assert_eq!(count_where(&db, "memory_recalls", "artifact_id", orphan), 0);
        assert_eq!(count_where(&db, "memory_recalls", "artifact_id", live), 1);
        assert_eq!(
            count_where(
                &db,
                "memory_recalls",
                "artifact_id",
                "served-sid-cccccccccc-100-1"
            ),
            1,
            "a live serve names no artifact — the sweep must never reclaim it",
        );
    }

    // --- V0045/seg1 — segmented capture: the read side -------------------
    //
    // Fixture: a 3-part chain (`chain-x` = part 1 under the bare raw id,
    // `chain-x-p02`, `chain-x-p03`) plus an ordinary `solo`, with child rows
    // in every NEWEST capture and a STALE earlier capture of part 2. Every
    // assertion below is one reader that must count the chain ONCE (the unit
    // each per-session read aggregates stays `session_id`; parts are
    // DISJOINT slices, so event totals add).

    fn seg_part(aid: &str, sid: &str, ts: i64, of: Option<&str>, idx: Option<i64>) -> SessionRow {
        let mut r = session_row(aid, sid, ts);
        r.segment_of = of.map(String::from);
        r.segment_idx = idx;
        r
    }

    fn seg_children(db: &mut Db, aid: &str, sid: &str, part: u32) {
        db.session_research_replace(
            aid,
            &[SessionResearchRow {
                artifact_id_session: aid.into(),
                session_id: sid.into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "alpha".into(),
            }],
        )
        .unwrap();
        let file = |path: &str, action: &str, in_corpus: bool| SessionFileRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            path: path.into(),
            basename: path.rsplit('/').next().unwrap().into(),
            action: action.into(),
            in_corpus,
            target_kb: in_corpus.then(|| "docs".to_string()),
            target_artifact_id: in_corpus.then(|| "art-shared".to_string()),
            via_subagent: false,
        };
        db.session_files_replace(
            aid,
            &[
                file("/p/shared.rs", "edit", false),
                file(&format!("/p/r-{part}.rs"), "read", false),
                file("/p/doc.html", "read", true),
            ],
        )
        .unwrap();
        db.session_commits_replace(
            aid,
            &[commit_row(
                aid,
                sid,
                0,
                Some(&format!("cafe{part:04}")),
                Some(&format!("cafe{part:04}{}", "0".repeat(32))),
            )],
        )
        .unwrap();
    }

    fn seg_fixture() -> Db {
        let mut db = db();
        // STALE earlier capture of part 2 (older started_at → not newest).
        db.sessions_upsert(&seg_part(
            "cx-2-old",
            "chain-x-p02",
            1_700_001_900,
            Some("chain-x"),
            Some(2),
        ))
        .unwrap();
        seg_children(&mut db, "cx-2-old", "chain-x-p02", 99);
        db.session_research_replace(
            "cx-2-old",
            &[SessionResearchRow {
                artifact_id_session: "cx-2-old".into(),
                session_id: "chain-x-p02".into(),
                seq: 0,
                kind: "kb_search".into(),
                query: "stale-only".into(),
            }],
        )
        .unwrap();
        type Live<'a> = (&'a str, &'a str, i64, Option<&'a str>, Option<i64>, u32);
        let live: [Live<'_>; 4] = [
            ("cx-1", "chain-x", 1_700_001_000, None, None, 1),
            (
                "cx-2",
                "chain-x-p02",
                1_700_002_000,
                Some("chain-x"),
                Some(2),
                2,
            ),
            (
                "cx-3",
                "chain-x-p03",
                1_700_003_000,
                Some("chain-x"),
                Some(3),
                3,
            ),
            ("solo-1", "solo", 1_700_002_500, None, None, 4),
        ];
        for (aid, sid, ts, of, idx, part) in live {
            db.sessions_upsert(&seg_part(aid, sid, ts, of, idx))
                .unwrap();
            seg_children(&mut db, aid, sid, part);
        }
        db
    }

    #[test]
    fn migration_v0045_is_additive_and_bumps_the_epoch() {
        // The columns exist and are NULL on a row that never set them.
        let mut db = db();
        db.sessions_upsert(&session_row("plain", "sid-plain", 1_700_000_000))
            .unwrap();
        let (of, idx): (Option<String>, Option<i64>) = db
            .conn
            .query_row(
                "SELECT segment_of, segment_idx FROM sessions WHERE artifact_id = 'plain'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (of, idx),
            (None, None),
            "no backfill: ordinary rows stay NULL"
        );
        // The partial index exists.
        let idx_n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'index' AND name = 'idx_sessions_segment_of'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx_n, 1);
        // The epoch is exactly the highest embedded migration: V0045 is in,
        // and a volume this binary migrated sits AT it — the number an older
        // binary (epoch 44) compares against and refuses to boot over.
        assert!(
            schema_epoch() >= 45,
            "V0045 must be embedded, epoch is {}",
            schema_epoch()
        );
        assert_eq!(
            crate::sibling::volume_epoch(&db.conn).unwrap(),
            Some(schema_epoch())
        );
        let older_binary_epoch = 44u32;
        assert!(
            crate::sibling::volume_epoch(&db.conn).unwrap().unwrap() > older_binary_epoch,
            "a migrated volume is AHEAD of a V0044 binary: refuse_if_volume_ahead must refuse it"
        );
    }

    #[test]
    fn v0046_adds_nullable_evidence_column() {
        // The column exists and is NULL on a row that never set it: NULL is
        // "not extracted" (a pre-V0046 capture), never a backfilled verdict.
        let mut db = db();
        db.sessions_upsert(&session_row("plain-ev", "sid-plain-ev", 1_700_000_000))
            .unwrap();
        let ev: Option<String> = db
            .conn
            .query_row(
                "SELECT evidence_json FROM sessions WHERE artifact_id = 'plain-ev'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ev, None, "no backfill: ordinary rows stay NULL");
        // No index: the column is surfaced, never filtered or sorted on.
        let idx_n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                 WHERE type = 'index' AND sql LIKE '%evidence_json%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx_n, 0);
        assert!(
            schema_epoch() >= 46,
            "V0046 must be embedded, epoch is {}",
            schema_epoch()
        );
        assert_eq!(
            crate::sibling::volume_epoch(&db.conn).unwrap(),
            Some(schema_epoch())
        );
        let older_binary_epoch = 45u32;
        assert!(
            crate::sibling::volume_epoch(&db.conn).unwrap().unwrap() > older_binary_epoch,
            "a migrated volume is AHEAD of a V0045 binary: refuse_if_volume_ahead must refuse it"
        );
    }

    #[test]
    fn sessions_upsert_round_trips_lineage_and_coalesces() {
        let mut db = db();
        let mut r = session_row("lin-1", "sid-lin-1", 1_700_000_000);
        r.parent_session_id = Some("par1".to_string());
        r.root_session_id = Some("root1".to_string());
        r.project_slug = Some("my-proj".to_string());
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-lin-1").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("par1"));
        assert_eq!(got.root_session_id.as_deref(), Some("root1"));
        assert_eq!(got.project_slug.as_deref(), Some("my-proj"));
        // An older-hook recapture (NULLs) must not erase lineage.
        r.parent_session_id = None;
        r.root_session_id = None;
        r.project_slug = None;
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-lin-1").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("par1"));
        assert_eq!(got.root_session_id.as_deref(), Some("root1"));
        assert_eq!(got.project_slug.as_deref(), Some("my-proj"));
        // A non-NULL new value wins.
        r.parent_session_id = Some("par2".to_string());
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-lin-1").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("par2"));
    }

    #[test]
    fn sessions_upsert_round_trips_handoff_lineage_and_coalesces() {
        let mut db = db();
        let mut r = session_row("cf-1", "sid-cf-1", 1_700_000_000);
        r.continued_from_harness = Some("omp".to_string());
        r.continued_from_session_id = Some("src-omp-1".to_string());
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-cf-1").unwrap().unwrap();
        assert_eq!(got.continued_from_harness.as_deref(), Some("omp"));
        assert_eq!(got.continued_from_session_id.as_deref(), Some("src-omp-1"));
        // A recapture that finds no marker must not erase lineage.
        r.continued_from_harness = None;
        r.continued_from_session_id = None;
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-cf-1").unwrap().unwrap();
        assert_eq!(got.continued_from_harness.as_deref(), Some("omp"));
        assert_eq!(got.continued_from_session_id.as_deref(), Some("src-omp-1"));
    }

    #[test]
    fn sessions_ids_with_prefix_is_a_newest_only_sorted_binary_range() {
        let mut db = db();
        for (aid, sid, ts) in [
            ("p-1", "abcdef-2", 100),
            ("p-2", "abcdef-1", 200),
            ("p-3", "abcxyz", 300),
            ("p-4", "ABCDEF-9", 400),
            ("p-5", "zzz", 500),
        ] {
            db.sessions_upsert(&session_row(aid, sid, ts)).unwrap();
        }
        // An older capture of abcdef-1 is not newest and never doubles it.
        db.sessions_upsert(&session_row("p-old", "abcdef-1", 50))
            .unwrap();
        let got: Vec<String> = db
            .sessions_ids_with_prefix("abcdef", 10)
            .unwrap()
            .into_iter()
            .map(|(sid, _, _)| sid)
            .collect();
        assert_eq!(got, vec!["abcdef-1".to_string(), "abcdef-2".to_string()]);
        // Case-sensitive (a BINARY range, not LIKE).
        assert_eq!(db.sessions_ids_with_prefix("ABCDEF", 10).unwrap().len(), 1);
        assert_eq!(db.sessions_ids_with_prefix("abcdef", 1).unwrap().len(), 1);
        assert!(db.sessions_ids_with_prefix("nope", 10).unwrap().is_empty());
        assert!(db.sessions_ids_with_prefix("", 10).unwrap().is_empty());
    }

    // --- Reading places (V0052) ------------------------------------------

    /// A document of 1000 words: two pages in `a` (200 words), then `b`.
    fn turn_to(section: &str, done: u32, left: &[(&str, i64, i64, bool)], now: i64) -> ReadingTurn {
        ReadingTurn {
            artifact_id: "art".into(),
            user: "alice".into(),
            section_id: Some(section.into()),
            pct: (done / 10) as u8,
            words_done: done,
            words_total: 1000,
            sections: left
                .iter()
                .map(|(id, idx, words, ended)| crate::reading::TurnSection {
                    section_id: (*id).into(),
                    idx: *idx,
                    text: (*id).into(),
                    level: 2,
                    words: *words,
                    ended: *ended,
                })
                .collect(),
            page_ms: 1_000,
            now,
            at: None,
        }
    }

    fn at(p: &ReadingPlace) -> (Option<&str>, u8, u8) {
        (p.section_id.as_deref(), p.pct, p.max_pct)
    }

    /// A turn made at `at` whose form arrives a day later.
    fn late(turn: ReadingTurn, at: i64) -> ReadingTurn {
        ReadingTurn {
            now: at + 86_400,
            at: Some(at),
            ..turn
        }
    }

    /// V0052 on a volume with visits: every person gets the furthest point of
    /// all their website visits, not the 0 % of the newest one.
    #[test]
    fn the_migration_fills_the_places_from_the_website_visits() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            embedded::migrations::runner()
                .set_target(refinery::Target::Version(51))
                .run(&mut conn)
                .unwrap();
            conn.execute_batch(
                "INSERT INTO history (id, kind, artifact_id, scroll_y_max, scroll_max,
                                      started_at, updated_at, last_section, source, user)
                 VALUES (1, 'open', 'art', 620, 1000, 100, 110, 'c', NULL, 'alice'),
                        (2, 'open', 'art', 0, 0, 9000, 9010, NULL, 'web', 'alice'),
                        (3, 'open', 'art', 300, 1000, 50, 60, NULL, 'web', 'bob'),
                        (4, 'open', 'opened', 0, 0, 100, 110, NULL, 'web', 'alice'),
                        (5, 'open', 'agent', 900, 1000, 100, 110, NULL, 'cli', 'alice');
                 INSERT INTO reading_sections (visit_id, artifact_id, section_id, section_idx,
                                               section_text, level, words, dwell_ms, enters,
                                               first_at, last_at)
                 VALUES (1, 'art', 'a', 0, 'A', 2, 100, 20000, 1, 100, 110),
                        (1, 'art', 'b', 1, 'B', 2, 100, 100, 1, 100, 110),
                        (1, 'art', 'c', 2, 'C', 2, 100, 15000, 1, 100, 110),
                        (1, 'art', 'd', 3, 'D', 2, 100, 0, 0, 100, 110);",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        // Three of four sections: further than the 62 % of the scroll depth.
        let alice = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(at(&alice), (Some("c"), 50, 75));
        assert_eq!((alice.mark, alice.updated_at), (None, 9010));
        // No sections stored: the scroll depth.
        let bob = db.reading_place("art", "bob").unwrap().unwrap();
        assert_eq!(at(&bob), (None, 0, 30));
        assert!(db.reading_place("opened", "alice").unwrap().is_none());
        assert!(db.reading_place("agent", "alice").unwrap().is_none());
        assert_eq!(
            db.reading_rollup("alice").unwrap()["art"].completion_pct,
            75
        );
    }

    #[test]
    fn a_turn_moves_the_place_once_however_often_it_is_sent() {
        use crate::lists::ReadState;
        let mut db = db();
        db.reading_open("art", "alice", 1_000).unwrap();
        // First page of `a`: the section goes on, so it is not read yet.
        let first = turn_to("a", 100, &[("a", 0, 200, false)], 1_010);
        let p = db.reading_turn(&first).unwrap();
        assert_eq!(at(&p), (Some("a"), 10, 10));
        let again = ReadingTurn {
            now: 1_020,
            ..first
        };
        assert_eq!(db.reading_turn(&again).unwrap(), p, "a double tap");
        let p = db
            .reading_turn(&turn_to("b", 200, &[("a", 0, 200, true)], 1_030))
            .unwrap();
        assert_eq!(at(&p), (Some("b"), 20, 20));

        // The website's summary shows the same, and one visit.
        let (secs, visits) = db
            .reading_inputs_for_artifact("art", Some("alice"))
            .unwrap();
        assert_eq!(visits.len(), 1);
        assert_eq!(visits[0].active_ms, 2_000);
        let s = crate::reading::summarize(&secs, &visits, Some(&p), false);
        assert_eq!((s.completion_pct, s.read_pct), (20, 20));
        assert_eq!(s.sections[0].state, crate::reading::SectionState::Read);
        assert_eq!(s.stopped_at.unwrap().section_id, "a");
        let roll = db.reading_rollup("alice").unwrap();
        assert_eq!(roll["art"].completion_pct, 20);
        assert_eq!(roll["art"].state, ReadState::InProgress);
        assert_eq!(roll["art"].last_opened_unix, Some(1_000));
        let rows = db.history_list(10, None, None, None).unwrap();
        assert_eq!(rows[0].source.as_deref(), Some("reader"));
    }

    #[test]
    fn going_back_moves_the_place_and_keeps_the_furthest_point() {
        let mut db = db();
        db.reading_turn(&turn_to("b", 600, &[("a", 0, 200, true)], 1_000))
            .unwrap();
        let p = db
            .reading_turn(&turn_to("a", 100, &[("a", 0, 200, false)], 1_010))
            .unwrap();
        assert_eq!(at(&p), (Some("a"), 10, 60));
        assert_eq!(
            db.reading_rollup("alice").unwrap()["art"].completion_pct,
            60
        );
    }

    #[test]
    fn marks_decide_the_state_and_an_unread_mark_can_be_taken_back() {
        use crate::lists::ReadState;
        let mut db = db();
        let turn = turn_to("b", 200, &[("a", 0, 200, true)], 1_000);
        db.reading_turn(&turn).unwrap();
        let state = |db: &Db| {
            let roll = db.reading_rollup("alice").unwrap();
            (roll["art"].state, roll["art"].completion_pct)
        };

        db.reading_mark("art", "alice", Some(ReadMark::Read), 1_010)
            .unwrap();
        assert_eq!(state(&db), (ReadState::Read, 100));
        // Reading on does not un-read it.
        let p = db
            .reading_turn(&turn_to("b", 400, &[("b", 1, 800, false)], 1_020))
            .unwrap();
        assert_eq!((p.mark, p.pct), (Some(ReadMark::Read), 40));

        let p = db
            .reading_mark("art", "alice", Some(ReadMark::Unread), 1_030)
            .unwrap();
        assert_eq!(at(&p), (None, 0, 0));
        assert_eq!(state(&db), (ReadState::Unread, 0));
        let p = db.reading_mark("art", "alice", None, 1_040).unwrap();
        assert_eq!(at(&p), (Some("b"), 40, 40), "taken back");

        // The next turn clears it and starts over, even when it is the very
        // turn that was sent last.
        db.reading_mark("art", "alice", Some(ReadMark::Unread), 1_050)
            .unwrap();
        let p = db.reading_turn(&turn).unwrap();
        assert_eq!((p.mark, at(&p)), (None, (Some("b"), 20, 20)));
        assert_eq!(state(&db), (ReadState::InProgress, 20));
    }

    // invariant:19 the newest real time wins, not the last arrival
    #[test]
    fn a_late_turn_adds_only_to_the_furthest_point_once_something_newer_happened() {
        let mut db = db();
        db.reading_turn(&turn_to("b", 300, &[("a", 0, 200, true)], 5_000))
            .unwrap();
        // Read further before that, on a device without a network.
        let turn = late(turn_to("b", 600, &[("b", 1, 800, false)], 0), 4_000);
        let p = db.reading_turn(&turn).unwrap();
        assert_eq!((at(&p), p.updated_at), ((Some("b"), 30, 60), 5_000));
        // It is a visit of its own time.
        let shown = |db: &Db| -> Vec<(i64, i64, i64)> {
            db.history_list(10, None, Some("open"), None)
                .unwrap()
                .iter()
                .map(|v| (v.started_at_unix, v.updated_at_unix, v.scroll_y))
                .collect()
        };
        assert_eq!(shown(&db), [(5_000, 5_000, 300), (4_000, 4_000, 600)]);
        // One that belongs to a visit that went on does not set it back.
        db.reading_turn(&turn_to("b", 400, &[("b", 1, 800, false)], 5_300))
            .unwrap();
        let turn = late(turn_to("a", 100, &[("a", 0, 200, false)], 0), 5_200);
        let p = db.reading_turn(&turn).unwrap();
        assert_eq!(at(&p), (Some("b"), 40, 60));
        assert_eq!(shown(&db), [(5_000, 5_300, 400), (4_000, 4_000, 600)]);

        // A mark is newer too, and the document stays unread.
        db.reading_mark("art", "alice", Some(ReadMark::Unread), 6_000)
            .unwrap();
        let turn = late(turn_to("b", 800, &[("b", 1, 800, false)], 0), 5_500);
        let p = db.reading_turn(&turn).unwrap();
        assert_eq!((p.mark, at(&p)), (Some(ReadMark::Unread), (None, 0, 0)));
        let p = db.reading_mark("art", "alice", None, 6_010).unwrap();
        assert_eq!(at(&p), (Some("b"), 40, 80), "the mark taken back");
    }

    #[test]
    fn a_late_turn_that_is_the_newest_moves_the_place_and_is_dated_when_it_was_made() {
        let mut db = db();
        db.reading_open("art", "alice", 1_000).unwrap();
        db.reading_turn(&turn_to("a", 100, &[("a", 0, 200, false)], 1_010))
            .unwrap();
        let turn = late(turn_to("b", 600, &[("b", 1, 800, false)], 0), 9_000);
        let p = db.reading_turn(&turn).unwrap();
        assert_eq!((at(&p), p.updated_at), ((Some("b"), 60, 60), 9_000));
        let visits = db.history_list(10, None, Some("open"), None).unwrap();
        assert_eq!(visits.len(), 2, "the first visit was long over");
        assert_eq!(
            (visits[0].started_at_unix, visits[0].updated_at_unix),
            (9_000, 9_000)
        );
        // Sent again, it changes nothing.
        assert_eq!(db.reading_turn(&turn).unwrap(), p);
        assert_eq!(
            db.history_list(10, None, Some("open"), None).unwrap().len(),
            2
        );
        // Having looked at the answers is no reading: a turn from before that
        // still moves the place.
        db.reading_answers_seen(&["other".to_string()], "alice", 20_000)
            .unwrap();
        let turn = ReadingTurn {
            artifact_id: "other".into(),
            ..turn
        };
        assert_eq!(at(&db.reading_turn(&turn).unwrap()), (Some("b"), 60, 60));
    }

    #[test]
    fn a_late_mark_gives_way_to_a_newer_mark_and_reading_on_keeps_only_a_read_one() {
        let mut db = db();
        let turn = turn_to("b", 300, &[("a", 0, 200, true)], 5_000);
        db.reading_turn(&turn).unwrap();
        // Marked as unread, then read on.
        let p = db
            .reading_mark_late("art", "alice", ReadMark::Unread, 4_000)
            .unwrap();
        assert_eq!((p.mark, at(&p)), (None, (Some("b"), 30, 30)));
        // Marked as read, then read on in it.
        let p = db
            .reading_mark_late("art", "alice", ReadMark::Read, 4_000)
            .unwrap();
        assert_eq!(
            (p.mark, at(&p)),
            (Some(ReadMark::Read), (Some("b"), 30, 30))
        );
        assert_eq!(p.updated_at, 5_000, "the place keeps its date");

        db.reading_mark("art", "alice", Some(ReadMark::Unread), 6_000)
            .unwrap();
        let p = db
            .reading_mark_late("art", "alice", ReadMark::Read, 5_500)
            .unwrap();
        assert_eq!((p.mark, p.updated_at), (Some(ReadMark::Unread), 6_000));
        let p = db
            .reading_mark_late("art", "alice", ReadMark::Read, 7_000)
            .unwrap();
        assert_eq!((p.mark, p.updated_at), (Some(ReadMark::Read), 7_000));
        // No row yet.
        let p = db
            .reading_mark_late("other", "alice", ReadMark::Read, 7_000)
            .unwrap();
        assert_eq!((p.mark, p.updated_at), (Some(ReadMark::Read), 7_000));
    }

    #[test]
    fn an_unread_mark_ends_the_website_visit_before_it() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_000, Some("web"), "alice")
            .unwrap();
        db.history_update_scroll(v.id, 800, 1_000, 1_010).unwrap();
        db.reading_mark("art", "alice", Some(ReadMark::Unread), 1_020)
            .unwrap();
        let next = db
            .history_record_open("art", 1_030, Some("web"), "alice")
            .unwrap();
        assert!(next.is_new_visit);
        assert_eq!(next.scroll_y, 0);
        // Without the mark the same open resumes.
        db.reading_mark("art", "alice", None, 1_040).unwrap();
        let v = db
            .history_record_open("art", 1_050, Some("web"), "alice")
            .unwrap();
        assert_eq!(v.id, next.id);
    }

    #[test]
    fn a_website_beacon_moves_the_readers_place_and_a_reopen_keeps_the_percentage() {
        let mut db = db();
        db.reading_turn(&turn_to("a", 100, &[("a", 0, 200, false)], 1_000))
            .unwrap();
        let v = db
            .history_record_open("art", 1_100, Some("web"), "alice")
            .unwrap();
        assert!(v.is_new_visit, "a pixel visit never resumes a word visit");
        db.reading_set_active(v.id, 1_000, Some("c"), 1_110)
            .unwrap();
        db.reading_upsert_sections(
            v.id,
            "art",
            &[
                dwell("a", 0, 500, 1_000, 1),
                dwell("b", 1, 100, 1_000, 1),
                dwell("c", 2, 400, 1_000, 1),
            ],
            1_110,
        )
        .unwrap();
        db.reading_place_from_visit(v.id, false, 1_110).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(at(&p), (Some("c"), 60, 60));

        // A day later: opened, and still at the top.
        let v = db
            .history_record_open("art", 90_000, Some("web"), "alice")
            .unwrap();
        db.reading_upsert_sections(v.id, "art", &[dwell("a", 0, 500, 1_000, 1)], 90_010)
            .unwrap();
        db.reading_set_active(v.id, 1_000, Some("a"), 90_010)
            .unwrap();
        db.reading_place_from_visit(v.id, false, 90_010).unwrap();
        assert_eq!(db.reading_place("art", "alice").unwrap().unwrap(), p);
        let roll = db.reading_rollup("alice").unwrap();
        assert_eq!(roll["art"].completion_pct, 60);
        assert_eq!(roll["art"].last_opened_unix, Some(90_000));
        let latest = db.reading_latest_for_artifact("art", "alice").unwrap();
        assert_eq!(latest, Some((60, Some("c".into()), 90_010)));
        // The end of the document came into view.
        db.reading_place_from_visit(v.id, true, 90_020).unwrap();
        assert_eq!(
            db.reading_rollup("alice").unwrap()["art"].completion_pct,
            100
        );
    }

    /// Read to `b` in the web app, on to 70 % on the reader, back to the web
    /// app within the half hour.
    #[test]
    fn a_website_visit_does_not_undo_a_later_move_on_the_reader() {
        let mut db = db();
        let read_b = [
            dwell("a", 0, 200, 60_000, 1),
            dwell("b", 1, 400, 90_000, 1),
            dwell("c", 2, 400, 0, 0),
        ];
        let v = db
            .history_record_open("art", 1_000, Some("web"), "alice")
            .unwrap();
        db.history_update_scroll(v.id, 200, 1_000, 1_010).unwrap();
        db.reading_set_active(v.id, 150_000, Some("b"), 1_010)
            .unwrap();
        db.reading_upsert_sections(v.id, "art", &read_b, 1_010)
            .unwrap();
        db.reading_place_from_visit(v.id, false, 1_010).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(at(&p), (Some("b"), 20, 60));

        let there = db
            .reading_turn(&turn_to("c", 700, &[("b", 1, 400, true)], 1_100))
            .unwrap();
        // The page was still open: its last beacon when it closes.
        db.reading_set_active(v.id, 150_000, Some("b"), 1_200)
            .unwrap();
        db.reading_place_from_visit(v.id, false, 1_200).unwrap();
        assert_eq!(db.reading_place("art", "alice").unwrap().unwrap(), there);

        let back = db
            .history_record_open("art", 1_210, Some("web"), "alice")
            .unwrap();
        assert!(back.is_new_visit && back.place_moved);
        assert_eq!(back.scroll_y, 0, "opens at the place instead");
        assert!(db
            .reading_state_for_visit(back.id)
            .unwrap()
            .sections
            .is_empty());
        db.reading_set_active(back.id, 1_000, Some("a"), 1_220)
            .unwrap();
        db.reading_upsert_sections(back.id, "art", &[dwell("a", 0, 200, 1_000, 1)], 1_220)
            .unwrap();
        db.reading_place_from_visit(back.id, false, 1_220).unwrap();
        assert_eq!(db.reading_place("art", "alice").unwrap().unwrap(), there);
        // That visit is resumed as usual.
        let again = db
            .history_record_open("art", 1_300, Some("web"), "alice")
            .unwrap();
        assert_eq!(again.id, back.id);
        assert!(!again.place_moved);
        // A pause alone moves nothing; the reader does, however long ago the
        // last website visit was.
        let later = db
            .history_record_open("art", 90_000, Some("web"), "alice")
            .unwrap();
        assert!(later.is_new_visit && !later.place_moved);
        db.reading_turn(&turn_to("c", 800, &[("c", 2, 400, false)], 95_000))
            .unwrap();
        let later = db
            .history_record_open("art", 190_000, Some("web"), "alice")
            .unwrap();
        assert!(later.is_new_visit && later.place_moved);
    }

    #[test]
    fn a_furthest_point_grown_on_the_website_leaves_the_move_with_the_reader() {
        let mut db = db();
        let v = db
            .history_record_open("art", 1_000, Some("web"), "alice")
            .unwrap();
        db.reading_set_active(v.id, 1, Some("a"), 1_010).unwrap();
        db.reading_upsert_sections(v.id, "art", &[dwell("a", 0, 200, 1_000, 1)], 1_010)
            .unwrap();
        db.reading_turn(&turn_to("b", 400, &[("a", 0, 200, true)], 1_100))
            .unwrap();
        db.reading_place_from_visit(v.id, true, 1_200).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(at(&p), (Some("b"), 40, 100));
        // So the old visit still cannot come back.
        let back = db
            .history_record_open("art", 1_210, Some("web"), "alice")
            .unwrap();
        assert!(back.is_new_visit);
    }

    /// A read mark, and one taken back, say nothing about where the person is.
    #[test]
    fn a_mark_on_the_website_is_not_a_move_on_the_reader() {
        let mut db = db();
        db.reading_turn(&turn_to("b", 200, &[("a", 0, 200, true)], 1_000))
            .unwrap();
        let v = db
            .history_record_open("art", 1_100, Some("web"), "alice")
            .unwrap();
        db.history_update_scroll(v.id, 300, 1_000, 1_110).unwrap();
        let mut now = 1_110;
        for marks in [
            &[Some(ReadMark::Read)][..],
            &[None],
            &[Some(ReadMark::Unread), None],
        ] {
            for mark in marks {
                now += 10;
                db.reading_mark("art", "alice", *mark, now).unwrap();
            }
            now += 10;
            let back = db
                .history_record_open("art", now, Some("web"), "alice")
                .unwrap();
            assert_eq!((back.id, back.scroll_y), (v.id, 300), "{marks:?}");
            assert!(!back.place_moved, "{marks:?}");
        }
        // The visit still counts in full: it may also move the place back.
        let secs = [
            dwell("top", 0, 50, 20_000, 1),
            dwell("a", 1, 150, 60_000, 1),
            dwell("b", 2, 800, 0, 0),
        ];
        db.reading_upsert_sections(v.id, "art", &secs, now).unwrap();
        db.reading_set_active(v.id, 1, Some("a"), now).unwrap();
        db.reading_place_from_visit(v.id, false, now).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(at(&p), (Some("a"), 5, 20));
    }

    /// Reading switched off after a place was stored: every list goes by the
    /// scroll depth again.
    #[test]
    fn a_corpus_that_records_no_reading_ignores_its_stored_places() {
        let mut db = db();
        db.reading_mark("marked", "alice", Some(ReadMark::Read), 1_000)
            .unwrap();
        let v = db
            .history_record_open("art", 1_000, Some("web"), "alice")
            .unwrap();
        db.history_update_scroll(v.id, 300, 1_000, 1_010).unwrap();
        db.reading_place_from_visit(v.id, true, 1_010).unwrap();
        let pct = |db: &Db| db.reading_rollup("alice").unwrap()["art"].completion_pct;
        assert_eq!(pct(&db), 100);

        db.set_records_reading(false);
        assert_eq!(pct(&db), 30);
        let latest = db.reading_latest_for_artifact("art", "alice").unwrap();
        assert_eq!(latest.unwrap().0, 30);
        assert!(!db.reading_rollup("alice").unwrap().contains_key("marked"));
        // What `summarize` is given.
        assert!(db.reading_place("art", "alice").unwrap().is_none());
        let ids = ["art".to_string()];
        assert!(db.reading_places(&ids, "alice").unwrap().is_empty());

        db.set_records_reading(true);
        assert_eq!(pct(&db), 100, "still stored");
    }

    #[test]
    fn an_agents_read_does_not_extend_a_persons_visit() {
        let mut db = db();
        for (source, id) in [("web", "w"), ("reader", "r")] {
            let v = db
                .history_record_open(id, 1_000, Some(source), "alice")
                .unwrap();
            let c = db
                .history_record_open(id, 1_500, Some("cli"), "alice")
                .unwrap();
            assert_eq!(c.id, v.id);
        }
        let rows = db.history_list(10, None, None, None).unwrap();
        assert!(rows.iter().all(|r| r.updated_at_unix == 1_000), "{rows:?}");
        // An answer written at 1200 is newer than her last look.
        assert_eq!(db.reading_last_website_open("alice").unwrap()["w"], 1_000);
        // Its own visit it does extend.
        let c = db
            .history_record_open("c", 1_000, Some("cli"), "alice")
            .unwrap();
        db.history_record_open("c", 1_500, Some("cli"), "alice")
            .unwrap();
        let rows = db.history_list(10, None, None, None).unwrap();
        let own = rows.iter().find(|r| r.id == c.id).unwrap();
        assert_eq!(own.updated_at_unix, 1_500);
    }

    #[test]
    fn reopening_keeps_the_scroll_percentage_where_no_reading_is_recorded() {
        let mut db = db();
        let v = db.history_record_open("art", 1_000, None, "alice").unwrap();
        db.history_update_scroll(v.id, 620, 1_000, 1_010).unwrap();
        db.history_record_open("art", 90_000, None, "alice")
            .unwrap();
        assert_eq!(
            db.reading_rollup("alice").unwrap()["art"].completion_pct,
            62
        );
        let latest = db.reading_latest_for_artifact("art", "alice").unwrap();
        assert_eq!(latest.unwrap().0, 62);
    }

    // invariant:19 reading state is per person
    #[test]
    fn a_place_never_shows_for_another_user() {
        let mut db = db();
        db.reading_turn(&turn_to("b", 600, &[("a", 0, 200, true)], 1_000))
            .unwrap();
        db.reading_mark("other", "alice", Some(ReadMark::Read), 1_000)
            .unwrap();
        let ids = ["art".to_string(), "other".to_string()];
        assert!(db.reading_place("art", "bob").unwrap().is_none());
        assert!(db.reading_places(&ids, "bob").unwrap().is_empty());
        assert!(db.reading_rollup("bob").unwrap().is_empty());
        assert!(db.reading_latest_for_ids(&ids, "bob").unwrap().is_empty());
        assert!(db.reading_last_web_open("bob").unwrap().is_empty());
        assert_eq!(db.reading_last_session("bob", 90_000).unwrap(), None);
        // Bob's own mark leaves alice's place alone.
        db.reading_mark("art", "bob", Some(ReadMark::Unread), 1_010)
            .unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!((p.mark, p.max_pct), (None, 60));
        assert_eq!(db.reading_places(&ids, "alice").unwrap().len(), 2);
    }

    #[test]
    fn purges_empty_the_places_and_retention_keeps_them() {
        let mut db = db();
        let turn = turn_to("b", 600, &[("a", 0, 200, true)], 1_000);
        db.reading_turn(&turn).unwrap();
        db.retention_prune(1_000_000, Some(10), None).unwrap();
        assert!(db.history_list(10, None, None, None).unwrap().is_empty());
        let roll = db.reading_rollup("alice").unwrap();
        assert_eq!(roll["art"].completion_pct, 60, "outlives its visits");
        assert_eq!(roll["art"].last_opened_unix, Some(1_000));
        db.history_purge().unwrap();
        assert!(db.reading_rollup("alice").unwrap().is_empty());
        db.reading_turn(&turn).unwrap();
        db.purge_kb_data().unwrap();
        assert!(db.reading_rollup("alice").unwrap().is_empty());
    }

    #[test]
    fn a_moved_document_keeps_its_place() {
        let mut db = db();
        db.reading_turn(&turn_to("b", 600, &[("a", 0, 200, true)], 1_000))
            .unwrap();
        // Left behind by an earlier file at the target path.
        db.reading_mark("new", "alice", Some(ReadMark::Unread), 900)
            .unwrap();
        let row = db
            .moves_insert_intent("art", "new", "a.html", "b.html", 1_100)
            .unwrap();
        db.cascade_relocate_doc("art", "new", "a.html", "b.html", row, 1_100)
            .unwrap();
        assert!(db.reading_place("art", "alice").unwrap().is_none());
        let p = db.reading_place("new", "alice").unwrap().unwrap();
        assert_eq!((p.mark, at(&p)), (None, (Some("b"), 60, 60)));
    }

    #[test]
    fn seen_answers_and_the_last_session() {
        let mut db = db();
        let ids = ["art".to_string()];
        db.reading_answers_seen(&ids, "alice", 500).unwrap();
        db.reading_answers_seen(&ids, "alice", 400).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(p.answers_seen_at, 500, "never goes back");
        assert!(
            !db.reading_rollup("alice").unwrap().contains_key("art"),
            "looking at comments is not reading"
        );

        const H: i64 = 3_600;
        let v = db
            .history_record_open("art", H, Some("web"), "alice")
            .unwrap();
        db.reading_set_active(v.id, 1, None, 2 * H).unwrap();
        db.history_record_open("art", 5 * H, Some("cli"), "alice")
            .unwrap();
        db.reading_open("art", "alice", 20 * H).unwrap();
        // The visit of an hour ago belongs to the current session.
        assert_eq!(
            db.reading_last_session("alice", 21 * H).unwrap(),
            Some(2 * H)
        );
        let web = db.reading_last_website_open("alice").unwrap();
        assert_eq!(web["art"], 2 * H, "the reader visit does not count here");
        assert_eq!(db.reading_last_web_open("alice").unwrap()["art"], 20 * H);
    }

    #[test]
    fn a_list_switch_on_the_whole_document_clears_a_contrary_document_mark() {
        use crate::lists::ReadState;
        let mut db = db();
        db.list_create("l_1", "L", None, false, 100).unwrap();
        db.list_entry_add(
            &nle("le_1", "l_1", "art", None),
            &PositionSpec::Last,
            "alice",
            100,
        )
        .unwrap();
        db.reading_mark("art", "alice", Some(ReadMark::Read), 100)
            .unwrap();
        db.list_entry_set_user_override("le_1", "alice", Some("unread"), 110)
            .unwrap();
        let roll = db.reading_rollup("alice").unwrap();
        assert_eq!(roll["art"].state, ReadState::Unread);
    }

    #[test]
    fn identity_backfill_moves_the_filled_places_to_the_operator() {
        let mut db = db();
        db.reading_mark("art", "", Some(ReadMark::Read), 100)
            .unwrap();
        db.identity_backfill("alice", 200).unwrap();
        let p = db.reading_place("art", "alice").unwrap().unwrap();
        assert_eq!(p.mark, Some(ReadMark::Read));
        assert!(db.reading_place("art", "").unwrap().is_none());
    }

    /// V0049 on a database that already holds rows: indexes change, rows do
    /// not, and the root index no longer lists the sessions without a root.
    #[test]
    fn v0049_reindexes_a_populated_volume_without_changing_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            embedded::migrations::runner()
                .set_target(refinery::Target::Version(48))
                .run(&mut conn)
                .unwrap();
            conn.execute_batch(
                "INSERT INTO sources (slug, path, added_at) VALUES ('src', '/tmp/src', 1);
                 INSERT INTO index_runs (id, source_slug, started_at, finished_at)
                 VALUES ('r-1', 'src', 10, 11), ('r-2', 'src', 20, 21);
                 INSERT INTO sessions (artifact_id, session_id, started_at, ended_at,
                                       message_count, source_relative, is_newest, root_session_id)
                 VALUES ('art-1', 'sid-1', 100, 200, 1, 'a.html', 1, NULL),
                        ('art-2', 'sid-2', 150, 160, 1, 'b.html', 1, 'sid-1');",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert!(schema_epoch() >= 49, "epoch is {}", schema_epoch());
        let index_sql = |name: &str| -> Option<String> {
            db.conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [name],
                    |r| r.get(0),
                )
                .optional()
                .unwrap()
        };
        for name in [
            "idx_sessions_parent",
            "idx_sessions_newest_started",
            "idx_sessions_newest_activity",
            "idx_session_files_target_artifact",
            "idx_runs_source_started",
        ] {
            assert!(index_sql(name).is_some(), "{name} must exist");
        }
        assert!(index_sql("idx_sessions_root")
            .unwrap()
            .contains("root_session_id IS NOT NULL"));
        assert_eq!(index_sql("idx_runs_source"), None, "superseded");

        let list = db
            .sessions_list(10, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.artifact_id.as_str()).collect();
        assert_eq!(ids, ["art-2", "art-1"]);
        assert_eq!(
            db.sessions_children_count(Some("sid-1"), None).unwrap(),
            1,
            "the rebuilt root index holds the rows that were there"
        );
        let runs: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM index_runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(runs, 2, "the migration itself deletes nothing");
    }

    #[test]
    fn v0054_keeps_where_a_session_was_copied_from() {
        use crate::sessions::links::fold_rows;
        let mut db = db();
        let old = session_row("art-old", "sid-old", 1_000);
        let new = session_row("art-new", "sid-new", 2_000);
        let mut again = session_row("art-again", "sid-new", 3_000);
        again.ended_at = 9_000;
        for r in [&old, &new] {
            db.sessions_upsert(r).unwrap();
        }
        let origin = |key: Option<&str>, n| OriginFacts {
            origin: Some(FileOrigin {
                kind: LinkKind::Way,
                harness: "claude".into(),
                session_id: "sid-old".into(),
                left_at: LeftAt {
                    message_key: key.map(str::to_string),
                    n,
                },
                proof: LinkProof::ToolPointer,
            }),
            first_message_key: Some("k1".into()),
            own_from_line: None,
        };
        db.sessions_set_origin("art-new", &origin(Some("k4"), Some(2)))
            .unwrap();
        // Read again without the point, then without anything at all.
        db.sessions_set_origin("art-new", &origin(None, None))
            .unwrap();
        db.sessions_set_origin("art-new", &OriginFacts::default())
            .unwrap();
        // The row written again, and a second capture that does not know.
        db.sessions_upsert(&new).unwrap();
        db.sessions_upsert(&again).unwrap();
        let rows = fold_rows(db.sessions_link_rows(&[]).unwrap());
        assert_eq!(
            rows.len(),
            2,
            "both ends, and the parent has no link itself"
        );
        let got = rows["sid-new"].facts.clone();
        assert_eq!(got, origin(Some("k4"), Some(2)));
        assert_eq!(rows["sid-old"].facts.origin, None);
        // A session of no link is read only when it is asked for.
        db.sessions_upsert(&session_row("art-3", "sid-3", 1))
            .unwrap();
        let asked = db.sessions_link_rows(&["sid-3".to_string()]).unwrap();
        assert!(asked.iter().any(|r| r.session_id == "sid-3"));
        assert_eq!(db.sessions_link_rows(&[]).unwrap().len(), 3);
        // The neighbours are those of the same folder that were still active.
        let near = |since, limit| db.sessions_link_neighbours("sid-new", since, limit);
        assert_eq!(near(0, 10).unwrap(), ["sid-old", "sid-3"]);
        assert!(near(1 << 40, 10).unwrap().is_empty());
        // The walk over every capture, page by page.
        let page = |after: &str| -> Vec<String> {
            let page = db.sessions_link_captures(after, 2).unwrap();
            page.into_iter().map(|(artifact, ..)| artifact).collect()
        };
        assert_eq!(page(""), ["art-3", "art-again"]);
        assert_eq!(page("art-again"), ["art-old"]);
    }

    #[test]
    fn v0055_keeps_what_a_session_shares_with_its_family() {
        let mut db = db();
        let new = session_row("art-new", "sid-new", 2_000);
        let mut again = session_row("art-again", "sid-new", 3_000);
        again.ended_at = 9_000;
        db.sessions_upsert(&session_row("art-old", "sid-old", 1_000))
            .unwrap();
        db.sessions_upsert(&new).unwrap();
        assert!(db.sessions_shared_parts().unwrap().is_empty());
        assert_eq!(db.sessions_set_shared("art-new", "[1,{}]").unwrap(), 1);
        // The row written again keeps it, and so does a later capture that was
        // not compared yet.
        db.sessions_upsert(&new).unwrap();
        db.sessions_upsert(&again).unwrap();
        let one = |newest: bool, text: &str| ("sid-new".to_string(), newest, text.to_string());
        assert_eq!(db.sessions_shared_parts().unwrap(), [one(false, "[1,{}]")]);
        db.sessions_set_shared("art-again", "[1,{\"common\":[]}]")
            .unwrap();
        let got = db.sessions_shared_parts().unwrap();
        assert_eq!(got[0], one(true, "[1,{\"common\":[]}]"), "newest first");
    }

    #[test]
    fn what_a_session_copied_is_in_the_sums_once() {
        let mut db = db();
        for (artifact, sid) in [("a", "old"), ("b", "way")] {
            db.sessions_upsert(&session_row(artifact, sid, 1_000))
                .unwrap();
        }
        let none = HashMap::new();
        let twice = Twice {
            files: 1,
            tokens: 2_345,
            commits: 1,
            active_secs: 100,
        };
        let twice = HashMap::from([("way".to_string(), twice)]);
        let sum = |t| db.sessions_projects_stats(&Default::default(), t).unwrap();
        let (all, once) = (sum(&none), sum(&twice));
        assert_eq!((all.len(), once.len()), (1, 1));
        let (all, once) = (&all[0], &once[0]);
        assert_eq!(all.count, once.count, "both are sessions");
        assert_eq!(once.token_total, all.token_total - 2_345);
        assert_eq!(once.edited_total, all.edited_total - 1);
        assert_eq!(once.commit_total, all.commit_total - 1);
        assert_eq!(once.active_secs_total, all.active_secs_total - 100);
        let folders = |t| db.sessions_folders(t).unwrap().remove(0);
        let (all, once) = (folders(&none), folders(&twice));
        assert_eq!(once.token_total, all.token_total - 2_345);
        assert_eq!(once.edited_total, all.edited_total - 1);
        assert_eq!(once.count, all.count);
        // More than it has itself takes nothing from another one.
        let twice = HashMap::from([(
            "way".to_string(),
            Twice {
                tokens: i64::MAX,
                ..Twice::default()
            },
        )]);
        assert_eq!(folders(&twice).token_total, 12_345);
        // Its own row is as it was.
        let own = db.sessions_get("way").unwrap().unwrap();
        assert_eq!(own.token_total, 12_345);
    }

    #[test]
    fn a_copy_is_looked_for_where_it_can_be_first() {
        let mut db = db();
        let mut add = |sid: &str, ended: i64, change: fn(&mut SessionRow)| {
            let mut row = session_row(&format!("art-{sid}"), sid, 1);
            row.ended_at = ended;
            change(&mut row);
            db.sessions_upsert(&row).unwrap();
        };
        add("me", 5_000, |_| {});
        add("far", 90_000, |_| {});
        add("near", 5_100, |_| {});
        add("begins-the-same", 70_000, |_| {});
        // One session in two parts is one, a helper and another tool are none.
        add("long", 80_000, |_| {});
        add("long-p02", 80_001, |r| {
            r.segment_of = Some("long".into());
            r.segment_idx = Some(2);
        });
        add("helper", 5_000, |r| {
            r.parent_session_id = Some("near".into());
            r.root_session_id = Some("near".into());
        });
        // A run that an agent started is a conversation.
        add("run", 5_050, |r| r.parent_session_id = Some("near".into()));
        add("other-tool", 5_000, |r| r.harness = "omp".into());
        add("elsewhere", 5_000, |r| r.cwd = Some("/work/other".into()));
        for sid in ["me", "begins-the-same"] {
            let facts = OriginFacts {
                first_message_key: Some("k1".into()),
                ..OriginFacts::default()
            };
            let artifact = format!("art-{sid}");
            db.sessions_set_origin(&artifact, &facts).unwrap();
        }
        let near = |limit| db.sessions_link_neighbours("me", 0, limit).unwrap();
        assert_eq!(near(10), ["begins-the-same", "run", "near", "long", "far"]);
        assert_eq!(near(2), ["begins-the-same", "run"]);
    }

    #[test]
    fn v0048_adds_columns_and_index() {
        let db = db();
        for col in ["continued_from_harness", "continued_from_session_id"] {
            let n: i64 = db
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name = ?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "column {col} must exist");
        }
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_sessions_continued_from'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn v0047_adds_columns_and_index() {
        let db = db();
        for col in ["parent_session_id", "root_session_id", "project_slug"] {
            let n: i64 = db
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('sessions') WHERE name = ?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "column {col} must exist");
        }
        let n: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_sessions_root'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "idx_sessions_root must exist");
        let unique: i64 = db
            .conn
            .query_row(
                "SELECT `unique` FROM pragma_index_list('sessions') WHERE name = 'idx_sessions_root'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unique, 0, "root index must be non-unique");
        assert!(schema_epoch() >= 47, "epoch is {}", schema_epoch());
    }

    #[test]
    fn sessions_backfill_tree_fills_only_nulls() {
        let mut db = db();
        let mut omp = session_row("bf-1", "sid-bf-1", 1_700_000_000);
        omp.harness = "omp".to_string();
        db.sessions_upsert(&omp).unwrap();
        // Segment part: matches via segment_of.
        let mut part = session_row("bf-2", "sid-bf-2", 1_700_000_100);
        part.harness = "omp".to_string();
        part.segment_of = Some("sid-bf-1".to_string());
        db.sessions_upsert(&part).unwrap();
        // Non-omp row: never touched.
        let cl = session_row("bf-3", "sid-bf-3", 1_700_000_200);
        db.sessions_upsert(&cl).unwrap();
        // Pre-filled omp row: never overwritten.
        let mut full = session_row("bf-4", "sid-bf-4", 1_700_000_300);
        full.harness = "omp".to_string();
        full.parent_session_id = Some("keep".to_string());
        db.sessions_upsert(&full).unwrap();

        let items = vec![
            (
                "sid-bf-1".to_string(),
                Some("par1".to_string()),
                Some("root1".to_string()),
                Some("my-proj".to_string()),
            ),
            (
                "sid-bf-4".to_string(),
                Some("new".to_string()),
                Some("newroot".to_string()),
                Some("newproj".to_string()),
            ),
            (
                "sid-bf-3".to_string(),
                Some("x".to_string()),
                Some("y".to_string()),
                None,
            ),
            ("sid-missing".to_string(), Some("a".to_string()), None, None),
        ];
        // Dry-run writes nothing.
        let (would, changed, unmatched) = db.sessions_backfill_tree(false, &items).unwrap();
        // Exact: the two sid-bf-1 rows (main + segment part) and the
        // partially-filled sid-bf-4 row can change; sid-bf-3 (non-omp) and
        // sid-missing match nothing, so both count as unmatched.
        assert_eq!(would, 3, "would={would}");
        assert_eq!(changed, 0);
        assert_eq!(unmatched, 2);
        let got = db.sessions_get("sid-bf-1").unwrap().unwrap();
        assert_eq!(got.parent_session_id, None);
        // Apply fills NULLs on session_id and segment_of parts.
        let (would, changed, unmatched) = db.sessions_backfill_tree(true, &items).unwrap();
        assert_eq!(would, 3);
        assert_eq!(changed, 3);
        assert_eq!(unmatched, 2);
        let got = db.sessions_get("sid-bf-1").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("par1"));
        let got = db.sessions_get("sid-bf-2").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("par1"));
        // Pre-filled kept; non-omp untouched.
        let got = db.sessions_get("sid-bf-4").unwrap().unwrap();
        assert_eq!(got.parent_session_id.as_deref(), Some("keep"));
        let got = db.sessions_get("sid-bf-3").unwrap().unwrap();
        assert_eq!(got.parent_session_id, None);
        // Second apply is a no-op (0,0).
        let (would, changed, _) = db.sessions_backfill_tree(true, &items).unwrap();
        assert_eq!((would, changed), (0, 0));
    }

    #[test]
    fn sessions_upsert_round_trips_evidence_json() {
        let mut db = db();
        let body = r#"{"v":1,"checks":[],"checks_total":0,"edit_count":1,"edits_ignored":0}"#;
        let mut r = session_row("ev-1", "sid-ev-1", 1_700_000_000);
        r.evidence_json = Some(body.to_string());
        db.sessions_upsert(&r).unwrap();
        let got = db.sessions_get("sid-ev-1").unwrap().unwrap();
        assert_eq!(got.evidence_json.as_deref(), Some(body));
        // Every reader that maps a session row carries it.
        let many = db.sessions_get_many(&["sid-ev-1".to_string()]).unwrap();
        assert_eq!(many[0].evidence_json.as_deref(), Some(body));
        let by_art = db
            .sessions_get_by_artifact_ids(&["ev-1".to_string()])
            .unwrap();
        assert_eq!(by_art[0].evidence_json.as_deref(), Some(body));
        let listed = db
            .sessions_list(100, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(listed[0].evidence_json.as_deref(), Some(body));
        // A re-capture rewrites it, and a re-extraction to NULL clears it.
        r.evidence_json = None;
        db.sessions_upsert(&r).unwrap();
        assert_eq!(
            db.sessions_get("sid-ev-1").unwrap().unwrap().evidence_json,
            None
        );
    }

    // invariant:11 evidence is surfaced, never a sort key
    #[test]
    fn sessions_list_order_ignores_evidence() {
        let mut db = db();
        let failing = r#"{"v":1,"checks":[{"seq":9,"runners":["cargo-test"],"label":"cargo test","cmd":"cargo test","outcome":"fail"}],"checks_total":1,"edit_count":1,"edits_ignored":0,"last_edit_seq":3}"#;
        let verified = r#"{"v":1,"checks":[{"seq":9,"runners":["cargo-test"],"label":"cargo test","cmd":"cargo test","outcome":"pass"}],"checks_total":1,"edit_count":1,"edits_ignored":0,"last_edit_seq":3}"#;
        let mut older = session_row("ev-old", "sid-ev-old", 1_700_000_000);
        older.evidence_json = Some(verified.to_string());
        let mut newer = session_row("ev-new", "sid-ev-new", 1_700_100_000);
        newer.evidence_json = Some(failing.to_string());
        let mut none = session_row("ev-mid", "sid-ev-mid", 1_700_050_000);
        none.evidence_json = None;
        for r in [&older, &newer, &none] {
            db.sessions_upsert(r).unwrap();
        }
        let ids: Vec<String> = db
            .sessions_list(100, None, None, None, None, &Default::default(), &[], &[])
            .unwrap()
            .into_iter()
            .map(|r| r.session_id)
            .collect();
        assert_eq!(
            ids,
            ["sid-ev-new", "sid-ev-mid", "sid-ev-old"],
            "list order is started_at descending whatever the verdicts are"
        );
    }

    #[test]
    fn segmented_upsert_roundtrips_and_keeps_one_newest_per_session_id() {
        let db = seg_fixture();
        let p2 = db.sessions_get("chain-x-p02").unwrap().unwrap();
        assert_eq!(p2.artifact_id, "cx-2", "the newest capture of part 2");
        assert_eq!(p2.segment_of.as_deref(), Some("chain-x"));
        assert_eq!(p2.segment_idx, Some(2));
        let p1 = db.sessions_get("chain-x").unwrap().unwrap();
        assert_eq!((p1.segment_of, p1.segment_idx), (None, None));
        // The partial UNIQUE index holds: exactly one flagged row per id.
        let bad: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM (SELECT session_id FROM sessions \
                  GROUP BY session_id HAVING SUM(is_newest) <> 1)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bad, 0);
        // A re-capture that changes nothing but the chain link rewrites it.
        let mut again = seg_part(
            "cx-3",
            "chain-x-p03",
            1_700_003_000,
            Some("chain-x"),
            Some(3),
        );
        again.segment_idx = Some(4);
        let mut db = db;
        db.sessions_upsert(&again).unwrap();
        assert_eq!(
            db.sessions_get("chain-x-p03").unwrap().unwrap().segment_idx,
            Some(4)
        );
    }

    #[test]
    fn a_set_of_sessions_filters_the_list_and_keeps_its_order() {
        let mut db = seg_fixture();
        let mut child = session_row("art-kid", "solo-kid", 1_700_009_000);
        child.root_session_id = Some("solo".into());
        db.sessions_upsert(&child).unwrap();
        let list = |only: Option<&[&str]>, logical: bool, roots: bool| -> Vec<String> {
            let only: Option<Vec<String>> = only.map(|o| o.iter().map(|s| s.to_string()).collect());
            db.sessions_list_of(
                only.as_deref(),
                100,
                None,
                None,
                None,
                None,
                &[],
                &Default::default(),
                &[],
                &[],
                logical,
                roots,
            )
            .unwrap()
            .into_iter()
            .map(|r| r.session_id)
            .collect()
        };
        let both: &[&str] = &["chain-x", "solo"];
        // A segmented conversation is found by its raw id, once, by its last part.
        assert_eq!(list(Some(&["chain-x"]), true, true), ["chain-x-p03"]);
        // A subagent comes with its root, and only where subagents are listed.
        assert_eq!(list(Some(&["solo"]), true, true), ["solo"]);
        assert_eq!(list(Some(&["solo"]), true, false), ["solo-kid", "solo"]);
        // The order is that of the whole list, not of the set.
        assert_eq!(list(Some(both), false, false), list(None, false, false));
        let back: &[&str] = &["solo", "chain-x"];
        assert_eq!(list(Some(back), true, true), list(Some(both), true, true));
        // An empty set is no rows, not every row.
        assert!(list(Some(&[]), false, false).is_empty());
    }

    /// `q` also finds the sessions a caller knows under another name, all parts
    /// of each, and still those it finds by the row itself.
    #[test]
    fn a_name_kept_elsewhere_widens_the_keyword_and_nothing_else() {
        let db = seg_fixture();
        let list = |q: Option<&str>, named: &[&str]| -> Vec<String> {
            let named: Vec<String> = named.iter().map(|s| s.to_string()).collect();
            let project = Default::default();
            let rows = db.sessions_list_of(
                None,
                100,
                None,
                None,
                None,
                q,
                &named,
                &project,
                &[],
                &[],
                false,
                true,
            );
            let mut ids: Vec<String> = rows.unwrap().into_iter().map(|r| r.session_id).collect();
            ids.sort();
            ids
        };
        let q = Some("no row says this");
        assert!(list(q, &[]).is_empty());
        let parts = ["chain-x", "chain-x-p02", "chain-x-p03"];
        assert_eq!(list(q, &["chain-x"]), parts);
        // Without a keyword there is nothing to widen.
        assert_eq!(list(None, &["chain-x"]), list(None, &[]));
    }

    #[test]
    fn list_shows_every_part_once_and_collapse_logical_keeps_the_last() {
        let db = seg_fixture();
        let ids = |rows: Vec<SessionRow>| -> Vec<String> {
            rows.into_iter().map(|r| r.session_id).collect()
        };
        let all = db
            .sessions_list(100, None, None, None, None, &Default::default(), &[], &[])
            .unwrap();
        assert_eq!(
            ids(all),
            ["chain-x-p03", "solo", "chain-x-p02", "chain-x"],
            "default: every part is its own row, each exactly once (the stale capture never lists)"
        );
        let collapsed = db
            .sessions_list_with(
                100,
                None,
                None,
                None,
                None,
                &Default::default(),
                &[],
                &[],
                true,
                false,
            )
            .unwrap();
        assert_eq!(
            ids(collapsed),
            ["chain-x-p03", "solo"],
            "collapse=logical keeps only the LAST part of each chain"
        );
        // The keyset cursor stays coherent over the collapsed set.
        let page1 = db
            .sessions_list_with(
                1,
                None,
                None,
                None,
                None,
                &Default::default(),
                &[],
                &[],
                true,
                false,
            )
            .unwrap();
        assert_eq!(page1.len(), 1);
        let page2 = db
            .sessions_list_with(
                1,
                Some(page1[0].started_at),
                Some(page1[0].artifact_id.clone()),
                None,
                None,
                &Default::default(),
                &[],
                &[],
                true,
                false,
            )
            .unwrap();
        assert_eq!(ids(page2), ["solo"]);
    }

    #[test]
    fn chain_and_segment_counts_are_derived_at_read_time() {
        let mut db = seg_fixture();
        assert_eq!(
            db.sessions_segment_counts(&["chain-x".into(), "solo".into(), "ghost".into()])
                .unwrap(),
            vec![("chain-x".to_string(), 3), ("solo".to_string(), 1)],
            "the stale capture of part 2 is not a 4th part"
        );
        let ids = |db: &Db, sid: &str| -> Vec<(String, i64)> {
            db.sessions_chain(sid)
                .unwrap()
                .into_iter()
                .map(|p| (p.session_id, p.idx))
                .collect()
        };
        let want = vec![
            ("chain-x".to_string(), 1),
            ("chain-x-p02".to_string(), 2),
            ("chain-x-p03".to_string(), 3),
        ];
        assert_eq!(ids(&db, "chain-x"), want, "from the raw id");
        assert_eq!(ids(&db, "chain-x-p02"), want, "from any part id");
        assert_eq!(ids(&db, "solo"), vec![("solo".to_string(), 1)]);
        assert!(ids(&db, "ghost").is_empty());
        // Part 1 deleted (a re-plan): the raw id still resolves the parts.
        db.sessions_delete("cx-1").unwrap();
        assert_eq!(
            ids(&db, "chain-x"),
            vec![
                ("chain-x-p02".to_string(), 2),
                ("chain-x-p03".to_string(), 3)
            ]
        );
    }

    /// Every session each `?project=` value keeps, read three ways: the SQL of
    /// the list, the same rule in Rust, and the count its own card shows.
    #[test]
    fn what_the_project_list_counts_is_what_its_filter_lists() {
        use crate::sessions::{CorpusProjects, ProjectDef, ProjectRule};
        let mut db = db();
        let mut put = |sid: &str, key: Option<&str>, root: &str, cwd: &str, slug: Option<&str>| {
            let mut r = session_row(sid, sid, 1_000);
            r.project_key = key.map(str::to_string);
            r.repo_root = (!root.is_empty()).then(|| root.to_string());
            r.cwd = (!cwd.is_empty()).then(|| cwd.to_string());
            r.project_slug = slug.map(str::to_string);
            r.title = Some(format!("asked in {sid}"));
            db.sessions_upsert(&r).unwrap();
        };
        // One repository: its main checkout and two working copies.
        put("main", Some("-w-kb"), "/w/kb", "/w/kb/web", Some("kb"));
        put("tell", Some("-t-tell"), "", "/t/tell", Some("kb"));
        put("see", Some("-t-see"), "/t/see", "/t/see", Some("kb"));
        // Captured before there were slugs: by its key, and by its directory.
        put("old-key", Some("-t-tell"), "/t/tell", "/t/tell/x", None);
        put("old-dir", Some("-other"), "/other", "/t/see", None);
        // Slugs that name nothing.
        put("odd", Some("-t-tell"), "", "/t/tell", Some("--"));
        put("odd-alone", Some("-t-odd"), "", "/t/odd", Some(""));
        // Another repository, a folder of none, one without a key, no facts.
        put(
            "notes",
            Some("-w-notes"),
            "/w/notes",
            "/w/notes",
            Some("notes"),
        );
        put("plain", Some("-t-plain"), "", "/t/plain", None);
        put("no-key", None, "", "/t/nokey", None);
        put("nothing", None, "", "", None);
        // Declared: by its root, by a root that another one holds first, and a
        // copy outside the roots that has the declared name as its slug.
        put(
            "acme",
            Some("-d-acme-x"),
            "/d/acme/x",
            "/d/acme",
            Some("kb"),
        );
        put("inner", Some("-d-acme-in"), "/d/acme/in", "", None);
        put("acme-copy", Some("-t-a_c"), "", "/t/a_c", Some("acme"));
        put("near", Some("-d-acmes"), "", "/d/acmes", None);
        // A later capture of a session replaces it in every count.
        let mut again = session_row("tell-2", "tell", 2_000);
        again.project_key = Some("-t-tell".into());
        again.repo_root = None;
        again.cwd = Some("/t/tell".into());
        db.sessions_upsert(&again).unwrap();

        let def = |id: &str, root: &str| ProjectDef {
            id: id.into(),
            label: format!("The {id}"),
            roots: vec![root.into()],
            kb: None,
            code_url: None,
            code_repo: None,
            corpora: Vec::new(),
            public: false,
        };
        let known = CorpusProjects::from_rows(db.sessions_project_rows().unwrap());
        let known = vec![std::sync::Arc::new(known)];
        let rules = [
            ProjectRule::default(),
            ProjectRule::new(vec![], known.clone()),
            ProjectRule::new(
                vec![def("a-in", "/d/acme/in"), def("acme", "/d/acme/*")],
                known,
            ),
        ];
        let list = |filter: &crate::sessions::ProjectFilter| -> Vec<SessionRow> {
            db.sessions_list(100, None, None, None, None, filter, &[], &[])
                .unwrap()
        };
        let ids = |rows: &[SessionRow]| {
            let mut ids: Vec<String> = rows.iter().map(|r| r.session_id.clone()).collect();
            ids.sort();
            ids
        };
        let every = list(&Default::default());
        assert_eq!(every.len(), 15);
        for (n, rule) in rules.iter().enumerate() {
            let cards = db.sessions_projects_stats(rule, &HashMap::new()).unwrap();
            let shown: i64 = cards.iter().map(|c| c.count).sum();
            assert_eq!(shown, 14, "rule {n}: all but the one without facts");
            for card in &cards {
                let id = &card.project.id;
                let rows = list(&rule.filter(id));
                assert_eq!(rows.len() as i64, card.count, "rule {n}: {id}");
                for r in &rows {
                    let project = rule.project_of(r.project_facts());
                    assert_eq!(project.as_ref(), Some(&card.project), "rule {n}: {id}");
                }
            }
            // The two forms of the filter, for old links and unknown names too.
            let keys = every.iter().filter_map(|r| r.project_facts().raw_key());
            let more = ["kb", "acme", "a-in", "--", "%", "_", "gone"];
            for asked in keys.chain(more) {
                let filter = rule.filter(asked);
                let kept: Vec<SessionRow> = every
                    .iter()
                    .filter(|r| filter.matches(r.project_facts()))
                    .cloned()
                    .collect();
                assert_eq!(ids(&list(&filter)), ids(&kept), "rule {n}: {asked}");
            }
            // The same of a search, for every name a list shows.
            let shown = cards.iter().map(|c| c.project.label.as_str());
            let keys = every.iter().filter_map(|r| r.project_facts().raw_key());
            let more = ["kb", "acme", "tell", "see", "other", "%", "_", "gone", "/"];
            for asked in shown.chain(keys).chain(more) {
                let filter = rule.asked(asked);
                let kept: Vec<SessionRow> = every
                    .iter()
                    .filter(|r| filter.matches(r.project_facts()))
                    .cloned()
                    .collect();
                assert_eq!(ids(&list(&filter)), ids(&kept), "rule {n}: {asked}");
            }
            for card in &cards {
                let rows = ids(&list(&rule.asked(&card.project.label)));
                let own = ids(&list(&rule.filter(&card.project.id)));
                assert!(own.iter().all(|id| rows.contains(id)), "rule {n}: {own:?}");
            }
        }
        // Without a slug a list shows the folder, and the folder is accepted.
        assert_eq!(ids(&list(&rules[1].filter("plain"))), [""; 0]);
        assert_eq!(ids(&list(&rules[1].asked("plain"))), ["plain"]);
        assert_eq!(ids(&list(&rules[1].asked("nokey"))), ["no-key"]);
        assert_eq!(ids(&list(&rules[1].asked("tell"))), [""; 0], "it is kb");
        let acme = ids(&list(&rules[2].asked("The acme")));
        assert_eq!(acme, ["acme", "acme-copy"]);

        let kb = |rule: &ProjectRule| ids(&list(&rule.filter("kb")));
        assert_eq!(
            kb(&rules[1]),
            ["acme", "main", "odd", "old-dir", "old-key", "see", "tell"]
        );
        assert_eq!(
            kb(&rules[2]),
            ["main", "odd", "old-dir", "old-key", "see", "tell"]
        );
        assert_eq!(ids(&list(&rules[2].filter("acme"))), ["acme", "acme-copy"]);
        // An address from before the rule: this folder and no other.
        let old_link = ids(&list(&rules[1].filter("-t-tell")));
        assert_eq!(old_link, ["odd", "old-key", "tell"]);

        // The figures of a project come from the same sessions.
        let research = |sid: &str, aid: &str| SessionResearchRow {
            artifact_id_session: aid.into(),
            session_id: sid.into(),
            seq: 0,
            kind: "kb_search".into(),
            query: "same question".into(),
        };
        for (sid, aid) in [("main", "main"), ("tell", "tell-2"), ("notes", "notes")] {
            db.session_research_replace(aid, &[research(sid, aid)])
                .unwrap();
        }
        let filter = rules[2].filter("kb");
        let asked = db.sessions_research_rollup(&filter, &[]).unwrap();
        let folders: Vec<&str> = asked.iter().map(|r| r.cwd.as_str()).collect();
        assert_eq!(folders, ["/t/tell", "/w/kb/web"]);
        let funnel = db.sessions_funnel_counts(None, &filter, &[]).unwrap();
        assert_eq!((funnel.searched_events, funnel.searched_sessions), (2, 2));
    }

    /// The parts of one session can have run in two working copies, and it is
    /// still one session of the project.
    #[test]
    fn a_session_whose_parts_ran_in_two_working_copies_counts_once() {
        let mut db = db();
        for (aid, sid, cwd, errors) in [
            ("p1", "chain", "/w/kb", 1),
            ("p2", "chain-p02", "/t/tell", 2),
        ] {
            let mut r = session_row(aid, sid, 1_000);
            r.project_key = Some(cwd.replace('/', "-"));
            r.repo_root = None;
            r.cwd = Some(cwd.into());
            r.project_slug = Some("kb".into());
            r.error_count = errors;
            r.segment_of = (sid != "chain").then(|| "chain".to_string());
            db.sessions_upsert(&r).unwrap();
        }
        let cards = db
            .sessions_projects_stats(&Default::default(), &HashMap::new())
            .unwrap();
        assert_eq!(cards.len(), 1);
        let kb = &cards[0];
        assert_eq!((kb.project.id.as_str(), kb.count), ("kb", 1));
        assert_eq!((kb.error_sessions, kb.commit_total), (1, 2));
        assert_eq!(kb.harness_mix.get("claude"), Some(&1));
    }

    // invariant:11 segmented chain: logical counts once, events sum
    #[test]
    fn every_session_counting_reader_counts_a_chain_once_and_sums_events() {
        let db = seg_fixture();
        // Folder facet: 2 logical sessions in the one cwd; edited totals are
        // the SUM over the 4 newest captures (disjoint slices).
        let folders = db.sessions_folders(&HashMap::new()).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].count, 2, "chain-x counts once");
        assert_eq!(folders[0].edited_total, 4 * 2);
        assert_eq!(folders[0].token_total, 4 * 12_345);
        // Projects home.
        let proj = db
            .sessions_projects_stats(&Default::default(), &HashMap::new())
            .unwrap();
        assert_eq!(proj.len(), 1);
        assert_eq!(proj[0].count, 2);
        assert_eq!(
            proj[0].error_sessions, 2,
            "two LOGICAL sessions had errors, not four parts"
        );
        assert_eq!(proj[0].commit_total, 4);
        assert_eq!(proj[0].token_total, 4 * 12_345);
        assert_eq!(proj[0].active_secs_total, 4 * 300);
        assert_eq!(proj[0].harness_mix.len(), 1);
        assert_eq!(proj[0].harness_mix.values().sum::<i64>(), 2);
        // Research rollup: 4 events, 2 logical sessions; the stale capture's
        // query never appears.
        let roll = db
            .sessions_research_rollup(&Default::default(), &[])
            .unwrap();
        assert_eq!(roll.len(), 1, "{roll:?}");
        assert_eq!(
            (roll[0].query.as_str(), roll[0].count, roll[0].sessions),
            ("alpha", 4, 2)
        );
        // Funnel: events sum across parts, sessions count logically.
        let f = db
            .sessions_funnel_counts(None, &Default::default(), &[])
            .unwrap();
        assert_eq!((f.searched_events, f.searched_sessions), (4, 2));
        assert_eq!((f.opened_events, f.opened_sessions), (8, 2));
        assert_eq!((f.edited_events, f.edited_sessions), (1, 2));
        assert_eq!((f.committed_events, f.committed_sessions), (4, 2));
        // The funnel's `commented` input: one row per logical session.
        let mut touched = db.session_files_in_folder(None).unwrap();
        touched.sort();
        assert_eq!(
            touched,
            vec![
                (
                    "chain-x".to_string(),
                    "docs".to_string(),
                    "art-shared".to_string()
                ),
                (
                    "solo".to_string(),
                    "docs".to_string(),
                    "art-shared".to_string()
                ),
            ]
        );
        // Recall coverage keeps one row per capture but names the logical id.
        let cov = db.sessions_recall_coverage(0).unwrap();
        assert_eq!(cov.len(), 4);
        assert_eq!(
            cov.iter().filter(|r| r.logical_id == "chain-x").count(),
            3,
            "all three parts carry the chain's raw id as their logical id"
        );
    }

    #[test]
    fn per_session_child_reads_stay_scoped_to_one_part() {
        let db = seg_fixture();
        // for_session reads never join on the chain: each part reads its own
        // newest capture's rows, once.
        assert_eq!(
            db.session_commits_for_session("chain-x-p02").unwrap().len(),
            1
        );
        assert_eq!(
            db.session_files_for_session("chain-x-p02").unwrap().len(),
            3
        );
        let research = db.session_research_for_session("chain-x-p02").unwrap();
        assert_eq!(
            research
                .iter()
                .map(|r| r.query.as_str())
                .collect::<Vec<_>>(),
            ["alpha"],
            "the stale capture's `stale-only` row is invisible"
        );
        assert_eq!(db.session_commits_for_session("chain-x").unwrap().len(), 1);
    }

    #[test]
    fn by_commit_resolves_a_trailer_sid_to_the_part_that_holds_the_commit() {
        let db = seg_fixture();
        let hits = db.session_commits_by_sha_prefix("cafe0003").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].commit.session_id, "chain-x-p03");
        // A `Kb-Session:` trailer carries the RAW id; the match names it.
        assert_eq!(hits[0].segment_of.as_deref(), Some("chain-x"));
        // Part 1's own commit carries no chain link.
        let first = db.session_commits_by_sha_prefix("cafe0001").unwrap();
        assert_eq!(first[0].commit.session_id, "chain-x");
        assert_eq!(first[0].segment_of, None);
    }

    #[test]
    fn a_live_serve_stamped_with_the_raw_id_is_covered_by_a_part_capture() {
        let mut db = seg_fixture();
        let serve = |memory_id: &str, pos: u32| ServedRecallRow {
            memory_kb: "notes".into(),
            memory_id: memory_id.into(),
            pos,
            title: "t".into(),
            injected_chars: 1,
            served_at: 1_700_002_100,
        };
        // READ-time coverage: the capture of part 2 lands FIRST, the serve
        // (raw id) arrives after it.
        db.memory_recalls_replace(
            "cx-2",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "chain-x-p02",
                "t-1",
                Some(1_700_002_100),
                "cx-2",
            )],
        )
        .unwrap();
        db.memory_recalls_append(
            "chain-x",
            &[serve("aaaaaaaaaaaa", 1), serve("bbbbbbbbbbbb", 2)],
        )
        .unwrap();
        let raw_view = db.memory_recalls_for_session("chain-x").unwrap();
        let served: Vec<&str> = raw_view
            .iter()
            .filter(|r| r.artifact_id.starts_with("served-"))
            .map(|r| r.memory_id.as_str())
            .collect();
        assert_eq!(
            served,
            ["bbbbbbbbbbbb"],
            "the serve the part-2 capture covers is NOT counted twice; the uncovered one stays"
        );
        let part_view = db.memory_recalls_for_session("chain-x-p02").unwrap();
        assert_eq!(part_view.len(), 1);
        assert_eq!(part_view[0].artifact_id, "cx-2");
        // WRITE-time retire: a serve already in the ledger is retired by the
        // capture that covers it.
        db.memory_recalls_append("chain-x", &[serve("cccccccccccc", 3)])
            .unwrap();
        let raw_n = |db: &Db, mem: &str| -> i64 {
            db.conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_recalls \
                     WHERE memory_id = ?1 AND artifact_id LIKE 'served-%'",
                    params![mem],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(raw_n(&db, "cccccccccccc"), 1);
        db.memory_recalls_replace(
            "cx-3",
            &[memory_recall_row(
                "notes",
                "cccccccccccc",
                "chain-x-p03",
                "t-3",
                Some(1_700_002_100),
                "cx-3",
            )],
        )
        .unwrap();
        assert_eq!(
            raw_n(&db, "cccccccccccc"),
            0,
            "the part's capture retired the raw-id serve"
        );
        // Serve rows survive while ANY part remains, and go with the last.
        assert_eq!(raw_n(&db, "bbbbbbbbbbbb"), 1);
        db.sessions_delete("cx-1").unwrap();
        db.sessions_delete("cx-2").unwrap();
        db.sessions_delete("cx-2-old").unwrap();
        assert_eq!(
            raw_n(&db, "bbbbbbbbbbbb"),
            1,
            "part 3 still holds the chain"
        );
        db.sessions_delete("cx-3").unwrap();
        assert_eq!(
            raw_n(&db, "bbbbbbbbbbbb"),
            0,
            "the last part's delete reclaims the raw-id serves"
        );
    }

    #[test]
    fn memory_recalled_by_and_session_ledger_are_unchanged_for_unsegmented_sessions() {
        // The widening is read-side and only fires with a chain: with none,
        // `served_uncovered_pred` is exactly the pre-V0045 predicate, so an
        // ordinary session's decomposition is byte-identical.
        let mut db = db();
        db.sessions_upsert(&session_row("cap-1", "sid-a", 1_700_000_000))
            .unwrap();
        db.memory_recalls_replace(
            "cap-1",
            &[memory_recall_row(
                "notes",
                "aaaaaaaaaaaa",
                "sid-a",
                "t-1",
                Some(100),
                "cap-1",
            )],
        )
        .unwrap();
        db.memory_recalls_append(
            "sid-a",
            &[
                ServedRecallRow {
                    memory_kb: "notes".into(),
                    memory_id: "aaaaaaaaaaaa".into(),
                    pos: 1,
                    title: "t".into(),
                    injected_chars: 1,
                    served_at: 150,
                },
                ServedRecallRow {
                    memory_kb: "notes".into(),
                    memory_id: "zzzzzzzzzzzz".into(),
                    pos: 2,
                    title: "t".into(),
                    injected_chars: 1,
                    served_at: 150,
                },
            ],
        )
        .unwrap();
        let rows = db.memory_recalls_for_session("sid-a").unwrap();
        let mut got: Vec<(String, String)> = rows
            .iter()
            .map(|r| (r.memory_id.clone(), r.artifact_id.clone()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("aaaaaaaaaaaa".to_string(), "cap-1".to_string()),
                ("zzzzzzzzzzzz".to_string(), "served-sid-a-150-2".to_string()),
            ]
        );
    }

    #[test]
    fn cascade_relocate_keeps_the_segment_columns() {
        let mut db = seg_fixture();
        let mid = db
            .moves_insert_intent("cx-3", "cx-3-moved", "old.html", "new.html", 1_000)
            .unwrap();
        db.cascade_relocate_doc("cx-3", "cx-3-moved", "old.html", "new.html", mid, 1_001)
            .unwrap();
        let p3 = db.sessions_get("chain-x-p03").unwrap().unwrap();
        assert_eq!(p3.artifact_id, "cx-3-moved");
        assert_eq!(
            (p3.segment_of.as_deref(), p3.segment_idx),
            (Some("chain-x"), Some(3))
        );
        assert_eq!(
            db.sessions_segment_counts(&["chain-x".into()]).unwrap()[0].1,
            3
        );
    }

    #[test]
    fn cascade_delete_of_the_last_part_reclaims_raw_id_serves() {
        let mut db = db();
        db.sessions_upsert(&seg_part(
            "only-p02",
            "ch-p02",
            1_700_000_000,
            Some("ch"),
            Some(2),
        ))
        .unwrap();
        db.memory_recalls_append(
            "ch",
            &[ServedRecallRow {
                memory_kb: "notes".into(),
                memory_id: "aaaaaaaaaaaa".into(),
                pos: 1,
                title: "t".into(),
                injected_chars: 1,
                served_at: 1,
            }],
        )
        .unwrap();
        let n = |db: &Db| -> i64 {
            db.conn
                .query_row("SELECT COUNT(*) FROM memory_recalls", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(n(&db), 1);
        db.cascade_delete_doc("only-p02", crate::cascade::CascadeMode::Full)
            .unwrap();
        assert_eq!(
            n(&db),
            0,
            "the chain's last part is gone, so are its raw-id serves"
        );
    }

    mod migration_checksums {
        use super::*;

        /// The JSON shape of `tests/fixtures/migrations.checksums.json`: one row per
        /// migration EMBEDDED in this binary. `version` is i32 to match refinery's
        /// `Migration::version()`.
        #[derive(Debug, serde::Serialize, serde::Deserialize, PartialEq)]
        struct MigrationChecksumRow {
            version: i32,
            name: String,
            checksum: String,
        }

        fn embedded_checksums() -> Vec<MigrationChecksumRow> {
            let mut rows: Vec<MigrationChecksumRow> = embedded::migrations::runner()
                .get_migrations()
                .iter()
                .map(|m| MigrationChecksumRow {
                    version: m.version(),
                    name: m.name().to_string(),
                    checksum: m.checksum().to_string(),
                })
                .collect();
            rows.sort_by_key(|r| r.version);
            rows
        }

        const MIGRATIONS_CHECKSUMS_GOLDEN: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/migrations.checksums.json"
        ));

        /// Refinery's checksum hashes a migration's name, version and full SQL, and
        /// with `abort_divergent` at its default an edited applied migration makes
        /// every volume that applied it refuse to boot. This has happened: kb-core's
        /// V0035 and V0036 were each edited in place shortly after being added,
        /// before the public import, and kb-code hit the same class with its V3 in
        /// the public scrub (V72-B1). This golden pins the (version, name, checksum)
        /// of every embedded migration, so the edit fails here, in the PR that makes
        /// it, instead of on a deployed volume. It needs no database.
        // invariant:2 an applied kb-core migration's bytes never change (refinery abort_divergent)
        #[test]
        fn every_embedded_migration_checksum_matches_the_golden() {
            let actual = serde_json::to_string_pretty(&embedded_checksums()).expect("serialize");
            assert!(
                actual.trim_end() == MIGRATIONS_CHECKSUMS_GOLDEN.trim_end(),
                "kb-core's embedded migrations no longer match \
                 crates/kb-core/tests/fixtures/migrations.checksums.json.\n\
                 Either an APPLIED migration's content or name changed, or a migration was \
                 added without its golden row. A changed EXISTING row means every volume that \
                 already applied that migration refuses to boot (refinery abort_divergent).\n\
                 Fix: revert the edit, or if you ADDED a migration append ONLY its new row to \
                 the fixture; never change an existing row.\n\
                 --- BEGIN migrations.checksums.json ---\n{actual}\n--- END migrations.checksums.json ---"
            );
        }

        /// Versions deliberately abandoned and never to be filled. kb-core has never
        /// skipped a version, so this is empty. An entry may only be added when a
        /// slot is deliberately abandoned and documented, never to make room for a
        /// gap-fill.
        const PERMANENTLY_SKIPPED_VERSIONS: &[i32] = &[];

        /// No embedded migration may be numbered below the highest one, except for
        /// the permanently-skipped versions above. A gap is inert; a gap-FILL is
        /// not: `refinery-core` selects only migrations with `version > current`,
        /// and with `abort_missing` at its default `true` an embedded migration
        /// BELOW a volume's applied maximum is a hard `MissingVersion` error, so
        /// every volume already migrated past that slot refuses to boot (kb-code
        /// found this while holding a reserved slot, V72-H2b). The test covers the
        /// EMBEDDED set only (what this binary ships), needs no database, and fails
        /// in the PR that adds the migration.
        // invariant:2 no kb-core migration may fill a version gap (refinery abort_missing)
        #[test]
        fn embedded_migration_versions_are_contiguous() {
            let versions: Vec<i32> = embedded_checksums().iter().map(|r| r.version).collect();
            assert!(!versions.is_empty(), "no embedded migrations at all");
            // `embedded_checksums` already sorts by version.
            let (lo, hi) = (versions[0], *versions.last().unwrap());
            let missing: Vec<i32> = (lo..=hi)
                .filter(|v| !versions.contains(v))
                .filter(|v| !PERMANENTLY_SKIPPED_VERSIONS.contains(v))
                .collect();
            assert!(
                missing.is_empty(),
                "embedded migration versions have gap(s) at {missing:?} (present: {lo}..={hi}) — \
                 refinery's abort_missing refuses gap-fills: renumber to main's max + 1"
            );
            for v in PERMANENTLY_SKIPPED_VERSIONS {
                assert!(
                    !versions.contains(v),
                    "V{v:04} is in PERMANENTLY_SKIPPED_VERSIONS but a migration now claims it — \
                     refinery's abort_missing refuses gap-fills: renumber to main's max + 1"
                );
            }
            // Belt and braces: no duplicate version can hide behind the range check.
            let mut dedup = versions.clone();
            dedup.dedup();
            assert_eq!(
                dedup.len(),
                versions.len(),
                "two embedded migrations share a version: {versions:?}"
            );
        }
    }
    /// A3 — a newest-capture tree: one root plus children (direct, nested,
    /// and a stale duplicate capture of one child) plus an unresolved-
    /// parent orphan, all in one small fixture.
    fn tree_fixture() -> Db {
        let mut db = db();
        // Root R, child C1 (parent R), grandchild GC (parent C1),
        // child C2 (parent R, with a stale earlier capture), and an
        // orphan O (parent set, root NULL — an unresolved parent).
        let mut root = session_row("art-root", "tree-root", 1_000);
        root.harness = "omp".into();
        db.sessions_upsert(&root).unwrap();
        let mut c1 = session_row("art-c1", "child-1", 1_100);
        c1.parent_session_id = Some("tree-root".into());
        c1.root_session_id = Some("tree-root".into());
        db.sessions_upsert(&c1).unwrap();
        let mut gc = session_row("art-gc", "grandchild-1", 1_200);
        gc.parent_session_id = Some("child-1".into());
        gc.root_session_id = Some("tree-root".into());
        db.sessions_upsert(&gc).unwrap();
        let mut c2_old = session_row("art-c2-old", "child-2", 1_050);
        c2_old.parent_session_id = Some("tree-root".into());
        c2_old.root_session_id = Some("tree-root".into());
        db.sessions_upsert(&c2_old).unwrap();
        let mut c2 = session_row("art-c2", "child-2", 1_150);
        c2.parent_session_id = Some("tree-root".into());
        c2.root_session_id = Some("tree-root".into());
        db.sessions_upsert(&c2).unwrap();
        let mut orphan = session_row("art-orph", "orphan-1", 1_300);
        orphan.parent_session_id = Some("missing-parent".into());
        db.sessions_upsert(&orphan).unwrap();
        db
    }

    #[test]
    fn children_page_root_sees_the_whole_flood_and_parent_only_direct() {
        let db = tree_fixture();
        // The root predicate groups the whole flood (any depth), one row
        // per child (the stale capture of child-2 is excluded by
        // is_newest). Page order is (started_at ASC, session_id ASC):
        // child-1 (1100), grandchild-1 (1200), child-2 (1150) -> 1100,
        // 1150, 1200 ascending.
        let page = db
            .sessions_children_page(Some("tree-root"), None, None, 50)
            .unwrap();
        let ids: Vec<&str> = page.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, vec!["child-1", "child-2", "grandchild-1"]);
        assert_eq!(
            db.sessions_children_count(Some("tree-root"), None).unwrap(),
            3
        );
        // The parent predicate gives only DIRECT children.
        let direct = db
            .sessions_children_page(None, Some("child-1"), None, 50)
            .unwrap();
        let ids: Vec<&str> = direct.iter().map(|r| r.session_id.as_str()).collect();
        assert_eq!(ids, vec!["grandchild-1"]);
        assert_eq!(
            db.sessions_children_count(None, Some("child-1")).unwrap(),
            1
        );
        // The orphan's parent IS set: it is a direct child of the missing
        // parent's own page (and not of our root's flood-count, since
        // root_session_id is NULL).
        let orphan_page = db
            .sessions_children_page(None, Some("missing-parent"), None, 50)
            .unwrap();
        assert_eq!(orphan_page.len(), 1);
        // Keyset paging walks the flood without gaps or duplicates.
        let p1 = db
            .sessions_children_page(Some("tree-root"), None, None, 2)
            .unwrap();
        let p2 = db
            .sessions_children_page(
                Some("tree-root"),
                None,
                Some((
                    p1.last().unwrap().started_at,
                    p1.last().unwrap().session_id.as_str(),
                )),
                2,
            )
            .unwrap();
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].session_id, "grandchild-1");
        assert_eq!(
            db.sessions_children_count(Some("tree-root"), None).unwrap(),
            3
        );
    }

    #[test]
    fn root_of_and_child_counts_resolve_the_resume_target_and_flood_size() {
        let db = tree_fixture();
        // Resume targets: roots to their root, children to their root,
        // grandchild to its root; the orphan passes through to itself;
        // unknown ids are absent (drop-on-error: caller uses own id).
        let got = db
            .sessions_root_of(&[
                "child-1".into(),
                "grandchild-1".into(),
                "tree-root".into(),
                "orphan-1".into(),
                "ghost".into(),
            ])
            .unwrap();
        let mut map: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        for (sid, target) in &got {
            map.insert(sid.as_str(), target.as_str());
        }
        assert_eq!(map.get("child-1"), Some(&"tree-root"));
        assert_eq!(map.get("grandchild-1"), Some(&"tree-root"));
        assert_eq!(map.get("tree-root"), Some(&"tree-root"));
        assert_eq!(map.get("orphan-1"), Some(&"orphan-1"));
        assert!(!map.contains_key("ghost"));
        // child_count (the ONE card-predicate definition): the root
        // counts its whole flood (3 newest rows whose root_session_id ==
        // tree-root: child-1, grandchild-1, child-2 newest — the stale
        // capture does not count); a non-root counts its DIRECT
        // children (grandchild-1, whose parent_session_id == child-1).
        // This is the same number the card's children lane reports for
        // either row.
        let mut counts = db
            .sessions_child_counts(&["tree-root".into(), "child-1".into(), "grandchild-1".into()])
            .unwrap();
        counts.sort();
        assert_eq!(
            counts,
            vec![("child-1".to_string(), 1), ("tree-root".to_string(), 3),]
        );
    }
    #[test]
    fn child_counts_do_not_count_parent_branch_for_root_null_rows() {
        // FXA3 defect 1: a row with `parent_session_id` set but
        // `root_session_id` NULL whose parent exists is a ROOT by the
        // card predicate — its children are its flood (rows with
        // `root_session_id = id`), never its direct children. The old
        // UNION counted both branches, so the parent's list child_count
        // and the stray's own child_count diverged from their card
        // children totals. This fixture is the exact shape: P (root) is
        // the parent of X (root NULL), and X is the parent of Y
        // (root NULL). By the card predicate P's flood is empty (X's
        // root is NULL) and X's flood is empty (Y's root is NULL, even
        // though Y's parent is X).
        let mut db = db();
        db.sessions_upsert(&session_row("art-p", "stray-parent", 1_000))
            .unwrap();
        let mut x = session_row("art-x", "stray-child", 1_100);
        x.parent_session_id = Some("stray-parent".into());
        db.sessions_upsert(&x).unwrap();
        let mut y = session_row("art-y", "stray-grandchild", 1_200);
        y.parent_session_id = Some("stray-child".into());
        db.sessions_upsert(&y).unwrap();
        // Card totals for both rows: flood counts, both zero.
        assert_eq!(
            db.sessions_children_count(Some("stray-parent"), None)
                .unwrap(),
            0
        );
        assert_eq!(
            db.sessions_children_count(Some("stray-child"), None)
                .unwrap(),
            0
        );
        // List child counts must agree: neither id gets a count entry
        // (zero counts are omitted). The old UNION returned
        // ("stray-child", 1) for Y and ("stray-parent", 1) for X.
        let counts = db
            .sessions_child_counts(&["stray-parent".into(), "stray-child".into()])
            .unwrap();
        assert_eq!(counts, Vec::<(String, u32)>::new());
    }

    #[test]
    fn tree_collapsed_hides_rooted_rows_and_non_http_caller_stays_flat() {
        let db = tree_fixture();
        let proj = || Default::default();
        // Collapsed: only NULL-root rows (the root + the orphan).
        let collapsed: Vec<String> = db
            .sessions_list_with(100, None, None, None, None, &proj(), &[], &[], false, true)
            .unwrap()
            .into_iter()
            .map(|r| r.session_id)
            .collect();
        let mut sorted = collapsed.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            vec!["orphan-1".to_string(), "tree-root".to_string()]
        );
        // Flat (the sessions_list wrapper's posture): every row shows.
        let flat = db
            .sessions_list(100, None, None, None, None, &proj(), &[], &[])
            .unwrap();
        assert_eq!(flat.len(), 5, "flat shows root + 3 children + orphan");
        // The keyset cursor stays coherent over the collapsed set even
        // when a hidden child sits between two visible rows in time.
        let page1 = db
            .sessions_list_with(1, None, None, None, None, &proj(), &[], &[], false, true)
            .unwrap();
        assert_eq!(page1.len(), 1);
        let page2 = db
            .sessions_list_with(
                1,
                Some(page1[0].started_at),
                Some(page1[0].artifact_id.clone()),
                None,
                None,
                &proj(),
                &[],
                &[],
                false,
                true,
            )
            .unwrap();
        assert_eq!(page2.len(), 1);
        assert_ne!(page1[0].session_id, page2[0].session_id);
    }
}

-- Read-path indexes: the hot sqlite reads that scanned or sorted a whole
-- table for one page, one count or one row. Index-only; no row is changed,
-- and no statement rewrites a table.
--
-- sessions, `is_newest = 1 ORDER BY started_at DESC, artifact_id ASC LIMIT n`
-- (`Db::sessions_list_with`, all of its forms): idx_sessions_newest_started
-- is that order over exactly those rows, so a page stops at its limit.
--
-- idx_sessions_root becomes partial because the list's default form filters
-- on `root_session_id IS NULL`. SQLite treats IS NULL as an equality, so a
-- full index on the column wins the plan, visits every root session and
-- sorts them. Without the NULL rows the index can only answer the lookups it
-- exists for (the children of one root).
--
-- idx_sessions_parent serves the direct children of a session that is not a
-- root, which had no index at all.
--
-- idx_sessions_newest_activity serves `Db::sessions_active_since` (live
-- status, `/api/changes`): the newest captures active after an instant, most
-- recent first. Activity is MAX(ended_at, started_at) and not ended_at alone,
-- because a capture without event times stores the file time as its end,
-- which can precede its start. The query must repeat this exact expression.
--
-- idx_session_files_target_artifact serves "which sessions touched this
-- artifact", which filters on target_artifact_id alone; the V0017 index leads
-- with target_kb and cannot answer it.
--
-- idx_runs_source_started serves the newest run of a source and the prune in
-- `Db::start_run`. It also covers every lookup idx_runs_source answered.
--
-- Rollback caveat: this bumps the refinery epoch, so an older binary refuses
-- to boot on a migrated volume (`refuse_if_volume_ahead`); see
-- docs/self-host.md "Rolling back across V0049".
DROP INDEX IF EXISTS idx_sessions_root;
CREATE INDEX IF NOT EXISTS idx_sessions_root
    ON sessions(root_session_id) WHERE root_session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_parent
    ON sessions(parent_session_id) WHERE parent_session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_newest_started
    ON sessions(started_at DESC, artifact_id ASC) WHERE is_newest = 1;
CREATE INDEX IF NOT EXISTS idx_sessions_newest_activity
    ON sessions(MAX(ended_at, started_at) DESC, session_id ASC, artifact_id ASC)
    WHERE is_newest = 1;

CREATE INDEX IF NOT EXISTS idx_session_files_target_artifact
    ON session_files(target_artifact_id) WHERE in_corpus = 1;

CREATE INDEX IF NOT EXISTS idx_runs_source_started
    ON index_runs(source_slug, started_at DESC);
DROP INDEX IF EXISTS idx_runs_source;

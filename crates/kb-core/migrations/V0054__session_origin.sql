-- Which session a session was copied from, as the tools' own files say it.
--
-- Claude Code and omp delete their files after some weeks, so what a copy says
-- of its parent is kept on the row of its capture. The acts themselves are in
-- <state>/session-links.jsonl; kb_core::sessions::links reads the two together.
--
-- origin_kind        way | continued | question | same
-- origin_harness     the tool of the other session
-- origin_session_id  the other session, by its raw id
-- origin_at_key      the key of the last message the two share; NULL = not known
-- origin_at_n        the number of the person's message there; NULL = not known
-- origin_proof       tool-pointer | shared-messages
-- first_message_key  the key of the session's own first message, by which a
--                    copy without a pointer is found
-- own_from_line      the first line of the transcript that is no copy; 0 = it
--                    was compared with its neighbours and shares nothing
--
-- Written beside the upsert and never cleared by a capture that lacks them.
-- Never in parent_session_id or root_session_id: those mean a helper.
--
-- Shown, never scored: no reader sorts, filters or ranks sessions by them.
--
-- Rollback caveat: this bumps the refinery epoch, so an older binary refuses
-- to boot on a migrated volume (`refuse_if_volume_ahead`); see
-- docs/self-host.md "Rolling back across V0054".
ALTER TABLE sessions ADD COLUMN origin_kind TEXT;
ALTER TABLE sessions ADD COLUMN origin_harness TEXT;
ALTER TABLE sessions ADD COLUMN origin_session_id TEXT;
ALTER TABLE sessions ADD COLUMN origin_at_key TEXT;
ALTER TABLE sessions ADD COLUMN origin_at_n INTEGER;
ALTER TABLE sessions ADD COLUMN origin_proof TEXT;
ALTER TABLE sessions ADD COLUMN first_message_key TEXT;
ALTER TABLE sessions ADD COLUMN own_from_line INTEGER;

CREATE INDEX IF NOT EXISTS idx_sessions_origin
    ON sessions(origin_session_id) WHERE origin_session_id IS NOT NULL;

-- What a session has in common with the others of its family.
--
-- A session that was opened as another way of one repeats its messages, so a sum
-- over sessions had them twice. The transcripts are compared once, when a
-- capture lands, and what they share is kept here: figures, commit numbers and
-- file paths, no text of a message.
--
-- shared_json   the text of kb_core::sessions::shared::SharedPart, with its
--               version; NULL = not compared (most sessions have no copy)
--
-- Written beside the upsert and never cleared by a capture that lacks it. The
-- session's own figures are not changed by it.
--
-- Shown and summed, never scored: no reader sorts or ranks sessions by it.
--
-- Rollback caveat: this bumps the refinery epoch, so an older binary refuses
-- to boot on a migrated volume (`refuse_if_volume_ahead`); see
-- docs/self-host.md "Rolling back across V0055".
ALTER TABLE sessions ADD COLUMN shared_json TEXT;

CREATE INDEX IF NOT EXISTS idx_sessions_shared
    ON sessions(session_id) WHERE shared_json IS NOT NULL;

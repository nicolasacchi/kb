-- memory_recalls: seek by memory AND session. Index-only; no row is changed.
--
-- Every read of the ledger checks each live-serve row for a capture row that
-- already records it (`served_uncovered_pred`: same memory, same session
-- chain). With an index on memory_id alone that check walked every recall of
-- the memory, once per served row, so its cost grew with the square of a
-- popular memory's recalls. With session_id behind memory_id it reads only
-- the rows of that session.
--
-- The new index also answers every lookup by memory_id alone, so the V0035
-- index on that column (its prefix) goes.
--
-- Rollback caveat: this bumps the refinery epoch, so an older binary refuses
-- to boot on a migrated volume (`refuse_if_volume_ahead`); see
-- docs/self-host.md "Rolling back across V0050".
CREATE INDEX IF NOT EXISTS idx_memory_recalls_memory_session
    ON memory_recalls(memory_id, session_id);
DROP INDEX IF EXISTS idx_memory_recalls_memory_id;

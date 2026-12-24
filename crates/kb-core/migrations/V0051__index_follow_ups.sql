-- Documents whose follow-up work is not done yet.
--
-- Indexing one document is two steps in two stores: its row goes to lance
-- (content hash included), then its links, code references, session rows,
-- recall rows, snapshots and anchors go to sqlite. A stop between the two left
-- the hash saying "unchanged" and the rest missing for good.
--
-- The indexer writes a row here before the first step and removes it after the
-- second. What is still here at the next start was interrupted. In normal
-- operation the table is empty.
--
-- retries: how often the work was taken up again for this content_hash. It is
--   counted before each new attempt, so work that stops the daemon every time
--   ends in quarantine instead of a loop.
-- waiting: 1 = no run of the indexer has this document in hand, so the next
--   reconcile pass or the next start takes it up. 0 = it was in hand when the
--   row was last written.
--
-- Artifact-id keyed, so it is registered in all three lifecycle registries
-- (CASCADE_STEPS + SWEEP_TABLES + the cascade_relocate_doc rekey; invariant #2).
CREATE TABLE index_follow_ups (
    artifact_id  TEXT PRIMARY KEY,
    rel_path     TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    retries      INTEGER NOT NULL DEFAULT 0,
    waiting      INTEGER NOT NULL DEFAULT 0
);

-- Holds one row until the first start of a daemon that knows the table above
-- has looked for documents an older binary left half done.
CREATE TABLE index_follow_ups_check (
    id INTEGER PRIMARY KEY CHECK (id = 1)
);
INSERT INTO index_follow_ups_check (id) VALUES (1);

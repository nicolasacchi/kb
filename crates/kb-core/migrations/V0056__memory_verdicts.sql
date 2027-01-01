-- What the owner said about a memory, by a press of his own.
--
-- project   '' = everywhere, else the name of one project (`memory-x` is `x`).
--           No kb has to exist for it.
-- verdict   useful     a mark. It reaches no rank and no filter
--           wrong      recall gives the memory to no agent, in no project
--           not_here   recall does not give it to agents of `project`
-- note      his words, at most 280 characters. Public: agents may read it
-- by_name   the user of the request
-- at        unix seconds of the first press
--
-- Three separate rows, never one that is changed: taking back what he said in
-- one project leaves what he said in another. No signal writes here (a flag of
-- an agent, a note, a count), only the verdict routes.
--
-- Like pins and links this lives in sqlite only, in the memory's own kb, so it
-- is in the backup and lost with a rebuilt index.db.
--
-- Rollback caveat: this bumps the refinery epoch, so an older binary refuses
-- to boot on a migrated volume (`refuse_if_volume_ahead`); see
-- docs/self-host.md "Rolling back across V0056".
CREATE TABLE memory_verdicts (
    artifact_id  TEXT NOT NULL,
    project      TEXT NOT NULL DEFAULT '',
    verdict      TEXT NOT NULL CHECK (verdict IN ('useful', 'wrong', 'not_here')),
    note         TEXT,
    by_name      TEXT NOT NULL,
    at           INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, project, verdict),
    CHECK ((verdict = 'not_here') = (project <> ''))
);

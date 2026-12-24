-- One row per person and document: where they are, how far they got, and the
-- read/unread mark they set by hand.
--
-- `history` holds visits. A list percentage taken from the newest visit goes
-- back to 0 on every reopen, and a visit's scroll offset is a pixel position
-- that no other surface can use. This row outlives the visits, counts words,
-- and is written by the website and by the reader surface alike, so both show
-- the same state.
--
-- pct follows the person, also backwards; max_pct only grows. While
-- mark = 'unread' readers of the row see the start of the document; the stored
-- values stay, so clearing the mark brings them back. answers_seen_at is the
-- time up to which replies were seen on the reader surface; a row may exist for
-- that alone. source and moved_at say which surface last moved the place, and
-- when; a mark changes neither, only updated_at. The rules live in
-- kb_core::reading.
--
-- Lifecycle: user data, like `history` + `reading_sections` (kept by
-- KeepUserData, rekeyed on relocate, emptied by the history purge and the kb
-- purge). Age-based retention does not touch it.
CREATE TABLE reading_places (
    artifact_id     TEXT    NOT NULL,
    user            TEXT    NOT NULL,
    section_id      TEXT,                       -- live heading id
    pct             INTEGER NOT NULL DEFAULT 0, -- place, by words
    max_pct         INTEGER NOT NULL DEFAULT 0, -- furthest point, by words
    mark            TEXT CHECK (mark IN ('read', 'unread')),
    answers_seen_at INTEGER NOT NULL DEFAULT 0,
    source          TEXT    NOT NULL CHECK (source IN ('web', 'reader')),
    moved_at        INTEGER NOT NULL DEFAULT 0, -- last move; 0 = never moved
    updated_at      INTEGER NOT NULL,           -- last move or mark
    PRIMARY KEY (artifact_id, user)
);

-- One-time fill from the website visits recorded so far (source NULL means
-- web; agent `cli` opens never count).
--
-- Furthest point: over all visits, the larger of the scroll depth the lists
-- showed until now and the word position of the furthest section entered. A
-- section counts with its own words once it was read: dwell of at least
-- 150 ms per word, 250 ms at the least, which is half the expected time at 200
-- words a minute (kb_core::reading::classify).
--
-- Place: the section in which the newest visit that knows one stopped. A
-- document that was opened but never scrolled gets no row.
WITH visits AS (
    SELECT id, artifact_id, user, last_section, started_at, updated_at,
           CASE WHEN scroll_max > 0
                THEN MIN(100, MAX(0, CAST(ROUND(100.0 * scroll_y_max / scroll_max) AS INTEGER)))
                ELSE 0 END AS scrolled
    FROM history
    WHERE kind = 'open' AND artifact_id IS NOT NULL
      AND (source IS NULL OR source = 'web')
),
measured AS (
    SELECT s.visit_id, s.section_id = v.last_section AS is_stop,
           s.words, s.dwell_ms, s.enters,
           COALESCE(SUM(s.words) OVER (
               PARTITION BY s.visit_id ORDER BY s.section_idx, s.id
               ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING), 0) AS words_before,
           SUM(s.words) OVER (PARTITION BY s.visit_id) AS words_total
    FROM visits v
    JOIN reading_sections s ON s.visit_id = v.id
),
reached AS (
    SELECT visit_id,
           MAX(CAST(ROUND(100.0 * (words_before
               + CASE WHEN dwell_ms >= MAX(250, words * 150) THEN words ELSE 0 END
               ) / words_total) AS INTEGER)) AS furthest,
           MAX(CASE WHEN is_stop THEN
               CAST(ROUND(100.0 * words_before / words_total) AS INTEGER) END) AS stop_pct
    FROM measured
    WHERE enters > 0 AND words_total > 0
    GROUP BY visit_id
),
by_visit AS (
    SELECT v.artifact_id, v.user, v.started_at, v.id, v.updated_at, v.last_section,
           MAX(v.scrolled, COALESCE(r.furthest, 0)) AS furthest, r.stop_pct
    FROM visits v
    LEFT JOIN reached r ON r.visit_id = v.id
),
totals AS (
    SELECT artifact_id, user, MAX(furthest) AS max_pct, MAX(updated_at) AS updated_at
    FROM by_visit
    GROUP BY artifact_id, user
),
stops AS (
    SELECT artifact_id, user, last_section, stop_pct,
           ROW_NUMBER() OVER (
               PARTITION BY artifact_id, user ORDER BY started_at DESC, id DESC) AS rn
    FROM by_visit
    WHERE stop_pct IS NOT NULL
)
INSERT INTO reading_places
    (artifact_id, user, section_id, pct, max_pct, source, moved_at, updated_at)
SELECT t.artifact_id, t.user, s.last_section, COALESCE(s.stop_pct, 0), t.max_pct,
       'web', t.updated_at, t.updated_at
FROM totals t
LEFT JOIN stops s ON s.artifact_id = t.artifact_id AND s.user = t.user AND s.rn = 1
WHERE t.max_pct > 0 OR s.last_section IS NOT NULL;

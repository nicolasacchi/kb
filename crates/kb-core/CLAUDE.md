# kb-core — internals

Sibling of the workspace-root [`/CLAUDE.md`](../../CLAUDE.md), which **indexes**
the cross-cutting invariants (security, comments, share, history, memory,
sessions) — full text in
[`/docs/architecture-invariants.md`](../../docs/architecture-invariants.md). This
file holds invariants that live entirely inside `kb-core` — storage schema, the
actor model, the atlas algorithm. Break them and the workspace compiles but fails
subtly at runtime.

## Architecture invariants

1. **lance embedding column nullable on the OUTER**: per-row writes
   without an embedding require this. See
   `kb-core/src/storage/schema.rs` (the spike-lance lesson).

2. **Storage actor is single-writer-per-kb**: `mpsc::channel` with
   `CHANNEL_CAPACITY = 1024`. Don't introduce parallel writers; embed
   work serialises through the actor on purpose. See
   `storage/actor.rs`. This guarantee is **per-process only** — there is
   no flock/advisory lock on the sqlite file or the `lance/` dir, so two
   daemon processes (or two machines over a synced/network-mounted state
   dir) sharing one `KB_HOME` will race and corrupt state; see
   `docs/self-host.md`.

   **SC4 read-priority lanes**: inbound messages split into TWO
   `CHANNEL_CAPACITY` mpsc lanes — a **read lane** (searches/gets/lists/
   counts + the search-support `Ensure*Index` trio) and a **write lane**
   (everything else). The actor loop still takes exactly ONE message
   at a time (single-writer holds), but `next_from_lanes` drains the read
   lane with priority so a foreground search never head-of-line-blocks
   behind a bulk-ingest backlog on the same actor. Fairness is bounded:
   after `READ_STARVATION_BOUND` (16) consecutive reads the biased select
   flips to force one write, so a relentless read stream can never starve
   ingest (the counter is per-actor-lifetime and only a served write
   resets it). Classification is `is_read_lane` — **conservative: the
   default is WRITE**, because a write misclassified as read could be
   pulled ahead of earlier-queued writes and break write-FIFO (a read
   misclassified as write only loses the fast lane). It is deliberately
   NOT `StorageKind::from_msg` (that classifier's `_ => Read` fallthrough
   is the wrong default here). **Read-your-writes semantics**: a caller
   that awaits its own write still sees it — the write's `oneshot`
   resolves only after the actor processes it, and any read the caller
   issues afterward is enqueued later. Only an UNRELATED concurrent read
   (issued by another task while a write backlog exists) may jump ahead
   and observe pre-backlog state; that read is never stale for its own
   issuer. Shutdown + `CompactAll*` ride the
   write lane to keep FIFO ordering with the writes they follow.

   **Lance reads run beside each other, never beside a lance write.** A
   message that only reads lance (`is_lance_read`) is handed to a task of its
   own (`start_read`, `READ_PERMITS` = 2 at a time), so a slow scan holds up
   neither a sqlite lookup nor another scan. Before the loop handles a message
   in `defers_during_maintenance`, it waits for every read already started
   (`drain_reads`); that one list is the definition of "mutates lance". At most
   `READ_STARVATION_BOUND` reads are open at once, so the bound above still
   holds for a waiting write. What stays on the loop: everything on sqlite, every
   message that mixes the two, and `RowKinds` / `MemoryCounts`, which pair rows
   with the index generation and are only right while nothing can write between
   the two. Documents are stored on a task as well (`store_docs`), and until
   the write is done the loop answers only reads that need sqlite alone
   (`is_sqlite_read`); a read-lane message whose arm in `handle` looks at lance
   rows must be excluded there. Nothing else runs beside the write.
   Superseded index directories are deleted after a maintenance pass,
   once the reads that were running when it ended are done
   (`clean_index_dirs`); do not move that back into the pass.

   **Old lance versions go after 24 h, with or without a compaction.** A
   compaction prunes, but it only runs when fragments pile up. Where the same
   few documents are edited they never do, so every 6 h without a compaction
   the actor prunes on its own (`PruneSchedule`, `prune_off_loop`). It is a
   maintenance pass like the others, and it first waits for the reads that are
   running: one of them may be on a version that has aged out. Lance's own
   clean-up stays off: a table made by an older lance carries the setting, and
   with it every twentieth commit reads all manifests inside the write
   (`drop_lance_auto_cleanup`, at open).

   **No request builds a search index.** A write marks the indexes behind;
   once writes settle the actor updates them on a spawned task, the way
   compaction runs, parking lance mutations and serving reads meanwhile
   (`serve_while`; a new lance-mutating message MUST be listed in
   `defers_during_maintenance`). Until then lance scans the rows the index
   lacks, which is only correct because every FTS column has an index entry
   from open on (`Storage::ensure_fts_index`): the entry carries the
   tokenizer the scan uses. Whether an index is current is read from its
   manifest entry, never assumed (`Storage::index_coverages`), so a write
   that moves rows without calling `mark_search_indexes_dirty` is a bug;
   `patch_rows_by_id` is the way to change a few columns without moving any
   (it marks the indexes behind too: lance takes the patched fragments out of
   the `id` index).

   **An update never trains a full-text index again because a row changed.**
   `refresh_fts_index` drops the entries of rows that are gone and tokenizes
   the new fragments only, which leaves exactly what training over the whole
   table would give, scores included. Only an index that cannot be read, that
   covers nothing the table still has, or that was built with other analyzer
   settings is trained whole. Do not swap the
   refresh for lance's `optimize`: that keeps counting a row deleted inside a
   surviving fragment, so BM25 scores would drift with every edit.
   `tests/fts_upkeep.rs` (ignored; the `perf-fts` workflow) measures the ways
   side by side.

   **One edit is two commits: its own and one for all indexes.** Every commit
   writes the whole manifest. `update_fts_index` builds each column that is
   behind without committing, and `publish_indexes` puts them in one
   `CreateIndex`; a column that failed does not hold the others back. A pass
   that finds every index current commits nothing. Do not build an index with
   lancedb's `create_index` here, which is a commit per column. Pinned by
   `an_edit_and_its_index_update_are_two_commits`.

   **A vector index has one part or does not exist.** Lance joins only
   fragments that the same index parts cover, so a part per fragment stops
   compaction for good, and every search opens every part. Lance's
   `optimize(Index)` makes such parts: never call it, and never
   `OptimizeAction::All`, which ends with it. `VectorIndexState::upkeep`
   decides: below `VECTOR_INDEX_MIN_ROWS` there is no index (half that for a
   table that has one), above it one that is trained again when it lacks a
   tenth of the rows; until then those rows are scanned. A compaction removes
   an index in several parts before it starts (`clear_vector_segments`), as it
   may run before the first index update; it adds nothing to any index, and
   what is behind afterwards waits for the next update.

   **Every merge on `id` says `use_index(false)`.** `id` has a BTree index for
   lookups. If a merge joins through it, lance switches from writing the changed
   rows to rewriting the touched columns of whole fragments, so one edited
   document would cost up to 2048 rows of text and vectors. Pinned by
   `a_one_row_upsert_does_not_rewrite_its_fragment`. The atlas columns the source
   lacks do not cause that: lance copies them from the old row.
   `tests/upsert_cost.rs` (ignored; the `perf-fts` workflow with
   `measure: upserts`) measures the other ways to store a row side by side, and
   with `measure: old-table` a table full of vector index parts before and after
   its repair.

3. **Atlas determinism**: `compute_layout(embeddings, k, seed)` must
   return bit-identical output across machines for the same inputs.
   CI verifies via `deterministic_under_same_seed`. Don't introduce
   `std::collections::HashMap` iteration ordering or system clock
   into the layout path.

4. **Embedding dim is per-kb, captured at `Storage::open` time**: the
   lance schema's `embedding` column width is not a const.
   `Storage::open(path, config_dim)` reads the on-disk
   `FixedSizeList<_, N>` width on re-open (source of truth for existing
   kbs) and uses `config_dim` for fresh kbs. Disk-dim ≠ config-dim →
   `Error::Config` at startup; the per-kb-section
   `embedding_model = "bge-base-en-v1.5"` resolves to 768 via
   `kb_core::embed::model_info`. Don't reintroduce a hardcoded dim
   anywhere — three-way bake-offs spin up `<corpus>-{small,base,large}`
   kbs in one daemon. `docs_to_batches(_, dim)` returns `Result<_>` on
   a wrong-width embedding (used to panic + kill the storage actor
   task) so the bake-off can survive a single bad row.

5. **Post-upsert enrichment is an ordered `EnrichmentHook` registry**
   (`crate::enrich`, RFC phase X2): after the batched `upsert_docs` commit
   (GC-B7: `commit_prepared_batch`), `indexer::finish_indexed_doc` runs the
    hooks from `enrich::default_hooks()` in registration
    order — `session-capture` → `memory-recall-ledger` (MI-W1.1, the V0035
    `memory_recalls` ledger — a sibling of `session-capture`, same
    `interested` gate, running right after it because it needs the
    Turn/Item IR, which the indexer builds once per capture and lends on
    `EnrichCtx::session_view`) → `memory-commit-ledger` (CT-F1, the V0038
    `memory_commits` exact-id join — same gate again, parsing the
    `Kb-Memory:` trailers back out of the envelope's already-resolved
    commits block; no transcript IR, no git call) →
    `memory-link-seed` → `edge-record` → `code-refs`
    (DCB W1.A — the other doc-graph writer over `ctx.html`; disjoint tables
    from `edge-record`, so the position is grouping, not coupling) →
    `snapshot-capture` (the V-track index-snapshot writer, gated on
    `versions_mode.uses_index()` + non-`memory-session`) → `list-anchor`
    (kb-list/1 anchor materialization). Each is
    **best-effort** (an `Err` never fails the index and never stops the hooks
   after it) and logs its own errors. `Err` means a storage read or write
   failed and another try may do it; content a hook cannot use is `Ok`. **A hook
   must be safe to run twice on the same bytes**, because an `Err`, a stop or a
   crash makes the indexer run all of them again (next entry). **Order IS the run
   order** — reordering changes the order events fire; the
   `default_hooks_registration_order` test pins it. Hooks write THROUGH the
   `StorageHandle` (never lance/sqlite directly — invariant #2) and are
   otherwise read-only on their `EnrichCtx` (all-borrows; the indexer
   snapshots `kb_category` + the seed inputs *before* `doc` moves into
   `upsert_doc`). Adding a sessions-shaped enricher = one new
   `impl EnrichmentHook` + one `default_hooks()` line; do NOT reintroduce
   an inline `if is_memory_*` branch in the `prepare_doc`/
   `finish_indexed_doc` pipeline. The trait method is a
   boxed future (`BoxFuture`), dodging async-fn-in-trait the same way the
   share host's enum does (see root invariant on `ShareBackend`).

6. **Storing a document and finishing it are two steps, and
   `index_follow_ups` (V0051) ties them together.** The lance row carries the
   content hash that makes the next pass skip the file, while links, code
   refs, session rows, recall rows, snapshots and anchors are written after it,
   in another store. So `commit_prepared_batch` keeps this order:
   the note that follow-up work is owed (one sqlite write per batch) → passage
   chunks → the lance commit, which also records the embedding models (one
   message). The note goes in the transaction that closes the document's run
   (`finish_indexed_run`), and only when every step worked. Do not store a
   document through the indexer without the note, and do not move a vector
   write behind the commit: nobody would embed it again after a stop.
   - *Start:* `resume_follow_ups` asks for owed work once (one read of an
     empty table) and runs exactly those documents first, as a forced reindex
     that copies the stored vectors.
   - *A failed step* leaves the row `waiting`; the reconcile pass queues it
     again (`resend_follow_ups`), also for a source that was paused at start.
   - *No loop:* a retry is counted before it runs, so a hook that kills the
     process counts too. After `QUARANTINE_THRESHOLD` failures on the same
     bytes `give_up_follow_up` leaves a counted error row and a quarantine copy
     and drops the note. New bytes, a reindex or a quarantine restore start
     over.
   - *Lifecycle:* registered in all three artifact-id registries. The sweep
     takes `waiting = 1` rows only: between the note and the commit a document
     has no lance row yet.
   - *Older damage:* the first start on V0051 looks once for documents an
     older binary left half done (`follow_ups_add_unfinished`) and leaves them
     to the reconcile pass.
   - *Two limits:* a review file that cannot be read, or a stale-anchor sidecar
     that cannot be written, is logged and does not keep the note. And
     `synchronous=NORMAL` lets a power cut (not a crash of the process) drop the
     newest notes while the lance rows survive.

## v0.44 notes (docs-facing)

- `docs/configuration.md` must name every `pub` key of `BackupSection`,
  `ServerSection`, `TerminalSection`, `ReaderSection`, `GuestSection` and
  `DispatchSection` (`config::docs_coverage_tests`); add the doc row in the same
  change as the key, or that test fails.
- A notes-carrying `.review` sidecar is stamped `kb-comments/2`; see root
  invariant #6 before touching `wire_schema_for`.

## Migrations

- Adding a migration = a new `V<max+1>__<name>.sql` (main's max at merge time; renumber if another PR landed one first) AND one appended row in `crates/kb-core/tests/fixtures/migrations.checksums.json`, copied from the failing `every_embedded_migration_checksum_matches_the_golden` output (a renumber changes the checksum too, so regenerate the row). Never edit an applied migration, not even a comment; never fill a version gap.

## When to update this file

Add an invariant here when it lives entirely inside `kb-core` and a
contributor could break it without touching any other crate. Anything
that surfaces in HTTP, SPA, or CLI behavior belongs in the root
file's invariants list. If you're unsure, default to root — duplication
across both files is the failure mode to avoid.

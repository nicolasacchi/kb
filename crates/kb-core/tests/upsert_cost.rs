//! What storing one document again costs, and what each way of doing it leaves
//! behind on disk (ignored; run explicitly, or through
//! `.github/workflows/perf-fts.yml` with `measure: upserts`).
//!
//!   cargo test --profile fast -p kb-core --test upsert_cost -- \
//!     --exact storing_a_document_again --ignored --nocapture
//!
//! The table has the shape of a corpus of captured sessions: `code` up to
//! 32 KiB, a vector, and atlas coordinates on most rows, which a captured
//! document does not carry. Existing rows are then captured again one at a time,
//! mostly the same few sessions, with an index update after every few. Every way
//! starts from a copy of one table and replays the same writes. The first line
//! is what the daemon does; the last columns say whether the others end with
//! the same rows and the same search results.
//!
//! `a_table_full_of_vector_segments` (`measure: old-table`) looks at one table
//! that such writes have had for weeks under an older build: every write left a
//! fragment and a part of the vector index behind. It shows what an upsert and
//! a search cost there, what repairing it costs, and the same table afterwards.
//! `KB_OLD_TABLE_DOCS` and `KB_OLD_TABLE_PARTS` change its size.
//!
//! `KB_UPSERT_DOCS` and `KB_UPSERT_RECAPTURES` change the size. Bytes read and
//! written are what this process asked the system for (`/proc/self/io`, so Linux
//! only). A read answered from the page cache counts too: on a hosted runner
//! nearly all of them are, on a busy disk they are not.

mod bench_corpus;

use arrow::array::{ArrayRef, AsArray, Float32Array, Int16Array};
use arrow::datatypes::{FieldRef, Float32Type, Int16Type, Schema, UInt64Type};
use arrow::record_batch::{RecordBatch, RecordBatchIterator};
use bench_corpus::{
    copy_tree, mib, millis, next_session, publish, session_id, setting, Rng, Vocabulary,
};
use futures::TryStreamExt;
use kb_core::storage::lance::{
    LanceOptions, Storage, COMPACT_TARGET_ROWS_PER_FRAGMENT, TABLE_NAME, VECTOR_INDEX_MIN_ROWS,
};
use kb_core::storage::schema::{docs_to_batches, Doc};
use lance::dataset::transaction::{Operation, Transaction, UpdateMode};
use lance::dataset::{CommitBuilder, InsertBuilder, WriteMode, WriteParams};
use lance::index::DatasetIndexExt;
use lance::Dataset;
use lancedb::index::{vector::IvfPqIndexBuilder, Index};
use lancedb::query::{ExecutableQuery, QueryBase, Select};
use lancedb::table::{CompactionOptions, OptimizeAction, OptimizeOptions};
use lancedb::Table;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DIM: usize = 384;
/// Captures that land between two index updates.
const PER_UPDATE: usize = 10;
/// Hits compared per query.
const DEPTH: u32 = 50;

/// `(x, y, cluster)` as stored; all three are null until an atlas pass.
type Atlas = (Option<f32>, Option<f32>, Option<i16>);

/// Every tenth session was captured after the last atlas pass.
fn atlas_of(session: usize) -> Option<(f32, f32, i16)> {
    (!session.is_multiple_of(10)).then(|| {
        let at = session as f32;
        (at * 0.25, at * -0.5, (session % 7) as i16)
    })
}

fn capture(words: &Vocabulary, session: usize, revision: usize) -> Doc {
    let mut doc = words.capture(session, revision);
    let mut rng = Rng(((session as u64) << 32) ^ (revision as u64) ^ 0xE4BE_D000_0000_0000);
    doc.embedding = Some((0..DIM).map(|_| rng.unit() as f32 - 0.5).collect());
    doc.indexed_at_unix = revision as i64;
    doc
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// What the daemon does: `Storage::upsert_docs`. The source lacks the atlas
    /// columns and lance copies them over from the old row.
    Shipped,
    /// The atlas columns are read first, so the source is a whole row.
    WholeRow,
    /// A whole row, and lance finds the old one through the `id` index.
    WholeRowIndexed,
    /// The old row is found through the `id` index, and its deletion mark and
    /// the new row go into one commit made here.
    ByAddress,
    /// Two commits. A stop between them loses the row.
    DeleteAppend,
    /// The shipped way on a table that still has the clean-up setting older
    /// versions of lance wrote: each twentieth commit reads every manifest.
    /// `Storage::open` takes the setting out.
    OldTable,
}

impl Way {
    const ALL: [Way; 6] = [
        Way::Shipped,
        Way::WholeRow,
        Way::WholeRowIndexed,
        Way::ByAddress,
        Way::DeleteAppend,
        Way::OldTable,
    ];

    fn label(self) -> &'static str {
        match self {
            Way::Shipped => "shipped: merge, atlas copied by lance (reference)",
            Way::WholeRow => "merge of a whole row",
            Way::WholeRowIndexed => "merge of a whole row through the id index",
            Way::ByAddress => "one commit by row address",
            Way::DeleteAppend => "delete, then append (two commits)",
            Way::OldTable => "shipped, with an older lance's clean-up setting",
        }
    }

    /// Store `doc` over the row that has its id.
    async fn store(self, storage: &Storage, table: &Table, doc: Doc) {
        match self {
            Way::Shipped => storage.upsert_docs(&[doc]).await.unwrap(),
            Way::WholeRow | Way::WholeRowIndexed => {
                let dataset = snapshot(table).await;
                let row = whole_row(&dataset, &doc, &stored(&dataset, &doc.id).await);
                merge(table, row, self == Way::WholeRowIndexed).await;
            }
            Way::ByAddress => Box::pin(store_by_address(table, &doc)).await,
            Way::DeleteAppend => {
                let dataset = snapshot(table).await;
                let row = whole_row(&dataset, &doc, &stored(&dataset, &doc.id).await);
                let same_id = format!("id = '{}'", doc.id);
                table.delete(same_id.as_str()).await.unwrap();
                table.add(row).execute().await.unwrap();
            }
            Way::OldTable => merge(table, captured_row(&doc), false).await,
        }
    }
}

/// What a table made by lance 4.0.0 says about cleaning up.
async fn set_old_clean_up(table: &Table) {
    let wrapper = table.dataset().expect("a local table");
    let mut dataset = (*wrapper.get().await.unwrap()).clone();
    dataset
        .update_config([
            ("lance.auto_cleanup.interval", "20"),
            ("lance.auto_cleanup.older_than", "14days"),
        ])
        .await
        .unwrap();
    wrapper.update(dataset);
}

async fn snapshot(table: &Table) -> Arc<Dataset> {
    let wrapper = table.dataset().expect("a local table");
    wrapper.get().await.unwrap()
}

/// What a captured document does not carry about the row it replaces.
struct Stored {
    /// Fragment in the upper half, offset in the lower one.
    address: u64,
    atlas: Atlas,
}

async fn stored(dataset: &Dataset, id: &str) -> Stored {
    let mut scan = dataset.scan();
    scan.with_row_address();
    scan.filter(&format!("id = '{id}'")).unwrap();
    scan.project(&["atlas_x", "atlas_y", "atlas_cluster"])
        .unwrap();
    let row = Box::pin(scan.try_into_batch()).await.unwrap();
    assert_eq!(row.num_rows(), 1, "{id}");
    let column = |name: &str| row.column_by_name(name).unwrap();
    let x = column("atlas_x").as_primitive::<Float32Type>();
    let y = column("atlas_y").as_primitive::<Float32Type>();
    let cluster = column("atlas_cluster").as_primitive::<Int16Type>();
    Stored {
        address: column("_rowaddr").as_primitive::<UInt64Type>().value(0),
        atlas: (
            x.iter().next().flatten(),
            y.iter().next().flatten(),
            cluster.iter().next().flatten(),
        ),
    }
}

/// The columns `Storage::upsert_docs` hands to lance.
fn captured_row(doc: &Doc) -> RecordBatch {
    docs_to_batches(std::slice::from_ref(doc), DIM as i32)
        .unwrap()
        .remove(0)
}

/// Every column of the table, in the table's order: lance takes a source in
/// another order for one that lacks columns.
fn whole_row(dataset: &Dataset, doc: &Doc, stored: &Stored) -> RecordBatch {
    let captured = captured_row(doc);
    let (x, y, cluster) = stored.atlas;
    let table = Schema::from(dataset.schema());
    let (fields, columns): (Vec<FieldRef>, Vec<ArrayRef>) = table
        .fields()
        .iter()
        .map(|field| {
            let column: ArrayRef = match field.name().as_str() {
                "atlas_x" => Arc::new(Float32Array::from(vec![x])),
                "atlas_y" => Arc::new(Float32Array::from(vec![y])),
                "atlas_cluster" => Arc::new(Int16Array::from(vec![cluster])),
                name => captured.column_by_name(name).unwrap().clone(),
            };
            (field.clone(), column)
        })
        .unzip();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap()
}

async fn merge(table: &Table, row: RecordBatch, use_index: bool) {
    let schema = row.schema();
    let mut merge = table.merge_insert(&["id"]);
    merge
        .when_matched_update_all(None)
        .when_not_matched_insert_all()
        .use_index(use_index);
    merge
        .execute(Box::new(RecordBatchIterator::new(vec![Ok(row)], schema)))
        .await
        .unwrap();
}

/// The commit lance's own merge makes, without the join: the old row's address
/// comes from the `id` index and a scan of the fragments the index lacks.
async fn store_by_address(table: &Table, doc: &Doc) {
    let dataset = snapshot(table).await;
    let old = stored(&dataset, &doc.id).await;
    let row = whole_row(&dataset, doc, &old);
    let append = WriteParams {
        mode: WriteMode::Append,
        ..WriteParams::default()
    };
    let written = InsertBuilder::new(dataset.clone())
        .with_params(&append)
        .execute_uncommitted(vec![row])
        .await
        .unwrap();
    let Operation::Append { fragments } = written.operation else {
        panic!("an append writes an append");
    };
    let fragment = old.address >> 32;
    let left = dataset
        .get_fragment(fragment as usize)
        .unwrap()
        .extend_deletions([old.address as u32])
        .await
        .unwrap();
    let (updated_fragments, removed_fragment_ids) = match left {
        Some(left) => (vec![left.metadata().clone()], Vec::new()),
        None => (Vec::new(), vec![fragment]),
    };
    let operation = Operation::Update {
        removed_fragment_ids,
        updated_fragments,
        new_fragments: fragments,
        fields_modified: Vec::new(),
        compacted_sstables: Vec::new(),
        fields_for_preserving_frag_bitmap: dataset
            .schema()
            .fields_pre_order()
            .map(|field| field.id as u32)
            .collect(),
        update_mode: Some(UpdateMode::RewriteRows),
        inserted_rows_filter: None,
        updated_fragment_offsets: None,
    };
    let transaction = Transaction::new(dataset.version().version, operation, None);
    let committed = CommitBuilder::new(dataset)
        .execute(transaction)
        .await
        .unwrap();
    table.dataset().expect("a local table").update(committed);
}

/// What this process has read and written so far.
#[derive(Clone, Copy)]
struct Io {
    read: u64,
    reads: u64,
    written: u64,
}

impl Io {
    fn now() -> Self {
        let text = std::fs::read_to_string("/proc/self/io").expect("needs Linux's /proc");
        let field = |name: &str| {
            text.lines()
                .filter_map(|line| line.split_once(": "))
                .find(|(key, _)| *key == name)
                .and_then(|(_, value)| value.trim().parse::<u64>().ok())
                .expect("a counter of /proc/self/io")
        };
        Self {
            read: field("rchar"),
            reads: field("syscr"),
            written: field("wchar"),
        }
    }

    fn since(self, before: Self) -> Self {
        Self {
            read: self.read - before.read,
            reads: self.reads - before.reads,
            written: self.written - before.written,
        }
    }
}

#[derive(Default)]
struct Cost {
    /// Per capture, sorted once all are in.
    times: Vec<Duration>,
    read: u64,
    reads: u64,
    written: u64,
    /// Rows the text indexes lacked right before each update, added up.
    unindexed: usize,
    update: Duration,
}

async fn replay(way: Way, dir: &Path, words: &Vocabulary, docs: usize, updates: usize) -> Cost {
    let mut pick = Rng(0xCAFE);
    let mut cost = Cost::default();
    for update in 0..updates {
        let storage = open(dir).await;
        let table = open_table(&storage).await;
        if way == Way::OldTable {
            set_old_clean_up(&table).await;
        }
        for nth in 0..PER_UPDATE {
            let session = next_session(&mut pick, docs);
            let doc = capture(words, session, 1 + update * PER_UPDATE + nth);
            let before = Io::now();
            let started = Instant::now();
            way.store(&storage, &table, doc).await;
            cost.times.push(started.elapsed());
            let io = Io::now().since(before);
            cost.read += io.read;
            cost.reads += io.reads;
            cost.written += io.written;
        }
        // A storage handle does not see what another handle committed.
        let storage = open(dir).await;
        let lacking = open_table(&storage)
            .await
            .index_stats("title_idx")
            .await
            .unwrap()
            .expect("the title index");
        cost.unindexed += lacking.num_unindexed_rows;
        let started = Instant::now();
        storage.update_fts_index().await.unwrap();
        cost.update += started.elapsed();
    }
    cost.times.sort_unstable();
    cost
}

async fn open(dir: &Path) -> Storage {
    let options = LanceOptions {
        index_rebuild_min_secs: 0,
        ..LanceOptions::default()
    };
    Storage::open_with_options(dir, Some(DIM as i32), options)
        .await
        .unwrap()
}

/// A handle of its own, at the version on disk.
async fn open_table(storage: &Storage) -> Table {
    storage
        .connection()
        .open_table(TABLE_NAME)
        .execute()
        .await
        .unwrap()
}

/// Files of the table and their bytes, old versions included. Index files are
/// left out: the daemon deletes the ones an update replaced within the hour.
fn on_disk(dir: &Path) -> (usize, u64) {
    walkdir::WalkDir::new(dir.join(format!("{TABLE_NAME}.lance")))
        .into_iter()
        .filter_entry(|entry| entry.file_name() != "_indices")
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .fold((0, 0), |(files, bytes), meta| {
            (files + 1, bytes + meta.len())
        })
}

/// What a way ends with.
#[derive(Clone, PartialEq)]
struct Rows {
    /// A hash over everything a document stores, by id. A row stored twice
    /// shows up twice.
    documents: Vec<(String, u64)>,
    atlas: Vec<(String, Atlas)>,
}

async fn rows(storage: &Storage, docs: usize) -> Rows {
    let ids: Vec<String> = (0..docs).map(session_id).collect();
    let mut documents: Vec<(String, u64)> = storage
        .get_full_docs(&ids)
        .await
        .unwrap()
        .into_iter()
        .map(|doc| {
            let mut hash = DefaultHasher::new();
            format!("{doc:?}").hash(&mut hash);
            (doc.id, hash.finish())
        })
        .collect();
    documents.sort();
    let mut atlas: Vec<(String, Atlas)> = storage
        .list_docs_with_atlas(u32::MAX)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.id, (row.atlas_x, row.atlas_y, row.atlas_cluster)))
        .collect();
    atlas.sort_by(|a, b| a.0.cmp(&b.0));
    Rows { documents, atlas }
}

type Hits = Vec<(String, f32)>;

async fn answers(storage: &Storage, queries: &[String]) -> Vec<Hits> {
    let mut answers = Vec::with_capacity(queries.len());
    for query in queries {
        let hits = storage.bm25_query(query, DEPTH, false).await.unwrap();
        answers.push(
            hits.into_iter()
                .map(|hit| (hit.id, hit.score.unwrap_or(0.0)))
                .collect(),
        );
    }
    answers
}

/// The same hits in the same order, scored the same up to rounding.
fn same_answers(want: &[Hits], got: &[Hits]) -> bool {
    want.iter().zip(got).all(|(want, got)| {
        want.len() == got.len()
            && want
                .iter()
                .zip(got)
                .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() <= 1e-4 * a.1.abs())
    })
}

/// How two sets of answers compare.
struct Compared {
    /// Queries with the same hits in the same order, scored the same.
    same: usize,
    /// Queries that differ only in the order of hits with equal scores, the
    /// last places included: which of them made the cut is the order again.
    ties: usize,
    /// Largest change of a score, position by position.
    moved: f32,
}

fn compare(want: &[Hits], got: &[Hits]) -> Compared {
    let close = |a: f32, b: f32| (a - b).abs() <= 1e-4 * a.abs();
    let mut out = Compared {
        same: 0,
        ties: 0,
        moved: 0.0,
    };
    for (want, got) in want.iter().zip(got) {
        for ((_, a), (_, b)) in want.iter().zip(got) {
            out.moved = out
                .moved
                .max((a - b).abs() / a.abs().max(f32::MIN_POSITIVE));
        }
        let last = want.last().map_or(0.0, |hit| hit.1);
        if same_answers(std::slice::from_ref(want), std::slice::from_ref(got)) {
            out.same += 1;
        } else if want.len() == got.len()
            && want.iter().zip(got).all(|(a, b)| close(a.1, b.1))
            && got.iter().all(|(id, score)| {
                close(last, *score) || want.iter().any(|(w, s)| w == id && close(*s, *score))
            })
        {
            out.ties += 1;
        }
    }
    out
}

const VECTOR_INDEX: &str = "embedding_idx";
/// Rows asked for per vector query.
const NEAREST: u32 = 10;
/// Vector queries and upserts timed per table.
const TRIES: usize = 20;

/// `docs` rows under one vector index, then one of them after the other stored
/// again, each time with an index part for just that row. Compactions of older
/// builds ended with that step.
async fn make_old_table(dir: &Path, words: &Vocabulary, docs: usize, parts: usize) {
    // Lance's own cache sizes: every part added opens all the others.
    let dim = Some(DIM as i32);
    let storage = Storage::open(dir, dim).await.unwrap();
    for first in (0..docs).step_by(250) {
        let batch: Vec<Doc> = (first..docs.min(first + 250))
            .map(|session| capture(words, session, 0))
            .collect();
        storage.upsert_docs(&batch).await.unwrap();
    }
    storage.compact_all().await.unwrap();

    let table = open_table(&storage).await;
    // Lance joins the partitions of a small index until one is left.
    let index = Index::IvfPq(IvfPqIndexBuilder::default().num_partitions(1));
    table
        .create_index(&["embedding"], index)
        .execute()
        .await
        .unwrap();
    for session in 0..parts {
        merge(&table, captured_row(&capture(words, session, 1)), false).await;
        let one_more = OptimizeOptions::append().index_names(vec![VECTOR_INDEX.into()]);
        table
            .optimize(OptimizeAction::Index(one_more))
            .await
            .unwrap();
    }
    let storage = Storage::open(dir, dim).await.unwrap();
    storage.update_fts_index().await.unwrap();
    // The copies need the current version only.
    storage.prune_old_versions(0).await.unwrap();
}

/// What each commit writes again, and what a search has to open.
struct Shape {
    manifest: u64,
    parts: usize,
    fragments: usize,
}

async fn shape(dir: &Path) -> Shape {
    let table = open_table(&open(dir).await).await;
    let dataset = snapshot(&table).await;
    let manifest = dataset.manifest_location();
    let indices = dataset.load_indices().await.unwrap();
    Shape {
        manifest: manifest.size.unwrap_or_else(|| {
            let file = Path::new("/").join(manifest.path.to_string());
            std::fs::metadata(file).unwrap().len()
        }),
        parts: indices.iter().filter(|i| i.name == VECTOR_INDEX).count(),
        fragments: dataset.fragments().len(),
    }
}

/// The nearest rows without any index.
async fn exact(table: &Table, vector: &[f32]) -> HashSet<String> {
    let batches: Vec<RecordBatch> = table
        .query()
        .nearest_to(vector.to_vec())
        .unwrap()
        .bypass_vector_index()
        .limit(NEAREST as usize)
        .select(Select::columns(&["id"]))
        .execute()
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();
    let mut ids = HashSet::new();
    for batch in &batches {
        let column = batch.column_by_name("id").unwrap().as_string::<i32>();
        ids.extend(column.iter().flatten().map(String::from));
    }
    ids
}

fn median(mut times: Vec<Duration>) -> f64 {
    times.sort_unstable();
    millis(times[times.len() / 2])
}

/// A table in use.
struct InUse {
    first_vector: Duration,
    first_vector_read: u64,
    vector_ms: f64,
    /// Share of the really nearest rows that were found.
    recall: f64,
    text_ms: f64,
    text: Vec<Hits>,
    upsert_ms: f64,
    upsert_read: u64,
    upsert_written: u64,
}

async fn in_use(dir: &Path, words: &Vocabulary, docs: usize, queries: &[String]) -> InUse {
    let storage = open(dir).await;
    let table = open_table(&storage).await;
    let mut rng = Rng(0xBEEF);
    let mut times = Vec::with_capacity(TRIES);
    let mut first_read = 0;
    let mut found = 0;
    for nth in 0..TRIES {
        let vector: Vec<f32> = (0..DIM).map(|_| rng.unit() as f32 - 0.5).collect();
        let before = Io::now();
        let started = Instant::now();
        let hits = storage.vector_query(&vector, NEAREST).await.unwrap();
        times.push(started.elapsed());
        if nth == 0 {
            first_read = Io::now().since(before).read;
        }
        let nearest = exact(&table, &vector).await;
        found += hits.iter().filter(|hit| nearest.contains(&hit.id)).count();
    }
    let first_vector = times[0];
    let vector_ms = median(times);

    let text = answers(&storage, queries).await;
    let mut times = Vec::with_capacity(queries.len());
    for query in queries {
        let started = Instant::now();
        storage.bm25_query(query, DEPTH, false).await.unwrap();
        times.push(started.elapsed());
    }
    let text_ms = median(times);

    // Last: these change the table.
    let mut times = Vec::with_capacity(TRIES);
    let before = Io::now();
    for nth in 0..TRIES {
        let doc = capture(words, docs - 1 - nth, 2);
        let started = Instant::now();
        storage.upsert_docs(&[doc]).await.unwrap();
        times.push(started.elapsed());
    }
    let io = Io::now().since(before);
    InUse {
        first_vector,
        first_vector_read: first_read,
        vector_ms,
        recall: found as f64 / (TRIES * NEAREST as usize) as f64,
        text_ms,
        text,
        upsert_ms: median(times),
        upsert_read: io.read / TRIES as u64,
        upsert_written: io.written / TRIES as u64,
    }
}

/// Run one step of the repair and add its line to `report`.
async fn step(report: &mut String, name: &str, dir: &Path, work: impl Future<Output = ()>) {
    let before = Io::now();
    let started = Instant::now();
    work.await;
    let took = started.elapsed();
    let io = Io::now().since(before);
    let left = shape(dir).await;
    writeln!(
        report,
        "| {name} | {:.0} | {:.1} | {:.1} | {} | {} |",
        millis(took),
        mib(io.read),
        mib(io.written),
        left.parts,
        left.fragments,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: minutes of CPU time and a few GB of disk"]
async fn a_table_full_of_vector_segments() {
    let docs = setting("KB_OLD_TABLE_DOCS", 5_000);
    let parts = setting("KB_OLD_TABLE_PARTS", 1_400);
    assert!(docs >= 256, "too few rows to train a vector index");
    assert!(parts > 0 && parts + TRIES <= docs, "one row for each part");
    let vocabulary = Vocabulary::new();
    let queries = vocabulary.queries();

    let old = tempfile::tempdir().unwrap();
    make_old_table(old.path(), &vocabulary, docs, parts).await;

    let mut repair = String::from(
        "\nWhat the repair costs. Reads go on meanwhile, writes to this corpus wait.\n\n\
         | step | ms | read MiB | written MiB | vector index parts left | fragments left |\n\
         |---|---|---|---|---|---|\n",
    );
    let control;
    {
        let dir = tempfile::tempdir().unwrap();
        copy_tree(old.path(), dir.path());
        let table = open_table(&open(dir.path()).await).await;
        let options = CompactionOptions {
            target_rows_per_fragment: COMPACT_TARGET_ROWS_PER_FRAGMENT,
            ..CompactionOptions::default()
        };
        let compact = OptimizeAction::Compact {
            options,
            remap_options: None,
        };
        let name = "for comparison: a compaction with the parts in place";
        step(&mut repair, name, dir.path(), async {
            table.optimize(compact).await.unwrap();
        })
        .await;
        control = answers(&open(dir.path()).await, &queries).await;
    }
    let repaired = tempfile::tempdir().unwrap();
    copy_tree(old.path(), repaired.path());
    {
        let dir = repaired.path();
        let storage = open(dir).await;
        step(&mut repair, "index update", dir, async {
            storage.update_search_indexes().await.unwrap();
        })
        .await;
        step(&mut repair, "compaction", dir, async {
            storage.compact_all().await.unwrap();
        })
        .await;
        step(&mut repair, "old index files deleted", dir, async {
            storage.gc_orphan_index_dirs_with_grace(0).await;
        })
        .await;
        step(&mut repair, "both again, nothing changed", dir, async {
            storage.update_search_indexes().await.unwrap();
            storage.compact_all().await.unwrap();
        })
        .await;
    }

    let mut report = format!(
        "## A table full of vector index parts\n\n\
         {docs} documents, {parts} of them stored again one at a time, each with a fragment \
         and a vector index part of its own. Upserts are per document.\n\n\
         | table | manifest KiB | vector index parts | fragments | upsert p50 ms \
         | upsert read MiB | upsert written MiB | first vector query ms | it read MiB \
         | vector query p50 ms | nearest {NEAREST} found | full-text query p50 ms |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    let mut text: Vec<Vec<Hits>> = Vec::new();
    for (name, dir) in [
        ("as an older build left it", old.path()),
        ("repaired", repaired.path()),
    ] {
        let shape = shape(dir).await;
        let used = in_use(dir, &vocabulary, docs, &queries).await;
        writeln!(
            report,
            "| {name} | {:.0} | {} | {} | {:.1} | {:.2} | {:.2} | {:.0} | {:.1} | {:.1} \
             | {:.0} % | {:.1} |",
            shape.manifest as f64 / 1024.0,
            shape.parts,
            shape.fragments,
            used.upsert_ms,
            mib(used.upsert_read),
            mib(used.upsert_written),
            millis(used.first_vector),
            mib(used.first_vector_read),
            used.vector_ms,
            used.recall * 100.0,
            used.text_ms,
        )
        .unwrap();
        if dir == repaired.path() {
            let wanted = usize::from(docs as u64 >= VECTOR_INDEX_MIN_ROWS);
            assert_eq!(shape.parts, wanted, "vector index parts left");
            let few = docs / COMPACT_TARGET_ROWS_PER_FRAGMENT + 2;
            assert!(shape.fragments <= few, "{} fragments", shape.fragments);
            assert!(
                wanted > 0 || used.recall > 0.999,
                "a scan finds the nearest rows"
            );
        }
        text.push(used.text);
    }
    report.push_str(&repair);
    report.push_str(
        "\nFull-text answers against the ones before.\n\n\
         | table | queries | the same | only the order of equal scores | largest score change |\n\
         |---|---|---|---|---|\n",
    );
    for (name, got) in [
        ("a compaction with the parts in place", &control),
        ("repaired", &text[1]),
    ] {
        let c = compare(&text[0], got);
        writeln!(
            report,
            "| {name} | {} | {} | {} | {:.3} % |",
            got.len(),
            c.same,
            c.ties,
            c.moved * 100.0
        )
        .unwrap();
    }
    publish(&report);
    let c = compare(&text[0], &text[1]);
    assert_eq!(
        c.same + c.ties,
        text[0].len(),
        "the repair moved a full-text score"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: minutes of CPU time and a few GB of disk"]
async fn storing_a_document_again() {
    let docs = setting("KB_UPSERT_DOCS", 5_000);
    let updates = setting("KB_UPSERT_RECAPTURES", 200).div_ceil(PER_UPDATE);
    assert!(docs > 0 && updates > 0, "nothing to measure");
    let captures = updates * PER_UPDATE;
    let vocabulary = Vocabulary::new();
    let queries = vocabulary.queries();

    let base = tempfile::tempdir().unwrap();
    {
        let storage = open(base.path()).await;
        for first in (0..docs).step_by(250) {
            let batch: Vec<Doc> = (first..docs.min(first + 250))
                .map(|session| capture(&vocabulary, session, 0))
                .collect();
            storage.upsert_docs(&batch).await.unwrap();
        }
        storage.compact_all().await.unwrap();
        // After the compaction, as in a corpus that has been in use: the
        // coordinates are in files of their own.
        let atlas: Vec<(String, f32, f32, i16)> = (0..docs)
            .filter_map(|session| {
                atlas_of(session).map(|(x, y, cluster)| (session_id(session), x, y, cluster))
            })
            .collect();
        storage.update_atlas(&atlas).await.unwrap();
        storage.update_fts_index().await.unwrap();
    }
    let (base_files, base_bytes) = on_disk(base.path());

    let mut report = format!(
        "## Storing a document again\n\n\
         {docs} documents, {:.0} MiB without indexes, {captures} captures of existing rows one \
         at a time, an index update after every {PER_UPDATE}. Read and written are per capture \
         and count what the page cache answered. Files and MiB added are what all captures and \
         index updates left behind, old versions included, index files not.\n\n\
         | way | p50 ms | p95 ms | max ms | read MiB | reads | written MiB | files added \
         | MiB added | fragments | rows the text index lacks | index update ms | compaction ms \
         | compaction written MiB | same rows | same answers |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
        mib(base_bytes),
    );
    let mut reference: Option<(Rows, Vec<Hits>)> = None;
    for way in Way::ALL {
        let dir = tempfile::tempdir().unwrap();
        copy_tree(base.path(), dir.path());
        let cost = replay(way, dir.path(), &vocabulary, docs, updates).await;
        let (files, bytes) = on_disk(dir.path());
        let storage = open(dir.path()).await;
        let fragments = storage.dataset_stats().await.unwrap().fragments;
        let table_rows = rows(&storage, docs).await;
        let end = (table_rows, answers(&storage, &queries).await);
        let before = Io::now();
        let started = Instant::now();
        storage.compact_all().await.unwrap();
        let compaction = started.elapsed();
        let compaction_written = Io::now().since(before).written;

        let want = reference.get_or_insert_with(|| {
            let (rows, hits) = &end;
            let atlas: Vec<(String, Atlas)> = (0..docs)
                .map(|session| {
                    let at = atlas_of(session);
                    let atlas = (at.map(|a| a.0), at.map(|a| a.1), at.map(|a| a.2));
                    (session_id(session), atlas)
                })
                .collect();
            assert!(rows.atlas == atlas, "a capture changed an atlas coordinate");
            assert_eq!(rows.documents.len(), docs);
            assert!(hits.iter().any(|hits| !hits.is_empty()), "nothing found");
            end.clone()
        });
        let yes = |same: bool| if same { "yes" } else { "NO" };
        writeln!(
            report,
            "| {} | {:.1} | {:.1} | {:.1} | {:.2} | {:.0} | {:.2} | {} | {:.1} | {fragments} \
             | {:.0} | {:.0} | {:.0} | {:.1} | {} | {} |",
            way.label(),
            millis(cost.times[captures / 2]),
            millis(cost.times[captures * 95 / 100]),
            millis(cost.times[captures - 1]),
            mib(cost.read) / captures as f64,
            cost.reads as f64 / captures as f64,
            mib(cost.written) / captures as f64,
            files - base_files,
            mib(bytes - base_bytes),
            cost.unindexed as f64 / updates as f64,
            millis(cost.update) / updates as f64,
            millis(compaction),
            mib(compaction_written),
            yes(end.0 == want.0),
            yes(same_answers(&want.1, &end.1)),
        )
        .unwrap();
    }
    publish(&report);
}

//! What it costs to keep the full-text indexes current while rows are written
//! again and again, and what each way of doing it does to the ranking (ignored;
//! run explicitly, or through `.github/workflows/perf-fts.yml`).
//!
//!   cargo test --profile fast -p kb-core --test fts_upkeep -- --ignored --nocapture
//!
//! The corpus has the shape of captured sessions: five text columns, `code` up
//! to 32 KiB. Rows are then captured again in small groups, mostly the same few
//! sessions, and the indexes are updated after each group. Every way starts from
//! a copy of one table and replays the same writes, so all of them end with the
//! same rows. The first way trains the indexes over the whole table each time;
//! its answers are the ones the others are compared with.
//!
//! `KB_FTS_DOCS` and `KB_FTS_RECAPTURES` change the size. CPU time is read from
//! `/proc`, so this runs on Linux only.

use kb_core::boundary_search::fts_index_params;
use kb_core::storage::lance::{LanceOptions, Storage, TABLE_NAME};
use kb_core::storage::schema::Doc;
use lance::index::{CreateIndexBuilder, DatasetIndexExt};
use lance_index::IndexType;
use lancedb::index::scalar::BTreeIndexBuilder;
use lancedb::index::Index;
use lancedb::table::{OptimizeAction, OptimizeOptions};
use lancedb::Table;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

const TEXT_COLUMNS: [&str; 5] = ["title", "body", "headings", "code", "prompt"];
const SCALAR_COLUMNS: [&str; 3] = ["id", "path", "kb_session"];
const WORDS: usize = 40_000;
const QUERIES: usize = 200;
/// Hits fetched per query; the first ten are the ones a person sees.
const DEPTH: u32 = 50;
/// Captures that land between two index updates.
const PER_UPDATE: usize = 10;
/// Sessions in use while the captures are replayed.
const ACTIVE: usize = 40;
/// A fragment with fewer rows than this shares one index segment with the other
/// small ones (see [`Way::TouchedParts`]).
const LARGE_FRAGMENT: usize = 1_000;

/// SplitMix64: the same numbers on every machine and in every run.
struct Rng(u64);

impl Rng {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.draw() % n as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.draw() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Made-up words whose frequencies fall off with their rank as in real text.
struct Vocabulary {
    words: Vec<String>,
    cumulative: Vec<f64>,
}

impl Vocabulary {
    fn new() -> Self {
        const CONSONANTS: &[u8; 20] = b"bcdfghjklmnpqrstvwxz";
        const VOWELS: &[u8; 5] = b"aeiou";
        let mut words = Vec::with_capacity(WORDS);
        let mut cumulative = Vec::with_capacity(WORDS);
        let mut total = 0.0;
        for rank in 0..WORDS {
            // Three of a hundred syllables. The factor shares no divisor with
            // a million, so no word comes twice.
            let mut code = (rank * 7_919 + 104_729) % 1_000_000;
            let mut word = String::with_capacity(6);
            for _ in 0..3 {
                word.push(CONSONANTS[code % 100 / 5] as char);
                word.push(VOWELS[code % 5] as char);
                code /= 100;
            }
            words.push(word);
            total += (rank as f64 + 2.7).powf(-1.07);
            cumulative.push(total);
        }
        Self { words, cumulative }
    }

    fn word(&self, rng: &mut Rng) -> &str {
        let at = rng.unit() * self.cumulative[WORDS - 1];
        let rank = self.cumulative.partition_point(|c| *c <= at);
        &self.words[rank.min(WORDS - 1)]
    }

    fn text(&self, rng: &mut Rng, bytes: usize) -> String {
        let mut out = String::with_capacity(bytes + 16);
        while out.len() < bytes {
            if !out.is_empty() {
                out.push(' ');
            }
            // A transcript is full of ids and hashes that occur once.
            if rng.below(30) == 0 {
                write!(out, "{:08x}", rng.draw() as u32).unwrap();
            } else {
                out.push_str(self.word(rng));
            }
        }
        out
    }

    /// A text whose end changes with every capture while its start stays.
    fn growing(&self, stable: &mut Rng, fresh: &mut Rng, bytes: usize) -> String {
        let mut out = self.text(stable, bytes * 6 / 10);
        out.push(' ');
        out.push_str(&self.text(fresh, bytes * 4 / 10));
        out
    }

    fn capture(&self, session: usize, revision: usize) -> Doc {
        let mut stable = Rng(session as u64 + 1);
        let mut fresh = Rng(((session as u64 + 1) << 32) | (revision as u64 + 1));
        let id = format!("s{session:05}");
        let mut doc = Doc::placeholder(id.clone(), format!("/bench/{id}.html"));
        doc.title = self.text(&mut stable, 50);
        doc.headings = self.text(&mut stable, 300);
        doc.prompt = (stable.below(3) == 0).then(|| self.text(&mut stable, 600));
        let body = 2_000 + stable.below(4_000);
        doc.body = self.growing(&mut stable, &mut fresh, body);
        let code = 4_096 + stable.below(28_672);
        doc.code = self.growing(&mut stable, &mut fresh, code);
        doc.kb_session = Some(id);
        doc
    }

    /// One to four words, common and rare ones alike.
    fn queries(&self) -> Vec<String> {
        let mut rng = Rng(0x5EED);
        (0..QUERIES)
            .map(|_| {
                let words: Vec<&str> = (0..1 + rng.below(4))
                    .map(|_| {
                        let rank = (WORDS as f64).powf(0.2 + 0.8 * rng.unit());
                        self.words[(rank as usize).min(WORDS - 1)].as_str()
                    })
                    .collect();
                words.join(" ")
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Every column over the whole table, as every edit used to cause.
    Train,
    /// What the daemon does: `Storage::update_fts_index`.
    Shipped,
    /// Lance's merge. Entries of deleted rows stay in the index.
    LanceMerge,
    /// Lance's append: the new rows become an index segment of their own.
    LanceAppend,
    /// One segment per large fragment and one for all the small ones; only the
    /// segments that lost or gained rows are trained again.
    TouchedParts,
    /// No update at all: every search scans the rows the indexes lack.
    Never,
}

impl Way {
    const ALL: [Way; 6] = [
        Way::Train,
        Way::Shipped,
        Way::LanceMerge,
        Way::LanceAppend,
        Way::TouchedParts,
        Way::Never,
    ];

    fn label(self) -> &'static str {
        match self {
            Way::Train => "train again over all text (reference)",
            Way::Shipped => "shipped: remove dead rows, add new ones",
            Way::LanceMerge => "lance merge, dead rows stay counted",
            Way::LanceAppend => "lance append, one more segment each time",
            Way::TouchedParts => "train only the touched parts",
            Way::Never => "no update, new rows scanned",
        }
    }

    async fn update(self, storage: &Storage) {
        if self == Way::Never {
            return;
        }
        if self == Way::Shipped {
            storage.update_fts_index().await.unwrap();
            return;
        }
        let table = open_table(storage).await;
        match self {
            Way::Train => {
                for column in TEXT_COLUMNS {
                    table
                        .create_index(&[column], Index::FTS(fts_index_params()))
                        .execute()
                        .await
                        .unwrap();
                }
            }
            Way::LanceMerge => optimize(&table, OptimizeOptions::merge(1)).await,
            Way::LanceAppend => optimize(&table, OptimizeOptions::append()).await,
            Way::TouchedParts => train_touched_parts(&table).await,
            Way::Shipped | Way::Never => unreachable!("returned above"),
        }
        // `update_fts_index` keeps the scalar indexes current as well.
        for column in SCALAR_COLUMNS {
            table
                .create_index(&[column], Index::BTree(BTreeIndexBuilder::default()))
                .execute()
                .await
                .unwrap();
        }
    }
}

fn index_name(column: &str) -> String {
    format!("{column}_idx")
}

/// A handle of its own, at the version on disk. The storage's handle does not
/// see what this one commits, so the storage is opened again after an update.
async fn open_table(storage: &Storage) -> Table {
    storage
        .connection()
        .open_table(TABLE_NAME)
        .execute()
        .await
        .unwrap()
}

async fn optimize(table: &Table, options: OptimizeOptions) {
    let names = Vec::from(TEXT_COLUMNS.map(index_name));
    table
        .optimize(OptimizeAction::Index(options.index_names(names)))
        .await
        .unwrap();
}

async fn train_touched_parts(table: &Table) {
    let wrapper = table.dataset().expect("a local table");
    let mut dataset = (*wrapper.get().await.unwrap()).clone();
    let params = fts_index_params();
    for column in TEXT_COLUMNS {
        let name = index_name(column);
        let segments = dataset.load_indices_by_name(&name).await.unwrap();
        let (large, small): (Vec<_>, Vec<_>) = dataset
            .fragments()
            .iter()
            .cloned()
            .partition(|f| f.physical_rows.unwrap_or(0) >= LARGE_FRAGMENT);
        let mut parts: Vec<_> = large.into_iter().map(|f| vec![f]).collect();
        if !small.is_empty() {
            parts.push(small);
        }
        let mut trained = Vec::new();
        for part in parts {
            let mut ids: Vec<u32> = part.iter().map(|f| f.id as u32).collect();
            ids.sort_unstable();
            let current = segments.iter().any(|segment| {
                let covers: Vec<u32> = segment.fragment_bitmap.iter().flatten().collect();
                let trained_at = segment.dataset_version;
                let lost_rows = part
                    .iter()
                    .filter_map(|f| f.deletion_file.as_ref())
                    .any(|deleted| deleted.read_version >= trained_at);
                covers == ids && !lost_rows
            });
            if current {
                continue;
            }
            let kind = IndexType::Inverted;
            let mut build = CreateIndexBuilder::new(&mut dataset, &[column], kind, &params)
                .name(name.clone())
                .replace(true)
                .fragments(ids);
            trained.push(build.execute_uncommitted().await.unwrap());
        }
        if !trained.is_empty() {
            dataset
                .commit_existing_index_segments(&name, column, trained)
                .await
                .unwrap();
        }
    }
    wrapper.update(dataset);
}

#[derive(Default)]
struct Cost {
    wall: Duration,
    cpu: Duration,
    written: u64,
}

/// Replay every capture in `dir`, updating the indexes `way` after each group.
async fn replay(way: Way, dir: &Path, words: &Vocabulary, docs: usize, updates: usize) -> Cost {
    let indices = dir.join(format!("{TABLE_NAME}.lance")).join("_indices");
    if way == Way::TouchedParts {
        // The change of layout happens once and is not part of the upkeep.
        train_touched_parts(&open_table(&open(dir).await).await).await;
    }
    let mut pick = Rng(0xCAFE);
    let mut cost = Cost::default();
    for update in 0..updates {
        let storage = open(dir).await;
        for nth in 0..PER_UPDATE {
            // Four captures in five belong to a session that is in use.
            let session = if pick.below(5) > 0 {
                docs - 1 - pick.below(ACTIVE.min(docs))
            } else {
                pick.below(docs)
            };
            let doc = words.capture(session, 1 + update * PER_UPDATE + nth);
            storage.upsert_docs(&[doc]).await.unwrap();
        }
        let bytes = tree_bytes(&indices);
        let cpu = cpu_time();
        let started = Instant::now();
        way.update(&storage).await;
        cost.wall += started.elapsed();
        cost.cpu += cpu_time().saturating_sub(cpu);
        // Nothing deletes an index directory here, so growth is what was written.
        cost.written += tree_bytes(&indices).saturating_sub(bytes);
    }
    cost
}

async fn open(dir: &Path) -> Storage {
    let options = LanceOptions {
        index_rebuild_min_secs: 0,
        ..LanceOptions::default()
    };
    Storage::open_with_options(dir, None, options)
        .await
        .unwrap()
}

/// Bytes and number of the full-text index segments in use.
async fn index_size(dir: &Path) -> (u64, usize) {
    let table = open_table(&open(dir).await).await;
    let wrapper = table.dataset().expect("a local table");
    let dataset = wrapper.get().await.unwrap();
    let names: HashSet<String> = TEXT_COLUMNS.map(index_name).into_iter().collect();
    let indices = dataset.load_indices().await.unwrap();
    let used: Vec<u64> = indices
        .iter()
        .filter(|index| names.contains(&index.name))
        .map(|index| index.total_size_bytes().unwrap_or(0))
        .collect();
    (used.iter().sum(), used.len())
}

type Hits = Vec<(String, f32)>;

async fn search(storage: &Storage, query: &str) -> Hits {
    storage
        .bm25_query(query, DEPTH, false)
        .await
        .unwrap()
        .into_iter()
        .map(|hit| (hit.id, hit.score.unwrap_or(0.0)))
        .collect()
}

/// The answers to every query, and how long each took once the caches are warm.
async fn answers(dir: &Path, queries: &[String]) -> (Vec<Hits>, Vec<Duration>) {
    let storage = open(dir).await;
    let mut hits = Vec::with_capacity(queries.len());
    for query in queries {
        hits.push(search(&storage, query).await);
    }
    let mut times = Vec::with_capacity(queries.len());
    for query in queries {
        let started = Instant::now();
        search(&storage, query).await;
        times.push(started.elapsed());
    }
    times.sort_unstable();
    (hits, times)
}

struct Agreement {
    /// Part of the reference's first ten hits that are among the first ten.
    top_ten: f64,
    /// Kendall's tau over the hits both answers hold: 1 = same order.
    order: f64,
    /// Largest change of a score, relative to the reference's.
    score: f32,
}

fn agreement(reference: &[Hits], answers: &[Hits]) -> Agreement {
    let mut top_ten = Vec::new();
    let mut order = Vec::new();
    let mut score = 0.0f32;
    for (want, got) in reference.iter().zip(answers) {
        if want.is_empty() {
            continue;
        }
        let first: HashSet<&str> = want.iter().take(10).map(|(id, _)| id.as_str()).collect();
        let kept = got
            .iter()
            .take(10)
            .filter(|(id, _)| first.contains(id.as_str()))
            .count();
        top_ten.push(kept as f64 / first.len() as f64);

        let places: HashMap<&str, (usize, f32)> = got
            .iter()
            .enumerate()
            .map(|(place, (id, score))| (id.as_str(), (place, *score)))
            .collect();
        let mut common = Vec::new();
        for (id, wanted) in want {
            if let Some((place, scored)) = places.get(id.as_str()) {
                common.push(*place);
                score = score.max((scored - wanted).abs() / wanted.max(f32::EPSILON));
            }
        }
        let pairs = common.len() * common.len().saturating_sub(1) / 2;
        if pairs > 0 {
            let kept = (0..common.len())
                .flat_map(|i| (i + 1..common.len()).map(move |j| (i, j)))
                .filter(|(i, j)| common[*i] < common[*j])
                .count();
            order.push(2.0 * kept as f64 / pairs as f64 - 1.0);
        }
    }
    let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len().max(1) as f64;
    Agreement {
        top_ten: mean(&top_ten),
        order: mean(&order),
        score,
    }
}

/// User and system time of this process, all threads together.
fn cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("needs Linux's /proc");
    let (_, fields) = stat.rsplit_once(')').unwrap();
    let ticks: u64 = fields
        .split_whitespace()
        .skip(11)
        .take(2)
        .map(|ticks| ticks.parse::<u64>().unwrap())
        .sum();
    // Linux reports these in hundredths of a second whatever the kernel uses.
    Duration::from_millis(ticks * 10)
}

fn tree_bytes(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry.unwrap();
        let target = to.join(entry.path().strip_prefix(from).unwrap());
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn setting(name: &str, default: usize) -> usize {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value.parse().expect(name),
        _ => default,
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Print the report, and add it to the job summary when GitHub asks for one.
fn publish(report: &str) {
    println!("{report}");
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        let mut summary = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        summary.write_all(report.as_bytes()).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: minutes of CPU time and a few GB of disk"]
async fn full_text_index_upkeep() {
    let docs = setting("KB_FTS_DOCS", 5_000);
    let updates = setting("KB_FTS_RECAPTURES", 200).div_ceil(PER_UPDATE);
    assert!(docs > 0 && updates > 0, "nothing to measure");
    let vocabulary = Vocabulary::new();
    let queries = vocabulary.queries();

    let base = tempfile::tempdir().unwrap();
    let mut text = 0;
    {
        let storage = open(base.path()).await;
        for first in (0..docs).step_by(250) {
            let batch: Vec<Doc> = (first..docs.min(first + 250))
                .map(|session| vocabulary.capture(session, 0))
                .collect();
            text += batch
                .iter()
                .map(|d| (d.title.len() + d.body.len() + d.headings.len() + d.code.len()) as u64)
                .sum::<u64>();
            storage.upsert_docs(&batch).await.unwrap();
        }
        storage.compact_all().await.unwrap();
        storage.update_fts_index().await.unwrap();
    }

    let mut report = format!(
        "## Keeping the full-text indexes current\n\n\
         {docs} documents, {:.0} MiB of text, {} captures of existing rows, an update after \
         every {PER_UPDATE}. Costs are per update. Agreement is with the first line, over \
         {QUERIES} queries.\n\n\
         | way | wall ms | CPU ms | written MiB | index MiB | segments | query p50 ms \
         | query p95 ms | same top 10 | order (tau) | largest score change |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
        mib(text),
        updates * PER_UPDATE,
    );
    let mut reference: Vec<Hits> = Vec::new();
    let mut shipped = f32::MAX;
    let mut same_hits = false;
    for way in Way::ALL {
        let dir = tempfile::tempdir().unwrap();
        copy_tree(base.path(), dir.path());
        let cost = replay(way, dir.path(), &vocabulary, docs, updates).await;
        let (size, segments) = index_size(dir.path()).await;
        let (hits, times) = answers(dir.path(), &queries).await;
        if way == Way::Train {
            reference = hits.clone();
            assert!(
                reference.iter().any(|hits| !hits.is_empty()),
                "no query found anything"
            );
        }
        let agreement = agreement(&reference, &hits);
        if way == Way::Shipped {
            shipped = agreement.score;
            // Scores are compared for the hits both answers hold, so a lost one
            // has to be looked for by itself.
            same_hits = hits.iter().map(Vec::len).eq(reference.iter().map(Vec::len));
        }
        writeln!(
            report,
            "| {} | {:.0} | {:.0} | {:.1} | {:.1} | {segments} | {:.1} | {:.1} \
             | {:.1} % | {:.4} | {:.3} % |",
            way.label(),
            millis(cost.wall) / updates as f64,
            millis(cost.cpu) / updates as f64,
            mib(cost.written) / updates as f64,
            mib(size),
            millis(times[times.len() / 2]),
            millis(times[times.len() * 95 / 100]),
            agreement.top_ten * 100.0,
            agreement.order,
            agreement.score * 100.0,
        )
        .unwrap();
    }
    publish(&report);
    assert!(same_hits, "the shipped update lost or gained hits");
    assert!(
        shipped < 1e-4,
        "the shipped update moved a score by {shipped}, it must move none"
    );
}

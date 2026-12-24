//! The made-up corpus of captured sessions that the hand-started measurements
//! share, and the small helpers around it.

// Each measurement is a crate of its own and uses a part of this.
#![allow(dead_code)]

use kb_core::storage::schema::Doc;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

const WORDS: usize = 40_000;
pub const QUERIES: usize = 200;
/// Sessions in use while the captures are replayed.
const ACTIVE: usize = 40;

/// SplitMix64: the same numbers on every machine and in every run.
pub struct Rng(pub u64);

impl Rng {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.draw() % n as u64) as usize
    }

    pub fn unit(&mut self) -> f64 {
        (self.draw() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The session captured next: four captures in five belong to one in use.
pub fn next_session(pick: &mut Rng, docs: usize) -> usize {
    if pick.below(5) > 0 {
        docs - 1 - pick.below(ACTIVE.min(docs))
    } else {
        pick.below(docs)
    }
}

pub fn session_id(session: usize) -> String {
    format!("s{session:05}")
}

/// Made-up words whose frequencies fall off with their rank as in real text.
pub struct Vocabulary {
    words: Vec<String>,
    cumulative: Vec<f64>,
}

impl Vocabulary {
    pub fn new() -> Self {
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

    pub fn capture(&self, session: usize, revision: usize) -> Doc {
        let mut stable = Rng(session as u64 + 1);
        let mut fresh = Rng(((session as u64 + 1) << 32) | (revision as u64 + 1));
        let id = session_id(session);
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
    pub fn queries(&self) -> Vec<String> {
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

pub fn tree_bytes(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

pub fn copy_tree(from: &Path, to: &Path) {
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

pub fn setting(name: &str, default: usize) -> usize {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value.parse().expect(name),
        _ => default,
    }
}

pub fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

pub fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Print the report, and add it to the job summary when GitHub asks for one.
pub fn publish(report: &str) {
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

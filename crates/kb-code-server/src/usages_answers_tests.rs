//! What `usages/1` and `usages/2` answer, byte for byte, for names of three
//! languages. The recording was made by the code that parsed every file, before
//! the ladder learned to parse only what an answer shows. It must not change
//! for speed.
//!
//! `USAGES_UPDATE_GOLDEN=1` writes the recording again. Do that only for a
//! change that is meant to change the answers.

use super::*;
use crate::config::{RepoEntry, ScopesSection};
use crate::frameworks::{EdgeKind, FrameworkEdge, Trust, RAILS_LENS_GRAMMAR_VERSION};

struct Fixture {
    _state: tempfile::TempDir,
    root: tempfile::TempDir,
    store: Store,
    repo: RepoEntry,
    repo_id: i64,
    /// Where the queried file is read; `None` is the work tree.
    rev: Option<&'static str>,
}

impl Fixture {
    fn new() -> Self {
        let state = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&state.path().join("index.db")).unwrap();
        let repo = RepoEntry {
            name: "fixture".to_string(),
            path: root.path().to_path_buf(),
            projects: Vec::new(),
        };
        let repo_id = store
            .upsert_repo("fixture", root.path().to_str().unwrap())
            .unwrap();
        Self {
            _state: state,
            root,
            store,
            repo,
            repo_id,
            rev: None,
        }
    }

    /// Write the file and index it, as ingest does.
    fn file(&self, path: &str, bytes: &[u8]) {
        let abs = self.root.path().join(path);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(abs, bytes).unwrap();
        let lang = crate::lang::detect(path, Some(bytes)).unwrap();
        let blob = crate::ingest::git_blob_hash(bytes);
        let size = bytes.len() as u64;
        let store = &self.store;
        store
            .upsert_file(self.repo_id, path, &blob, lang.id, size)
            .unwrap();
        let symbols = crate::extract::extract_symbols(lang.id, bytes).unwrap();
        store
            .replace_symbols(&blob, lang.symbol_salt, &symbols)
            .unwrap();
        let occurrences = crate::occurrences::extract_occurrences(lang.id, bytes).unwrap();
        store
            .replace_occurrences(&blob, lang.symbol_salt, &occurrences)
            .unwrap();
    }

    fn imports(&self, from: &str, to: &str) {
        let id = |path| self.store.file_id(self.repo_id, path).unwrap().unwrap();
        self.store
            .replace_import_edges(id(from), &[("spec".to_string(), id(to))])
            .unwrap();
    }

    fn v1(&self, at: (&str, u32, u32), limit: usize) -> String {
        let (path, line, col) = at;
        let out = usages_at(
            &self.store,
            &self.repo,
            self.repo_id,
            path,
            line,
            col,
            self.rev,
            limit,
        );
        serde_json::to_string(&out.unwrap_or_else(|e| panic!("{at:?}: {e:?}"))).unwrap()
    }

    fn v2(&self, at: (&str, u32, u32), limit: usize) -> String {
        let (path, line, col) = at;
        let out = crate::usages2::usages2_at(
            &self.store,
            &self.repo,
            self.repo_id,
            path,
            line,
            col,
            self.rev,
            &ScopesSection::default(),
            limit,
        );
        serde_json::to_string(&out.unwrap_or_else(|e| panic!("{at:?}: {e:?}"))).unwrap()
    }

    /// `v1` from the ladder that reads every row, cut afterwards.
    fn v1_of_all(&self, at: (&str, u32, u32), limit: usize) -> String {
        let (path, line, col) = at;
        let core = usages_core(
            &self.store,
            &self.repo,
            self.repo_id,
            path,
            line,
            col,
            self.rev,
            Rows::All,
        );
        let core = core.unwrap_or_else(|e| panic!("{at:?}: {e:?}"));
        serde_json::to_string(&project_v1(core, limit)).unwrap()
    }
}

const QUESTIONS: &[(&str, (&str, u32, u32))] = &[
    ("rust, common", ("src/widget.rs", 4, 11)),
    ("rust, no number of arguments", ("src/widget.rs", 1, 11)),
    ("rust, rare", ("src/widget.rs", 10, 7)),
    ("rust, local", ("src/widget.rs", 12, 4)),
    ("rust, from a caller", ("far/caller.rs", 4, 12)),
    ("ruby, common", ("app/models/invoice.rb", 2, 6)),
    ("ruby, constant", ("app/models/invoice.rb", 1, 6)),
    ("ruby, local", ("app/models/invoice.rb", 4, 4)),
    ("typescript, common", ("web/api.ts", 1, 16)),
    ("typescript, rare", ("web/api.ts", 5, 16)),
];

/// Every way a file can stand to a definition: beside it, importing it,
/// imported by it, unrelated, vendored, a test, gone, not to be read, not
/// UTF-8. The files are out of order, so that the order comes from the ladder.
fn three_languages() -> Fixture {
    let f = Fixture::new();
    f.file(
        "src/widget.rs",
        b"pub struct Widget;

impl Widget {
    pub fn make(size: i32) -> Widget {
        let _ = size;
        Widget
    }
}

pub fn rarely(widget: &mut Widget) -> i32 {
    let mut total = 0;
    total += 1;
    let seen = total;
    make(seen);
    seen
}
",
    );
    f.file(
        "src/near.rs",
        b"fn near(make: i32) {
    make(1);
    make(1, 2);
    Widget::make(3);
    Widget::make();
    outer(make(4), make(5, 6));
    make = other;
    let held = &mut make;
    rarely(&mut widget);
    // make(7) and \"make\"
    let said = \"make(8)\";
}
",
    );
    f.file(
        "src/other_def.rs",
        b"pub fn make() -> i32 {
    1
}

pub struct Widget {
    pub make: i32,
}
",
    );
    f.file(
        "far/caller.rs",
        b"use crate::widget::Widget;

fn caller() {
    Widget::make(1);
    Widget::make(1, 2, 3);
    let w: Widget = Widget::make(9);
}
",
    );
    f.file(
        "far/stranger.rs",
        b"fn stranger() {
    make(1);
    make(1, 2);
    make += 1;
    self.make.make();
    Widget::new();
}
",
    );
    f.file(
        "tests/widget_test.rs",
        b"fn t() {
    make(1);
}
",
    );
    f.file("vendor/copy.rs", b"fn v() {\n    make(1);\n}\n");
    f.file(
        "src/latin.rs",
        b"// caf\xe9\nfn latin() {\n    make(1);\n    make(1, 2);\n}\n",
    );
    f.file(
        "far/latin.rs",
        b"// caf\xe9\nfn latin() {\n    make(1);\n    make = 2;\n}\n",
    );
    f.file(
        "src/gone.rs",
        b"fn gone() {\n    make(1);\n    make(1, 2);\n}\n",
    );
    f.file("far/gone.rs", b"fn gone() {\n    make(1);\n}\n");
    f.file(
        "config/credentials/held.rs",
        b"fn held() {\n    make(1);\n    make = 2;\n}\n",
    );
    f.imports("far/caller.rs", "src/widget.rs");
    f.imports("src/widget.rs", "vendor/copy.rs");

    f.file(
        "app/models/invoice.rb",
        b"class Invoice < Record
  def total(rate)
    amount = rate
    amount += 1
    report(amount)
    total(amount)
    amount
  end
end
",
    );
    f.file(
        "app/models/order.rb",
        b"class Order < Invoice
  include Invoice
  alias total sum

  def pay
    total(1)
    total(1, 2)
    invoice.total(3)
    Invoice.new.total
    total = 4
    total << 5
    total.freeze!
  rescue Invoice => e
    total
  end
end
",
    );
    f.file(
        "lib/report.rb",
        b"def report(invoice)
  invoice.total(1)
  invoice.total
  total += 1
  Invoice.new
end
",
    );
    f.file("spec/invoice_spec.rb", b"Invoice.new.total(2)\n");
    f.file(
        "config/credentials/held.rb",
        b"invoice.total(1)\ntotal = 2\n",
    );
    for (src, line, kind, trust) in [
        (
            "app/models/order.rb",
            2,
            EdgeKind::ConcernInclude,
            Trust::Likely,
        ),
        ("lib/gone.rb", 5, EdgeKind::Association, Trust::Candidate),
    ] {
        let edge = FrameworkEdge {
            kind,
            src_path: src.to_string(),
            src_line: Some(line),
            src_symbol: None,
            dst_kind: Some("model".to_string()),
            dst_path: Some("app/models/invoice.rb".to_string()),
            dst_symbol: None,
            trust,
            extra_json: None,
        };
        f.store
            .replace_rails_edges(
                f.repo_id,
                src,
                "blob-of-the-edge",
                RAILS_LENS_GRAMMAR_VERSION,
                &[edge],
            )
            .unwrap();
    }

    f.file(
        "web/api.ts",
        b"export function load(id: string): number {
  return id.length;
}

export function seldom() {
  let count = 0;
  count++;
  return load(String(count));
}
",
    );
    f.file(
        "web/page.tsx",
        b"import { load } from './api';

export const Page = () => <p onClick={() => load('a')}>{load('a', 'b')}</p>;
",
    );
    f.file(
        "web/near.ts",
        b"load('a');
api.load('a', 'b');
load = undefined;
load += 1;
new load('a');
const held = { load };
seldom();
",
    );
    f.file(
        "other/far.ts",
        b"load('a');
load();
load = 2;
const { load: mine } = api;
",
    );
    f.file("other/plain.js", b"load('a');\nload++;\n");

    for gone in ["src/gone.rs", "far/gone.rs"] {
        std::fs::remove_file(f.root.path().join(gone)).unwrap();
    }
    f
}

#[test]
fn the_answers_are_the_recorded_ones() {
    let f = three_languages();
    let mut said = String::new();
    for (question, at) in QUESTIONS {
        for limit in [1, 3, 500] {
            for (version, body) in [("1", f.v1(*at, limit)), ("2", f.v2(*at, limit))] {
                // A row per line, so that a difference can be read.
                let body = body.replace("},{", "},\n{");
                said.push_str(&format!(
                    "# {question}, limit {limit}, v{version}\n{body}\n"
                ));
            }
        }
    }
    let golden =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usages.golden.txt");
    if std::env::var_os("USAGES_UPDATE_GOLDEN").is_some() {
        std::fs::write(&golden, &said).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&golden).unwrap();
    let differs = said.lines().zip(recorded.lines()).position(|(a, b)| a != b);
    if let Some(i) = differs {
        let line = |text: &str| text.lines().nth(i).unwrap_or_default().to_string();
        panic!(
            "line {} of the recording\nrecorded: {}\nanswered: {}",
            i + 1,
            line(&recorded),
            line(&said)
        );
    }
    assert_eq!(said, recorded);
}

#[test]
fn reading_only_the_shown_rows_shows_the_same_rows() {
    let f = three_languages();
    for (question, at) in QUESTIONS {
        for limit in [1, 2, 3, 5, 500] {
            let all = f.v1_of_all(*at, limit);
            assert_eq!(f.v1(*at, limit), all, "{question}, limit {limit}");
        }
    }
}

const COMMON: (&str, u32, u32) = ("lib/def.rs", 1, 7);

/// One definition, one file beside it, and `strangers` files without any tie
/// to it, each with `calls` references.
fn a_common_name(strangers: usize, calls: usize) -> Fixture {
    let f = Fixture::new();
    f.file(
        "lib/def.rs",
        b"pub fn make(size: i32) -> i32 {\n    size\n}\n",
    );
    f.file(
        "lib/near.rs",
        b"fn near() {\n    make(1);\n    make(1, 2);\n}\n",
    );
    for i in 0..strangers {
        // Not the same bytes twice: equal files share their index rows.
        let body = "    make(1);\n    make = 2;\n".repeat(calls / 2);
        let text = format!("fn stranger_{i}() {{\n{body}}}\n");
        f.file(&format!("s{i:03}/user.rs"), text.as_bytes());
    }
    f
}

#[test]
fn the_cap_hides_rows_and_changes_none() {
    // 30 files of 40 references and one odd call: more than the cap of 500,
    // which falls inside a file.
    let f = a_common_name(30, 40);
    for limit in [1, 41, MAX_LIMIT] {
        let cut = f.v1(COMMON, limit);
        assert_eq!(cut, f.v1_of_all(COMMON, limit), "limit {limit}");
        let cut: serde_json::Value = serde_json::from_str(&cut).unwrap();
        assert_eq!(cut["total_candidate"], 1201);
        assert_eq!(cut["truncated"], true);
        let rows = cut["candidate"].as_array().unwrap();
        assert_eq!(rows.len(), limit);
        assert!(rows
            .iter()
            .all(|r| !r["context"].as_str().unwrap().is_empty()));
        assert!(rows.iter().all(|r| !r["access"].is_null()));
    }
}

#[test]
fn a_file_is_parsed_only_for_rows_that_are_shown() {
    let parses = |strangers: usize, ask: &dyn Fn(&Fixture)| {
        let f = a_common_name(strangers, 2);
        crate::lang::test_reset_parse_count();
        ask(&f);
        crate::lang::test_parse_count()
    };
    let v1 = |strangers, limit| {
        parses(strangers, &|f| {
            f.v1(COMMON, limit);
        })
    };
    let v2 = |strangers| {
        parses(strangers, &|f| {
            f.v2(COMMON, 1);
        })
    };
    // The odd call in `lib/near.rs` comes first, then two rows per file.
    let shows_none = v1(40, 1);
    assert_eq!(shows_none, v1(5, 1), "hidden files cost nothing");
    assert_eq!(v1(40, 3), shows_none + 1);
    assert_eq!(v1(40, 5), shows_none + 2);
    // `usages/2` counts the kinds of all rows: one parse for each file.
    assert_eq!(v2(40), v2(5) + 35);
}

/// Path, line, column, kind in `usages/2`, access and text of each row.
fn told(answer: &str, class: &str) -> Vec<String> {
    let answer: serde_json::Value = serde_json::from_str(answer).unwrap();
    let rows = answer[class].as_array().unwrap().iter();
    let word = |v: &serde_json::Value| v.as_str().unwrap_or("-").to_string();
    rows.map(|r| {
        let (path, kind) = (word(&r["path"]), word(&r["kind"]));
        let (access, context) = (word(&r["access"]), word(&r["context"]));
        let (line, col) = (&r["line"], &r["col"]);
        format!("{path}:{line}:{col} {kind} {access} | {context}")
    })
    .collect()
}

/// The rows a SCIP index proves come from the ladder without a kind from the
/// syntax tree, so `usages/2` has to look it up itself.
#[test]
fn rows_of_a_scip_index_have_their_kind_and_access() {
    let f = Fixture::new();
    let text = b"fn widget() -> i32 {
    1
}

fn main() {
    widget();
    let held = widget;
    widget = 2;
}
";
    f.file("src/a.rs", text);
    f.file("src/b.rs", b"fn near() {\n    widget();\n}\n");
    let said = [("def", 1, 3), ("ref", 6, 4), ("ref", 7, 15), ("ref", 8, 4)];
    let said = said.map(|(role, line, col)| crate::store::ScipOccurrenceIn {
        name: "widget".to_string(),
        role: role.to_string(),
        line,
        col_start: col,
        col_end: col + 6,
    });
    let blob = crate::ingest::git_blob_hash(text);
    f.store
        .replace_scip_occurrences(&blob, crate::lang::RUST.symbol_salt, &said)
        .unwrap();

    let at = ("src/a.rs", 6, 4);
    let v2 = f.v2(at, 500);
    assert_eq!(
        told(&v2, "exact"),
        [
            "src/a.rs:1:3 def read | fn widget() -> i32 {",
            "src/a.rs:6:4 call read | widget();",
            "src/a.rs:7:15 read read | let held = widget;",
            "src/a.rs:8:4 write write | widget = 2;",
        ]
    );
    assert_eq!(told(&v2, "likely"), ["src/b.rs:2:4 call read | widget();"]);
    assert_eq!(told(&v2, "candidate"), [""; 0]);
    let v2: serde_json::Value = serde_json::from_str(&v2).unwrap();
    for row in v2["exact"].as_array().unwrap() {
        assert_eq!(row["precision"], crate::resolve::PRECISION_SCIP_EXACT);
    }
    for limit in [1, 3, 500] {
        assert_eq!(f.v1(at, limit), f.v1_of_all(at, limit), "limit {limit}");
    }
}

/// With a rev, the queried file is read there and every other file in the
/// work tree. Both files here have another text in the other place.
#[test]
fn a_rev_is_for_the_queried_file_only() {
    let mut f = Fixture::new();
    let root = f.root.path().to_path_buf();
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        let out = git.arg("-C").arg(&root).args(args).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {said}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::create_dir_all(root.join("src")).unwrap();
    // Written, not indexed: the index has the versions of the work tree.
    let then = "fn make(size: i32) {} // then

fn uses() {
    make(1, 2);
    make(3);
}
";
    std::fs::write(root.join("src/a.rs"), then).unwrap();
    std::fs::write(root.join("src/b.rs"), "fn near() {\n    make = 4;\n}\n").unwrap();
    git(&["add", "src"]);
    git(&["commit", "-q", "-m", "then"]);
    f.file(
        "src/a.rs",
        b"fn make(size: i32) {} // now

fn uses() {
    make = 1;
    make = 3;
}
",
    );
    f.file("src/b.rs", b"fn near() {\n    make(5);\n}\n");

    f.rev = Some("HEAD");
    let at = ("src/a.rs", 1, 3);
    let v2 = f.v2(at, 500);
    assert_eq!(
        told(&v2, "likely"),
        [
            "src/a.rs:1:3 def - | fn make(size: i32) {} // then",
            "src/a.rs:5:4 call read | make(3);",
            "src/b.rs:2:4 call read | make(5);",
        ]
    );
    // Two arguments where the definition takes one: also from the rev.
    assert_eq!(
        told(&v2, "candidate"),
        ["src/a.rs:4:4 call read | make(1, 2);"]
    );
    for limit in [1, 2, 500] {
        assert_eq!(f.v1(at, limit), f.v1_of_all(at, limit), "limit {limit}");
    }
}

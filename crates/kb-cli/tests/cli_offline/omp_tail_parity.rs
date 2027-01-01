//! OMPTAIL - the live tail's Rust translator against the capture's jq program,
//! over the same omp fixtures.
//!
//! `kb_core::sessions::omp_tail::OmpTailTranslator` is the incremental twin of
//! `TRANSLATE` in `plugins/kb-memory/hooks/kb-capture-omp.sh`. This test runs
//! the real jq program (extracted from the script, never copied) and the
//! translator over each fixture and requires the same lines.
//!
//! What is compared, and how:
//!
//! * The jq side loses the lines the tail never emits: the `adapter-meta`
//!   first line (which also carries the title) and a trailing `[session-exit]`
//!   marker.
//! * Both sides are parsed and compared as JSON values with every number read
//!   as a float, so key order and jq's spelling of a number (it differs
//!   between jq versions) cannot fail the test. Key order is the business of
//!   the translator's own unit tests.
//! * `uuid`: the capture script on this branch writes the U1 line ids (its
//!   `luuid`), so they ARE compared, on every line. The comparison would also
//!   pass against a script without them: when the jq output of a fixture has
//!   no line id on any user or assistant line, `uuid` is dropped from those
//!   lines on both sides. The recall attachment's own `uuid` is always
//!   compared.
//!
//! The fixtures hold no `activeLeafId` that points away from the last entry's
//! chain: the jq program ignores that field and the translator honours it
//! (omp's late off-branch records), so such a file would differ by design.
//!
//! jq is spawned directly: no shell, no `kb`, no HOME state. Without `jq` on
//! PATH the test says so and passes, as the hook scripts themselves do.

use std::path::{Path, PathBuf};
use std::process::Command;

use kb_core::sessions::omp_tail::OmpTailTranslator;
use serde_json::Value;

/// Existing capture fixtures plus `tail-omp-session.jsonl`, written for this
/// test (a title slot, a branch that was left behind and is marked, every
/// translated entry kind).
/// `resultcap-omp-session.jsonl` holds tool results at, one over and well over
/// the result cap, one of them with multi-byte characters at the cut.
/// `peer-omp-session.jsonl` holds messages to and from other sessions and
/// helpers.
const FIXTURES: [&str; 9] = [
    "omp-session-ok4.jsonl",
    "omp-session-ask.jsonl",
    "omp-session-images.jsonl",
    "toolview-omp-session.jsonl",
    "statsx-omp-session.jsonl",
    "lineid-omp-session.jsonl",
    "tail-omp-session.jsonl",
    "resultcap-omp-session.jsonl",
    "peer-omp-session.jsonl",
];

fn hooks_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/kb-memory/hooks")
}

/// The jq program between `TRANSLATE='` and its closing quote, with the
/// shell's spelling of an apostrophe inside single quotes undone.
fn translate_program() -> String {
    let path = hooks_dir().join("kb-capture-omp.sh");
    let src = std::fs::read_to_string(path).expect("read the capture script");
    let open = "\nTRANSLATE='\n";
    let start = src.find(open).expect("the script defines TRANSLATE") + open.len();
    let rest = &src[start..];
    let end = rest.find("\n'\n").expect("TRANSLATE is closed");
    rest[..end].replace("'\"'\"'", "'")
}

fn jq_available() -> bool {
    let probe = Command::new("jq").arg("--version").output();
    probe.is_ok_and(|out| out.status.success())
}

fn parse_lines(text: &str) -> Vec<Value> {
    let parse = |l: &str| serde_json::from_str::<Value>(l).expect("a JSON line");
    text.lines().map(parse).collect()
}

/// The capture's lenient pre-clean: a line that is not JSON is dropped.
fn clean_lines(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        if serde_json::from_str::<Value>(line).is_ok() {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The capture's translation of the cleaned fixture at `clean`.
fn jq_lines(program: &str, clean: &Path) -> Vec<Value> {
    let mut cmd = Command::new("jq");
    cmd.args(["-c", "-s", "--arg", "file", "fixture.jsonl"]);
    cmd.arg(program).arg(clean).env_remove("KB_JOB_ULID");
    let out = cmd.output().expect("run jq");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "jq failed: {stderr}");
    parse_lines(&String::from_utf8_lossy(&out.stdout))
}

fn header_text<'a>(header: Option<&'a Value>, key: &str) -> &'a str {
    header.and_then(|h| h[key].as_str()).unwrap_or("unknown")
}

/// The synthetic line the capture appends for a non-normal exit.
fn is_session_exit(line: &Value) -> bool {
    let text = line["message"]["content"][0]["text"].as_str();
    line["type"] == "assistant" && text.is_some_and(|t| t.starts_with("[session-exit] "))
}

/// Every number as a float, so `5`, `5.0` and `5E0` are one value.
fn canonical(v: &mut Value) {
    match v {
        Value::Number(n) => {
            if let Some(f) = n.as_f64().and_then(serde_json::Number::from_f64) {
                *n = f;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(canonical),
        Value::Object(map) => map.values_mut().for_each(canonical),
        _ => {}
    }
}

/// True when `line` is a line U1 gives an id to (not the recall attachment,
/// whose `uuid` is its own).
fn takes_line_id(line: &Value) -> bool {
    line["type"] == "user" || line["type"] == "assistant"
}

/// The `type` of every line, for a readable first failure.
fn kinds(lines: &[Value]) -> Vec<String> {
    lines.iter().map(|l| l["type"].to_string()).collect()
}

fn drop_line_ids(lines: &mut [Value]) {
    for line in lines.iter_mut().filter(|l| takes_line_id(l)) {
        if let Some(map) = line.as_object_mut() {
            map.remove("uuid");
        }
    }
}

#[test]
fn the_tail_translator_emits_the_lines_the_capture_program_emits() {
    if !jq_available() {
        eprintln!("omp tail parity: jq is not on PATH, skipped");
        return;
    }
    let program = translate_program();
    let scratch = tempfile::tempdir().expect("create a scratch dir");
    let mut with_line_ids = Vec::new();
    let mut marked = 0;
    for name in FIXTURES {
        let path = hooks_dir().join("tests/fixtures").join(name);
        let raw = std::fs::read_to_string(path).expect("read an omp fixture");
        let cleaned = clean_lines(&raw);
        let clean = scratch.path().join(name);
        std::fs::write(&clean, &cleaned).expect("write the cleaned fixture");

        let mut jq = jq_lines(&program, &clean);
        jq.retain(|l| l["type"] != "adapter-meta");
        if jq.last().is_some_and(is_session_exit) {
            jq.pop();
        }
        assert!(!jq.is_empty(), "{name}: the jq program emitted nothing");
        marked += jq.iter().filter(|l| l.get("leftBehind").is_some()).count();

        // The tail takes the session id and cwd from the live row; here they
        // are the file's own header, which is what the capture reads.
        let entries = parse_lines(&cleaned);
        let header = entries.iter().find(|e| e["type"] == "session");
        let sid = header_text(header, "id");
        let cwd = header_text(header, "cwd");
        let mut translator = OmpTailTranslator::new(sid, cwd);
        let chunk = translator.push(&raw);
        assert!(!chunk.reset, "{name}: a first window never resets");
        let mut tail = parse_lines(&chunk.lines);

        if jq
            .iter()
            .any(|l| takes_line_id(l) && l.get("uuid").is_some())
        {
            with_line_ids.push(name);
        } else {
            drop_line_ids(&mut jq);
            drop_line_ids(&mut tail);
        }
        jq.iter_mut().for_each(canonical);
        tail.iter_mut().for_each(canonical);
        assert_eq!(kinds(&tail), kinds(&jq), "{name}: line kinds differ");
        for (i, (ours, theirs)) in tail.iter().zip(&jq).enumerate() {
            assert_eq!(ours, theirs, "{name}: line {i} differs from the jq line");
        }
    }
    assert!(marked > 0, "no fixture holds a branch that was left behind");
    eprintln!("omp tail parity witness: line ids compared in {with_line_ids:?}");
}

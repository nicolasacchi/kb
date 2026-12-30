//! `kb sessions handoff <id> --exact` — the exact copy of a session file, for
//! another way of a conversation ([`kb_core::sessions::handoff::exact_copy`]).
//!
//! Internal: the terminal runner calls it when the operator presses a button in
//! kb, with an id that kb chose. It is not in the help and not in `kb tools`.
//! It talks to no daemon and starts no session.
//!
//! The copy stands beside its source, where the tool looks for it. It is written
//! under another name, readable by its owner only, and gets its own name when it
//! is whole, never over a file that is there. The source is only read. omp keeps
//! long results of its tools in files beside the session: those are copied too,
//! the transcripts of helpers are not, or kb would count them twice.
//!
//! Called again with the same new id, it answers with the copy that is there.

use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::Result;
use kb_core::sessions::handoff::exact_copy::{exact_copy, NoCopy};
use kb_core::sessions::handoff::{claude, omp, Harness};
use kb_core::sessions::resume::is_plain_token;
use serde_json::{json, Value};

use super::sessions_handoff::{env_path, home_dir};

pub const SCHEMA: &str = "kb-exact-copy/1";

/// The longest session file that is copied.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// How deep omp's folder of a session goes.
const SIDE_DEPTH: usize = 4;

pub struct ExactArgs {
    /// The whole id of the source session.
    pub session_id: String,
    /// The turn id of the message the copy ends before; `None` for all of it.
    pub before: Option<String>,
    pub new_session_id: String,
    pub claude_config_dir: Option<PathBuf>,
    pub json: bool,
}

/// Why nothing was copied, as the person reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refused {
    code: &'static str,
    message: String,
}

impl Refused {
    fn new(code: &'static str, message: &str) -> Self {
        Refused {
            code,
            message: message.to_string(),
        }
    }
}

impl From<NoCopy> for Refused {
    fn from(why: NoCopy) -> Self {
        Refused::new(why.code(), &why.to_string())
    }
}

impl From<std::io::Error> for Refused {
    // The error itself can have a path in it.
    fn from(_: std::io::Error) -> Self {
        Refused::new("io", "kb could not write the copy on this computer.")
    }
}

/// Run it. With `--json` the answer, also of a refusal, is one object on stdout;
/// a refusal ends with code 1.
pub fn run(args: ExactArgs) -> Result<()> {
    let home = home_dir()?;
    let config = args.claude_config_dir.clone();
    let config = config.or_else(|| env_path("CLAUDE_CONFIG_DIR"));
    let made = copy(&args, &home, config.as_deref());
    match (&made, args.json) {
        (Ok(answer), true) => println!("{answer}"),
        (Ok(answer), false) => {
            println!("{}", answer["session_id"].as_str().unwrap_or_default());
        }
        (Err(why), true) => {
            let error = json!({ "code": why.code, "message": why.message });
            println!("{}", json!({ "schema": SCHEMA, "error": error }));
        }
        (Err(why), false) => eprintln!("{}", why.message),
    }
    kb_core::stdio::stdout().flush()?;
    if made.is_err() {
        std::process::exit(1);
    }
    Ok(())
}

fn copy(args: &ExactArgs, home: &Path, config: Option<&Path>) -> Result<Value, Refused> {
    let new = args.new_session_id.as_str();
    if !is_plain_token(&args.session_id) || !is_uuid(new) {
        return Err(NoCopy::NotRecognised.into());
    }
    let (harness, source) = source_of(&args.session_id, home, config)?;
    let folder = source.parent().ok_or(NoCopy::NotRecognised)?;
    let now = chrono::Utc::now();
    let made = exact_copy(
        harness,
        &read(&source)?,
        &args.session_id,
        args.before.as_deref(),
        new,
        &now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    )?;
    let there = the_file_of(harness, folder, new)?;
    let reused = there.is_some();
    match there {
        // Somebody may have gone on in it already: it is not written again.
        Some(there) => {
            if !is_copy_of(harness, &there, &args.session_id)? {
                let words = "There is another conversation with this id already.";
                return Err(Refused::new("exists", words));
            }
        }
        None => {
            let name = match harness {
                Harness::Claude => format!("{new}.jsonl"),
                Harness::Omp => {
                    let at = now.format("%Y-%m-%dT%H-%M-%S-%3fZ");
                    format!("{at}_{new}.jsonl")
                }
            };
            let to = folder.join(name);
            if harness == Harness::Omp {
                copy_side_files(&source.with_extension(""), &to.with_extension(""), 0)?;
            }
            place(&to, made.contents.as_bytes())?;
        }
    }
    Ok(json!({
        "schema": SCHEMA,
        "harness": harness.as_str(),
        "from": args.session_id,
        "session_id": new,
        "message_key": made.message_key,
        "from_last_step": made.from_last_step,
        "reused": reused,
    }))
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// The id in the name of a session file.
fn id_of(harness: Harness, path: &Path) -> &str {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    match harness {
        Harness::Claude => stem,
        Harness::Omp => stem.rsplit('_').next().unwrap_or(stem),
    }
}

/// The one file of the session. The same id in two places can be two states of
/// it, so then nothing is chosen.
fn source_of(id: &str, home: &Path, config: Option<&Path>) -> Result<(Harness, PathBuf), Refused> {
    let unread = |_| Refused::new("io", "kb could not read the sessions on this computer.");
    let roots = claude::claude_projects_roots(config, home);
    let of_claude = claude::locate_claude_session(&roots, id).map_err(unread)?;
    let of_omp = omp::locate_omp_session(&omp::omp_sessions_root(home), id).map_err(unread)?;
    let claude = of_claude.into_iter().map(|p| (Harness::Claude, p));
    let omp = of_omp.into_iter().map(|p| (Harness::Omp, p));
    let mut found: Vec<(Harness, PathBuf)> = claude
        .chain(omp)
        .filter(|(harness, path)| id_of(*harness, path) == id)
        .collect();
    match found.len() {
        0 => Err(Refused::new(
            "no_file",
            "The original file of this conversation is no longer on this computer. \
             You can continue it with Hand over.",
        )),
        1 => Ok(found.remove(0)),
        _ => Err(Refused::new(
            "ambiguous",
            "This conversation is on this computer in two places, so kb did not copy anything.",
        )),
    }
}

fn the_file_of(harness: Harness, folder: &Path, id: &str) -> Result<Option<PathBuf>, Refused> {
    let files = std::fs::read_dir(folder)?.flatten().map(|e| e.path());
    let mut files = files.filter(|p| p.extension().is_some_and(|x| x == "jsonl"));
    Ok(files.find(|p| id_of(harness, p) == id))
}

fn read(path: &Path) -> Result<String, Refused> {
    let mut file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_BYTES {
        let words = "The file of this conversation is too large to copy.";
        return Err(Refused::new("too_large", words));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // A tool can be in the middle of a letter at the end of the file.
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    if std::str::from_utf8(&bytes[whole..]).is_err() {
        bytes.truncate(whole);
    }
    String::from_utf8(bytes).map_err(|_| NoCopy::NotRecognised.into())
}

/// Whether the file is one that this made from `from`.
fn is_copy_of(harness: Harness, path: &Path, from: &str) -> Result<bool, Refused> {
    let text = read(path)?;
    let mut rows = text
        .lines()
        .take(3)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok());
    Ok(rows.any(|row| match harness {
        Harness::Claude => row["forkedFrom"]["sessionId"] == from,
        Harness::Omp => row["type"] == "session" && row["parentSession"] == from,
    }))
}

/// Write `bytes` and only then give them the name `to`; a file of that name is
/// never replaced.
fn place(to: &Path, bytes: &[u8]) -> Result<(), Refused> {
    let name = to.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let unfinished = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = write_new(&unfinished, bytes);
    // A link, because a rename would replace what is there.
    let placed = written.and_then(|()| std::fs::hard_link(&unfinished, to));
    let _ = std::fs::remove_file(&unfinished);
    placed.map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Refused::new(
            "exists",
            "There is another conversation with this id already.",
        ),
        _ => e.into(),
    })
}

fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// The files omp keeps for a session, without the transcripts in it (its
/// helpers, each with its own folder) and without its side questions. Links are
/// not followed.
fn copy_side_files(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let entries: Vec<std::fs::DirEntry> = entries.collect::<std::io::Result<_>>()?;
    let is_transcript = |p: &Path| p.extension().is_some_and(|x| x == "jsonl");
    let helpers: Vec<PathBuf> = entries
        .iter()
        .map(|e| e.path())
        .filter(|p| is_transcript(p))
        .map(|p| p.with_extension(""))
        .collect();
    for entry in entries {
        let (path, kind) = (entry.path(), entry.file_type()?);
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            let aside = entry.file_name() == "btw-history" || helpers.contains(&path);
            if !aside && depth < SIDE_DEPTH {
                copy_side_files(&path, &target, depth + 1)?;
            }
        } else if kind.is_file() && !is_transcript(&path) {
            std::fs::create_dir_all(to)?;
            match write_new(&target, &std::fs::read(&path)?) {
                // From a call that was broken off.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                done => done?,
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    const CLAUDE: &str = include_str!("../../../kb-core/tests/fixtures/exact_copy/claude.jsonl");
    const CLAUDE_COPY: &str =
        include_str!("../../../kb-core/tests/fixtures/exact_copy/claude-before-picture.jsonl");
    const CLAUDE_ID: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const OMP: &str = include_str!("../../../kb-core/tests/fixtures/exact_copy/omp.jsonl");
    const OMP_ID: &str = "0a0a0a0a-0000-7000-8000-000000000001";
    const NEW: &str = "bbbbbbbb-0000-4000-8000-000000000002";

    struct Home {
        dir: tempfile::TempDir,
        source: PathBuf,
    }

    impl Home {
        fn new(source: &str, text: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join(source);
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, text).unwrap();
            Home { dir, source }
        }

        fn claude() -> Self {
            Home::new(
                &format!(".claude/projects/-work-fonts/{CLAUDE_ID}.jsonl"),
                CLAUDE,
            )
        }

        fn omp() -> Self {
            let at = "2026-12-01T10-00-00-000Z";
            Home::new(
                &format!(".omp/agent/sessions/--work-fonts--/{at}_{OMP_ID}.jsonl"),
                OMP,
            )
        }

        fn copy(&self, id: &str, before: Option<&str>) -> Result<Value, Refused> {
            let args = ExactArgs {
                session_id: id.to_string(),
                before: before.map(str::to_string),
                new_session_id: NEW.to_string(),
                claude_config_dir: None,
                json: true,
            };
            copy(&args, self.dir.path(), None)
        }

        /// The names in the folder of the source, sorted.
        fn names(&self) -> Vec<String> {
            let entries = std::fs::read_dir(self.source.parent().unwrap()).unwrap();
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    fn code(r: Result<Value, Refused>) -> &'static str {
        r.unwrap_err().code
    }

    #[test]
    fn a_copy_stands_beside_its_source_and_the_source_stays_as_it_is() {
        let home = Home::claude();
        let got = home.copy(CLAUDE_ID, Some("t-0000000c0000")).unwrap();
        assert_eq!(got["session_id"], NEW);
        assert_eq!(got["reused"], false);
        assert_eq!(got["message_key"], "0000000b-0000-4000-8000-000000000000");
        let copy = home.source.with_file_name(format!("{NEW}.jsonl"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), CLAUDE_COPY);
        let mode = std::fs::metadata(&copy).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&home.source).unwrap(), CLAUDE);
        // Nothing half made is left.
        let own = format!("{CLAUDE_ID}.jsonl");
        assert_eq!(home.names(), [own, format!("{NEW}.jsonl")]);
    }

    #[test]
    fn a_second_call_answers_with_the_copy_that_is_there() {
        let home = Home::claude();
        home.copy(CLAUDE_ID, None).unwrap();
        let copy = home.source.with_file_name(format!("{NEW}.jsonl"));
        let mut text = std::fs::read_to_string(&copy).unwrap();
        text.push_str("{\"type\":\"user\"}\n");
        std::fs::write(&copy, &text).unwrap();
        let again = home.copy(CLAUDE_ID, None).unwrap();
        assert_eq!(again["reused"], true);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
    }

    #[test]
    fn another_file_of_that_name_is_never_replaced() {
        let home = Home::claude();
        let other = home.source.with_file_name(format!("{NEW}.jsonl"));
        std::fs::write(&other, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(code(home.copy(CLAUDE_ID, None)), "exists");
        assert_eq!(
            std::fs::read_to_string(&other).unwrap(),
            "{\"type\":\"user\"}\n"
        );
        // Also one that came up in between.
        assert_eq!(place(&other, b"x").unwrap_err().code, "exists");
        assert_eq!(home.names().len(), 2);
    }

    #[test]
    fn a_session_with_no_file_or_with_two_is_refused() {
        let home = Home::claude();
        assert_eq!(code(home.copy(NEW, None)), "no_file");
        // The beginning of an id is not an id.
        assert_eq!(code(home.copy(&CLAUDE_ID[..8], None)), "no_file");
        let other = home.dir.path().join(".claude/projects/-work-moved");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::copy(&home.source, other.join(format!("{CLAUDE_ID}.jsonl"))).unwrap();
        assert_eq!(code(home.copy(CLAUDE_ID, None)), "ambiguous");
        assert_eq!(home.names().len(), 1);
    }

    #[test]
    fn a_refusal_writes_nothing() {
        let home = Home::claude();
        let first = home.copy(CLAUDE_ID, Some("t-000000010000"));
        assert_eq!(code(first), "first_message");
        assert_eq!(home.names().len(), 1);
    }

    #[test]
    fn omp_gets_the_results_of_its_tools_and_not_its_helpers() {
        let home = Home::omp();
        let side = home.source.with_extension("");
        for (name, text) in [
            ("local/0.log", "long result"),
            ("1.bash.log", "older place"),
            ("Helper.jsonl", "{}"),
            ("Helper/2.log", "of the helper"),
            ("btw-history/entry-1.json", "{}"),
        ] {
            let path = side.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let got = home.copy(OMP_ID, Some("t-000000110000")).unwrap();
        assert_eq!(got["harness"], "omp");
        let names = home.names();
        let copy = names
            .iter()
            .find(|n| n.ends_with(&format!("_{NEW}.jsonl")))
            .unwrap();
        let copy = home.source.with_file_name(copy);
        assert!(is_copy_of(Harness::Omp, &copy, OMP_ID).unwrap());
        let side = copy.with_extension("");
        let read = |name: &str| std::fs::read_to_string(side.join(name)).ok();
        assert_eq!(read("local/0.log").as_deref(), Some("long result"));
        assert_eq!(read("1.bash.log").as_deref(), Some("older place"));
        for name in ["Helper.jsonl", "Helper/2.log", "btw-history/entry-1.json"] {
            assert_eq!(read(name), None, "{name}");
        }
        assert_eq!(home.copy(OMP_ID, None).unwrap()["reused"], true);
    }

    #[test]
    fn a_letter_that_is_only_half_written_is_passed_over() {
        let home = Home::claude();
        let mut bytes = CLAUDE.as_bytes().to_vec();
        bytes.push(0xc3);
        std::fs::write(&home.source, bytes).unwrap();
        assert!(home.copy(CLAUDE_ID, None).is_ok());
    }
}

//! `kb doctor --hooks` status-lane rows, end to end against a DEAD daemon and
//! a synthetic checkout. HOME, PI_CODING_AGENT_DIR and KB_HOME point at
//! tempdirs. The dead daemon already WARNs `daemon-sessions-kb`, so every
//! assertion is on the status-lane rows themselves.

use assert_cmd::Command;
use std::path::Path;

const TEE: &str = "#!/bin/sh\necho tee\n";
const EXT: &str = "// ext\n";

struct World {
    t: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let t = tempfile::tempdir().unwrap();
        let hooks = t.path().join("repo/plugins/kb-memory/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("kb-status-tee.sh"), TEE).unwrap();
        std::fs::write(hooks.join("kb-omp.ts"), EXT).unwrap();
        std::fs::create_dir_all(t.path().join("home")).unwrap();
        Self { t }
    }
    fn home(&self) -> std::path::PathBuf {
        self.t.path().join("home")
    }
    fn agent(&self) -> std::path::PathBuf {
        self.home().join(".omp/agent")
    }
    fn run(&self, extra: &[&str]) -> (i32, Vec<serde_json::Value>) {
        let out = Command::cargo_bin("kb")
            .unwrap()
            .env("HOME", self.home())
            .env("PI_CODING_AGENT_DIR", self.agent())
            .env_remove("OMP_AGENT_DIR")
            .env("KB_HOME", self.t.path().join("kbhome"))
            .args(["doctor", "--hooks", "--repo"])
            .arg(self.t.path().join("repo"))
            .args(["--daemon", "http://127.0.0.1:55557", "--json"])
            .args(extra)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
        (
            out.status.code().unwrap(),
            v["checks"].as_array().unwrap().clone(),
        )
    }
}

fn status<'a>(rows: &'a [serde_json::Value], id: &str) -> &'a str {
    rows.iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("row {id} missing"))["status"]
        .as_str()
        .unwrap()
}

fn files_under(p: &Path) -> usize {
    std::fs::read_dir(p).map(|r| r.count()).unwrap_or(0)
}

#[test]
fn absent_harnesses_are_skip_and_all_four_ids_exist() {
    let w = World::new();
    let (code, rows) = w.run(&["--strict"]);
    for id in [
        "status-tee-claude",
        "status-ext-omp",
        "status-samples-claude",
        "status-samples-omp",
    ] {
        assert_eq!(status(&rows, id), "skip", "{id}");
    }
    // The dead daemon's own WARN trips --strict, so only assert the rows.
    let _ = code;
    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}

#[test]
fn stale_extension_warns_and_strict_exits_one() {
    let w = World::new();
    let ext = w.agent().join("extensions");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("kb-memory.ts"), "// old\n").unwrap();
    let (code, rows) = w.run(&["--strict"]);
    assert_eq!(status(&rows, "status-ext-omp"), "warn");
    let row = rows.iter().find(|r| r["id"] == "status-ext-omp").unwrap();
    assert!(row["detail"].as_str().unwrap().contains("stale"));
    assert_eq!(code, 1);
    let (code, _) = w.run(&[]);
    assert_eq!(code, 0);
    // Pure diagnosis: the stale copy is untouched.
    assert_eq!(
        std::fs::read_to_string(ext.join("kb-memory.ts")).unwrap(),
        "// old\n"
    );
}

#[test]
fn current_extension_and_unwrapped_claude() {
    let w = World::new();
    let ext = w.agent().join("extensions");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("kb-memory.ts"), EXT).unwrap();
    let settings = w.home().join(".claude");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(
        settings.join("settings.json"),
        r#"{"statusLine":{"type":"command","command":"echo hi"}}"#,
    )
    .unwrap();
    let (_, rows) = w.run(&[]);
    assert_eq!(status(&rows, "status-ext-omp"), "pass");
    assert_eq!(status(&rows, "status-tee-claude"), "warn");
    // Daemon is dead: samples are not checkable.
    assert_eq!(status(&rows, "status-samples-claude"), "skip");
    assert_eq!(status(&rows, "status-samples-omp"), "skip");
    assert_eq!(files_under(&w.t.path().join("kbhome")), 0);
}

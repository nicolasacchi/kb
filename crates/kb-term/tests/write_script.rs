//! The helper every test uses for a program it then runs, against the thing
//! that makes `std::fs::write` unsafe there: other threads that fork.

#[path = "common/write_script.rs"]
mod write_script;

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn a_written_script_runs_while_other_threads_fork() {
    let dir = tempfile::tempdir().unwrap();
    let done = AtomicBool::new(false);
    let failed: Vec<String> = std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    Command::new("/bin/true").status().unwrap();
                }
            });
        }
        let failed = (0..200)
            .filter_map(|n| {
                use std::os::unix::fs::PermissionsExt;
                let script = dir.path().join(format!("{n}.sh"));
                write_script::write_script(&script, "#!/bin/sh\nexit 0\n").unwrap();
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
                Command::new(&script).status().err().map(|e| e.to_string())
            })
            .collect();
        done.store(true, Ordering::Relaxed);
        failed
    });
    assert_eq!(failed, Vec::<String>::new());
}

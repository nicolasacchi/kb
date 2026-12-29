use super::*;

/// An update that stops half way leaves the volume as it was, so the next start
/// does all of it. A table in the way stands for the interruption.
#[test]
fn a_stopped_migration_run_leaves_nothing_half_done() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    Store::migrate_to_for_test(&path, 39).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE branch_favourites (x)")
        .unwrap();
    // V0040 goes in, V0041 finds its table there.
    assert!(Store::open(&path).is_err());
    let epoch = || -> u32 {
        conn.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(epoch(), 39);
    conn.execute_batch("DROP TABLE branch_favourites").unwrap();
    drop(Store::open(&path).unwrap());
    assert_eq!(epoch(), schema_epoch());
}

/// What reads a whole repo does not wait for the connection the requests
/// share, nor they for it, and it sees what was written on that one.
#[test]
fn reads_of_a_whole_repo_have_their_own_connection() {
    let (_tmp, store) = open_temp();
    let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
    store.upsert_file(repo_id, "a.rs", "h1", "rust", 1).unwrap();
    let store = std::sync::Arc::new(store);
    let reader = store.clone();
    let (done, read) = std::sync::mpsc::channel();

    let busy = store.lock();
    std::thread::spawn(move || {
        let files = reader.list_files(repo_id).unwrap().len();
        let symbols = reader.symbols_for_repo(repo_id).unwrap().len();
        let counted = reader.file_count(repo_id).unwrap();
        let derived = reader.derived_status_for_current_salts().unwrap().len();
        done.send((files, symbols, counted, derived)).unwrap();
    });
    let answer = read.recv_timeout(std::time::Duration::from_secs(30));

    type Read = (&'static str, fn(&Store, i64) -> Result<()>);
    let reads: [Read; 21] = [
        ("top_symbols_for_repo", |s, r| {
            s.top_symbols_for_repo(r, "", 9).map(drop)
        }),
        ("occurrences_by_names", |s, r| {
            let files = s.list_files(r)?;
            s.occurrences_by_names(&files, &["a".to_string()]).map(drop)
        }),
        ("symbols_with_lang_for_repo", |s, r| {
            s.symbols_with_lang_for_repo(r).map(drop)
        }),
        ("call_sites_in_repo", |s, r| {
            s.call_sites_in_repo(r).map(drop)
        }),
        ("call_site_count_for_repo", |s, r| {
            s.call_site_count_for_repo(r).map(drop)
        }),
        ("import_edge_count_for_repo", |s, r| {
            s.import_edge_count_for_repo(r).map(drop)
        }),
        ("import_spec_count_for_repo", |s, r| {
            s.import_spec_count_for_repo(r).map(drop)
        }),
        ("count_scip_covered_files", |s, r| {
            s.count_scip_covered_files(r).map(drop)
        }),
        ("files_by_lang", |s, r| s.files_by_lang(r).map(drop)),
        ("count_files_by_langs", |s, r| {
            s.count_files_by_langs(r, &["rust".to_string()]).map(drop)
        }),
        ("paths_with_basename", |s, r| {
            s.paths_with_basename(r, "a.rs", 9).map(drop)
        }),
        ("entity_defs_for_repo", |s, r| {
            s.entity_defs_for_repo(r, None, 9).map(drop)
        }),
        ("entity_defs_for_name", |s, r| {
            s.entity_defs_for_name(r, None, "A", 9).map(drop)
        }),
        ("rails_edges_for_repo", |s, r| {
            s.rails_edges_for_repo(r).map(drop)
        }),
        ("list_path_stats", |s, r| s.list_path_stats(r).map(drop)),
        ("comment_total", |s, r| s.comment_total(r).map(drop)),
        ("comment_counts_by_kind", |s, r| {
            s.comment_group_counts(r, "kind", false).map(drop)
        }),
        ("comment_state_candidates", |s, r| {
            s.comment_state_candidates(r, 9).map(drop)
        }),
        ("list_todo_items", |s, r| {
            s.list_todo_items(r, None, None).map(drop)
        }),
        ("lane_stats", |s, r| s.lane_stats(Some(r)).map(drop)),
        ("workspace_derived_census", |s, _| {
            s.workspace_derived_census("w").map(drop)
        }),
    ];
    let mut waited = Vec::new();
    for (name, read) in reads {
        let reader = store.clone();
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read(&reader, repo_id).is_ok()));
        match ended.recv_timeout(std::time::Duration::from_secs(10)) {
            Ok(read) => assert!(read, "{name} failed"),
            Err(_) => waited.push(name),
        }
    }
    drop(busy);
    assert_eq!(answer, Ok((1, 0, 1, 0)));
    assert_eq!(waited, [""; 0]);

    store.upsert_file(repo_id, "b.rs", "h2", "rust", 1).unwrap();
    assert_eq!(store.list_files(repo_id).unwrap().len(), 2);
}

/// What is written between two statements of such a read does not show up in
/// the second: `top_symbols_for_repo` looks its rows up again by rowid.
#[test]
fn a_read_of_a_whole_repo_sees_one_state() {
    let (_tmp, store) = open_temp();
    let repo_id = store.upsert_repo("r", "/tmp/r").unwrap();
    let count = |conn: &Connection| -> i64 {
        conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
            .unwrap()
    };
    let reading = store.read().unwrap();
    assert_eq!(count(&reading), 0);
    store.upsert_file(repo_id, "a.rs", "h1", "rust", 1).unwrap();
    assert_eq!(count(&reading), 0);
    assert_eq!(store.file_count(repo_id).unwrap(), 1);
}

/// A burst of writes makes the log large. It is cut when it starts over, with
/// the first write after the log is in the database.
#[test]
fn the_write_ahead_log_does_not_stay_large() {
    let (tmp, store) = open_temp();
    let log = tmp.path().join("index.db-wal");
    let length = || std::fs::metadata(&log).unwrap().len() as i64;
    store.exec_sql_for_test(&format!(
        "CREATE TABLE burst (data BLOB);
         INSERT INTO burst VALUES (zeroblob({}))",
        WAL_LIMIT + 1_000_000
    ));
    assert!(length() > WAL_LIMIT);
    store.exec_sql_for_test("DELETE FROM burst");
    assert!(length() <= WAL_LIMIT, "{}", length());
}

#[test]
fn open_runs_migrations_and_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("index.db");
    let _s1 = Store::open(&db_path).unwrap();
    // Re-opening the same file must not fail (refinery no-ops on an
    // already-migrated schema).
    let _s2 = Store::open(&db_path).unwrap();
}

/// kb-sibling/1 — a volume forward-migrated by a NEWER kb-code binary
/// must refuse to open, naming both epochs and the db path. The history
/// row is FABRICATED at `schema_epoch() + 1000` (migrations themselves
/// are immutable); no real migration will ever reach that version.
// invariant:2 kb-sibling/1 schema-epoch boot refuse
#[test]
fn open_refuses_a_volume_whose_schema_epoch_is_ahead_of_this_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("index.db");
    let ahead = schema_epoch() + 1_000;
    {
        let store = Store::open(&db_path).expect("first open migrates normally");
        store
            .lock()
            .execute(
                "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) \
                 VALUES (?1, 'from_a_newer_binary', '', '0')",
                params![ahead],
            )
            .unwrap();
    }
    let err = match Store::open(&db_path) {
        Ok(_) => panic!("an ahead volume must refuse to open"),
        Err(e) => e,
    };
    assert!(matches!(err, StoreError::SchemaEpoch(_)), "{err:?}");
    let msg = err.to_string();
    assert!(msg.contains("refusing to boot"), "{msg}");
    assert!(msg.contains(&format!("V{ahead}")), "{msg}");
    assert!(msg.contains(&format!("V{}", schema_epoch())), "{msg}");
    assert!(msg.contains("index.db"), "{msg}");
}

/// The passing case at EQUAL epoch — a freshly migrated volume sits
/// exactly at the binary epoch and re-opens normally.
#[test]
fn open_proceeds_when_the_volume_epoch_equals_the_binary_epoch() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("index.db");
    let store = Store::open(&db_path).unwrap();
    assert_eq!(
        kb_core::sibling::volume_epoch(&store.lock()).unwrap(),
        Some(schema_epoch()),
    );
    drop(store);
    Store::open(&db_path).expect("re-opening at an equal epoch must boot");
}

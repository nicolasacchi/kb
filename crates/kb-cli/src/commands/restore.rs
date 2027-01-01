//! `kb restore <tarball> --kb <name> [--force]` — unpack a `kb backup`
//! tarball back into a kb's state directory. The destructive half of
//! backup: it refuses to replace an existing non-empty state unless
//! `--force`, and the daemon for that kb must be stopped first — it holds
//! `index.db` open.
//!
//! The tarball may come from off-host storage, so nothing in it is trusted.
//! The whole archive is read once and checked before anything is written:
//! every member is a regular file or a directory under a relative path with no
//! `..`, sizes are within [`LIMITS`], and `<kb>/index.db` is there. It is then
//! unpacked into a new directory beside the live state, and only a complete
//! unpack is renamed into place. A bad archive leaves the live state as it was.
//!
//! SL2 — a tarball may also carry the daemon-scope members of
//! `KbPaths::state_members` beside `<kb>/`: the `slates/` store and the
//! `saved-queries.json` / `memory-policy.json` / `tombstone-era.json`
//! files. Each is restored ONLY when the destination lacks it: `--force`
//! means "replace this kb", and these are not per-kb.
//!
//! The per-kb members (`index.db`, `lance/`, `.review/`, `.attachments/`,
//! `.proposals/`) all live under `<kb>/`, so unpacking that one root
//! restores every one of them; `--force` replaces the whole kb state,
//! which is why a tarball that PREDATES `.attachments/`/`.proposals/` in
//! the backup scope warns before it drops the live ones.
//!
//! The source files may not be back yet, so the restored kb starts with its
//! deletes held: the daemon keeps the documents of missing files, with the
//! comments just restored, until every file is there.

use super::{load_config_or_default, resolve_config_path};
use anyhow::{anyhow, bail, Context, Result};
use kb_core::fsx::{
    create_private_dir_all, write_atomic_private, PRIVATE_DIR_MODE, PRIVATE_FILE_MODE,
};
use kb_core::paths::{KbPaths, DELETES_HELD_FILE};
use kb_core::types::KbName;
use std::ffi::OsStr;
use std::io::{Read, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

/// What one archive may hold.
struct Limits {
    member_bytes: u64,
    total_bytes: u64,
    members: usize,
}

/// Far above any real kb; they stop an archive that would fill the disk.
const LIMITS: Limits = Limits {
    member_bytes: 64 << 30,
    total_bytes: 256 << 30,
    members: 2_000_000,
};

pub fn run(config_path: Option<&PathBuf>, kb: &str, tarball: &Path, force: bool) -> Result<()> {
    let kb_name = KbName::new(kb).map_err(|e| anyhow!("invalid kb {kb:?}: {e}"))?;
    if !tarball.exists() {
        return Err(anyhow!("tarball {} not found", tarball.display()));
    }
    let cfg_path = resolve_config_path(config_path)?;
    let cfg = load_config_or_default(&cfg_path)?;
    let paths = KbPaths::new(cfg.daemon.name.as_deref().unwrap_or("default"))?;
    paths.ensure_dirs()?;
    restore(&paths, &kb_name, tarball, force, &LIMITS)
}

fn restore(
    paths: &KbPaths,
    kb_name: &KbName,
    tarball: &Path,
    force: bool,
    limits: &Limits,
) -> Result<()> {
    let kb_state = paths.kb_state(kb_name);
    let live = kb_state.exists() && std::fs::read_dir(&kb_state)?.next().is_some();
    if live && !force {
        return Err(anyhow!(
            "kb {kb_name} already has state at {} — refusing to overwrite. \
             Stop the daemon for this kb, then pass --force to replace it.",
            kb_state.display()
        ));
    }
    if live && super::daemon::state_dir_in_use(&paths.daemon_pid_file()) {
        bail!(
            "a kb daemon is running on {} and holds this kb's index open. Stop it \
             (`kb daemon stop`), then restore.",
            paths.state.display()
        );
    }

    // Pass 1: the whole archive, before anything is written.
    let listing = check_archive(tarball, kb_name, limits)?;
    if live {
        for dir in predated_members(&listing, kb_name.as_str(), &kb_state) {
            eprintln!(
                "restore: WARNING --force will DELETE {} — this tarball predates it in the \
                 backup scope and carries no {dir}/ to put back",
                kb_state.join(dir).display()
            );
        }
    }

    // The tarball root is `<kb>/…`, so the kb-state PARENT is where its
    // members belong, and staging there keeps every rename on one filesystem.
    let parent = kb_state
        .parent()
        .ok_or_else(|| anyhow!("kb state has no parent: {}", kb_state.display()))?;

    // SL2 — the daemon-scope members. A backup tarball carries `<kb>/`
    // AND, for the kb that was packed with them, sibling `slates/` and
    // daemon JSON files; `parent` here IS `<state>`, so each belongs where
    // `KbPaths` looks for it.
    //
    // NEVER clobbers. `--force` is scoped to "replace THIS kb's state" —
    // these are daemon-wide, so honouring it here would blow away every
    // other project's live coordination board (or the live saved queries
    // and decay policy) on a single-kb restore. An existing member is
    // therefore left alone and the skip is printed, with the remedy (move
    // it aside and re-run) named. Purge stays the sole deletion path for a
    // slate.
    let mut daemon_members = Vec::new();
    for member in daemon_members_in(&listing) {
        let dest = parent.join(member);
        if dest.exists() {
            println!(
                "restore: SKIPPING the tarball's daemon-wide {member} — {} already exists. \
                 It is not per-kb, so --force (which replaces only kb {kb_name}) does not \
                 cover it; move it aside and re-run to restore it.",
                dest.display()
            );
        } else {
            daemon_members.push(member);
        }
    }

    // Pass 2: unpack beside the live state, then swap.
    let staging = Staging::create(parent, kb_name)?;
    let mut wanted = daemon_members.clone();
    wanted.push(kb_name.as_str());
    unpack(tarball, &staging.0, &wanted, limits)?;
    let staged = staging.0.join(kb_name.as_str());
    write_atomic_private(&staged.join(DELETES_HELD_FILE), b"")?;
    swap_in(&staged, &kb_state)?;
    for member in daemon_members {
        let dest = parent.join(member);
        std::fs::rename(staging.0.join(member), &dest)
            .with_context(|| format!("move the restored {member} to {}", dest.display()))?;
        println!("restore: {member} → {}", dest.display());
    }

    println!("restore: {} → {}", tarball.display(), kb_state.display());
    Ok(())
}

/// The directory an archive is unpacked into, removed again whatever happens.
struct Staging(PathBuf);

impl Staging {
    fn create(state: &Path, kb: &KbName) -> Result<Self> {
        create_private_dir_all(state).with_context(|| format!("create {}", state.display()))?;
        let dir = state.join(format!(".restore-{kb}-{}", std::process::id()));
        // Exclusive: never unpack into something that is already there.
        std::fs::DirBuilder::new()
            .mode(PRIVATE_DIR_MODE)
            .create(&dir)
            .with_context(|| format!("create {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Rename `staged` to `live`. State that is already there is set aside first
/// and deleted last, so a failure at any step leaves one complete state.
fn swap_in(staged: &Path, live: &Path) -> Result<()> {
    if std::fs::symlink_metadata(live).is_err() {
        return std::fs::rename(staged, live)
            .with_context(|| format!("move the restored state to {}", live.display()));
    }
    let name = live.file_name().and_then(OsStr::to_str).unwrap_or("kb");
    let previous = live.with_file_name(format!(".replaced-{name}-{}", std::process::id()));
    std::fs::rename(live, &previous).with_context(|| {
        format!(
            "set the live state {} aside (it is unchanged)",
            live.display()
        )
    })?;
    if let Err(e) = std::fs::rename(staged, live) {
        std::fs::rename(&previous, live).with_context(|| {
            format!(
                "could not put the live state back; it is complete at {}",
                previous.display()
            )
        })?;
        return Err(e).with_context(|| {
            format!(
                "move the restored state to {} (the live state is unchanged)",
                live.display()
            )
        });
    }
    // `remove_dir_all` unlinks a symlinked state dir instead of following it.
    if let Err(e) = std::fs::remove_dir_all(&previous) {
        eprintln!(
            "restore: WARNING the replaced state could not be deleted ({e}); remove {} by hand",
            previous.display()
        );
    }
    Ok(())
}

/// One checked archive member.
struct Member {
    /// Relative, normal components only; empty for the archive's own root.
    path: PathBuf,
    is_dir: bool,
    size: u64,
    mtime: u64,
}

/// The member's path if it stays under the directory it is unpacked into.
fn member_path(raw: &[u8]) -> Result<PathBuf> {
    let path = Path::new(OsStr::from_bytes(raw));
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => clean.push(name),
            Component::CurDir => {}
            _ => bail!("archive member {path:?} points outside the state directory"),
        }
    }
    Ok(clean)
}

/// Read `tarball` from start to end, checking every member before `visit`
/// sees it. Any other kind of member (a link, a device, a pipe) refuses the
/// archive: kb never packs one, and a link would redirect later writes.
fn for_each_member(
    tarball: &Path,
    limits: &Limits,
    mut visit: impl FnMut(&Member, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let bad = || format!("{} is not a readable kb backup", tarball.display());
    let file = std::fs::File::open(tarball).with_context(bad)?;
    let mut archive = tar::Archive::new(flate2::read::MultiGzDecoder::new(
        std::io::BufReader::new(file),
    ));
    let mut count = 0usize;
    let mut total = 0u64;
    for entry in archive.entries().with_context(bad)? {
        let mut entry = entry.with_context(bad)?;
        let path = member_path(&entry.path_bytes())?;
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            bail!("archive member {path:?} is a link or a special file; refusing the archive");
        }
        if kind.is_file() && path.as_os_str().is_empty() {
            bail!("an archive member has no name; refusing the archive");
        }
        let member = Member {
            is_dir: kind.is_dir(),
            size: entry.size(),
            mtime: entry.header().mtime().unwrap_or(0),
            path,
        };
        count += 1;
        total = total.saturating_add(member.size);
        if member.size > limits.member_bytes {
            bail!(
                "archive member {:?} is {} bytes, over the {}-byte limit; refusing the archive",
                member.path,
                member.size,
                limits.member_bytes
            );
        }
        if total > limits.total_bytes || count > limits.members {
            bail!(
                "the archive unpacks to more than {} bytes or {} members; refusing it",
                limits.total_bytes,
                limits.members
            );
        }
        visit(&member, &mut entry)?;
    }
    // Members stop at the end-of-archive marker. Read on through the padding,
    // so the gzip checksum over everything above is verified too.
    let mut padding = archive.into_inner().take(1 << 20);
    std::io::copy(&mut padding, &mut std::io::sink()).with_context(bad)?;
    Ok(())
}

/// Check the whole archive and return its member names. It must hold this
/// kb's `index.db`: that catches a wrong tarball, and a `--kb` that does not
/// match the archive's root directory.
fn check_archive(tarball: &Path, kb: &KbName, limits: &Limits) -> Result<Vec<String>> {
    let index = Path::new(kb.as_str()).join("index.db");
    let mut has_index = false;
    let mut listing = Vec::new();
    for_each_member(tarball, limits, |member, _| {
        has_index |= !member.is_dir && member.path == index;
        listing.push(member.path.to_string_lossy().into_owned());
        Ok(())
    })?;
    if !has_index {
        bail!(
            "{} holds no {}: a wrong tarball, or its root dir doesn't match --kb {kb}",
            tarball.display(),
            index.display()
        );
    }
    Ok(listing)
}

/// Unpack the members under the `wanted` roots into `staging`: files `0600`,
/// directories `0700`, modification times kept.
fn unpack(tarball: &Path, staging: &Path, wanted: &[&str], limits: &Limits) -> Result<()> {
    for_each_member(tarball, limits, |member, data| {
        let root = member.path.iter().next();
        if !wanted.iter().any(|w| root == Some(OsStr::new(w))) {
            return Ok(());
        }
        let dest = staging.join(&member.path);
        if member.is_dir {
            return create_private_dir_all(&dest)
                .with_context(|| format!("create {}", dest.display()));
        }
        if let Some(dir) = dest.parent() {
            create_private_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        // Exclusive: an archive that names one file twice is refused.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(PRIVATE_FILE_MODE)
            .open(&dest)
            .with_context(|| format!("unpack {:?}", member.path))?;
        let written =
            std::io::copy(data, &mut file).with_context(|| format!("unpack {:?}", member.path))?;
        if written != member.size {
            bail!("archive member {:?} is cut short", member.path);
        }
        file.flush()?;
        if let Some(t) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(member.mtime)) {
            file.set_modified(t)
                .with_context(|| format!("set the time of {:?}", member.path))?;
        }
        Ok(())
    })
}

/// Daemon-scope members a tarball can carry at its root, from
/// `KbPaths::state_members` (`StateScope::Daemon`, persistent).
const DAEMON_MEMBERS: [&str; 18] = [
    "slates",
    "term-prompts",
    "term-commands.json",
    "term-launches.json",
    "term-looked.json",
    "term-rules.json",
    "ideas.json",
    "groups.json",
    "term-order.json",
    "session-links.jsonl",
    "session-names.json",
    "ebooks.json",
    "dispatch",
    "term-pauses",
    "saved-queries.json",
    "memory-policy.json",
    "tombstone-era.json",
    "guest",
];

/// Which of [`DAEMON_MEMBERS`] the listing carries, in registry order.
fn daemon_members_in(listing: &[String]) -> Vec<&'static str> {
    DAEMON_MEMBERS
        .into_iter()
        .filter(|member| {
            let member: &str = member;
            listing.iter().any(|l| {
                l.as_str() == member
                    || l.strip_prefix(member)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .collect()
}

/// Per-kb sidecar dirs that exist live under `kb_state` but are absent
/// from the archive: a `--force` restore would delete them.
fn predated_members(listing: &[String], kb: &str, kb_state: &Path) -> Vec<&'static str> {
    [".attachments", ".proposals"]
        .into_iter()
        .filter(|dir| kb_state.join(dir).exists())
        .filter(|dir| {
            let root = format!("{kb}/{dir}");
            !listing
                .iter()
                .any(|l| *l == root || l.starts_with(&format!("{root}/")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;

    fn l(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// One hand-made member: name bytes, type, content.
    type Raw<'a> = (&'a [u8], tar::EntryType, &'a [u8]);

    fn m<'a>(name: &'a [u8], kind: tar::EntryType, body: &'a [u8]) -> Raw<'a> {
        (name, kind, body)
    }

    fn header(name: &[u8], kind: tar::EntryType, size: u64) -> tar::Header {
        let mut h = tar::Header::new_gnu();
        // Straight into the name field: the checked setter refuses the names
        // these tests are about.
        h.as_mut_bytes()[..name.len()].copy_from_slice(name);
        h.set_entry_type(kind);
        h.set_size(size);
        h.set_mode(0o777);
        h.set_mtime(1_700_000_000);
        if kind == tar::EntryType::Symlink || kind == tar::EntryType::Link {
            h.as_mut_bytes()[157..157 + 4].copy_from_slice(b"/tmp");
        }
        h.set_cksum();
        h
    }

    fn write_tarball(path: &Path, members: &[Raw<'_>]) {
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(path).unwrap(),
            flate2::Compression::fast(),
        );
        let mut b = tar::Builder::new(gz);
        for (name, kind, body) in members {
            b.append(&header(name, *kind, body.len() as u64), *body)
                .unwrap();
        }
        b.into_inner().unwrap().finish().unwrap();
    }

    const FILE: tar::EntryType = tar::EntryType::Regular;
    const DIR: tar::EntryType = tar::EntryType::Directory;

    fn good<'a>() -> Vec<Raw<'a>> {
        vec![
            m(b"notes/", DIR, b""),
            m(b"notes/index.db", FILE, b"NEW-DB"),
            m(b"notes/.review/", DIR, b""),
            m(b"notes/.review/c.json", FILE, b"{}"),
        ]
    }

    /// A state dir with a live `notes` kb beside the archive.
    fn live_state(tmp: &Path) -> (KbPaths, KbName) {
        let paths = KbPaths::rooted_at(tmp, "d");
        let kb = KbName::new("notes").unwrap();
        paths.ensure_dirs().unwrap();
        let state = paths.kb_state(&kb);
        std::fs::create_dir_all(state.join(".review")).unwrap();
        std::fs::write(state.join("index.db"), b"LIVE-DB").unwrap();
        std::fs::write(state.join(".review/mine.json"), b"{\"live\":1}").unwrap();
        (paths, kb)
    }

    /// Every path under `root` with its content.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        walkdir::WalkDir::new(root)
            .into_iter()
            .map(|e| e.unwrap())
            .map(|e| {
                let body = e
                    .file_type()
                    .is_file()
                    .then(|| std::fs::read(e.path()).unwrap());
                (e.path().to_path_buf(), body)
            })
            .collect()
    }

    const SMALL: Limits = Limits {
        member_bytes: 1000,
        total_bytes: 3000,
        members: 8,
    };

    /// `restore --force` of `tarball` fails naming `why` and changes nothing
    /// under the state dir or beside it.
    fn assert_refused(tarball: &Path, paths: &KbPaths, kb: &KbName, root: &Path, why: &str) {
        let before = snapshot(root);
        let err = restore(paths, kb, tarball, true, &SMALL).unwrap_err();
        assert!(format!("{err:#}").contains(why), "want {why:?}: {err:#}");
        assert_eq!(snapshot(root), before, "{why}");
    }

    #[test]
    fn a_bad_archive_leaves_the_live_state_untouched() {
        let big = vec![b'x'; 1001];
        let bulk = vec![b'x'; 900];
        let link = tar::EntryType::Symlink;
        let cases: Vec<(&str, Vec<Raw<'_>>)> = vec![
            ("outside", vec![m(b"notes/../../evil", FILE, b"x")]),
            ("outside", vec![m(b"../evil", FILE, b"x")]),
            ("outside", vec![m(b"/tmp/evil", FILE, b"x")]),
            ("a link", vec![m(b"notes/.attachments", link, b"")]),
            ("a link", vec![m(b"slates", link, b"")]),
            ("a link", vec![m(b"notes/hard", tar::EntryType::Link, b"")]),
            ("special", vec![m(b"notes/pipe", tar::EntryType::Fifo, b"")]),
            ("limit", vec![m(b"notes/big", FILE, &big)]),
            (
                "more than",
                vec![
                    m(b"notes/1", FILE, &bulk),
                    m(b"notes/2", FILE, &bulk),
                    m(b"notes/3", FILE, &bulk),
                    m(b"notes/4", FILE, &bulk),
                ],
            ),
            ("more than", vec![m(b"notes/d/", DIR, b""); 5]),
            // The unpack itself fails: the same file twice.
            ("c.json", vec![m(b"notes/.review/c.json", FILE, b"again")]),
        ];
        for (why, extra) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let (paths, kb) = live_state(tmp.path());
            let tarball = tmp.path().join("b.tar.gz");
            let mut members = good();
            members.extend(extra);
            write_tarball(&tarball, &members);
            assert_refused(&tarball, &paths, &kb, tmp.path(), why);
        }
    }

    #[test]
    fn a_wrong_cut_or_corrupt_tarball_leaves_the_live_state_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, kb) = live_state(tmp.path());
        let tarball = tmp.path().join("b.tar.gz");

        write_tarball(&tarball, &[m(b"other/index.db", FILE, b"x")]);
        assert_refused(&tarball, &paths, &kb, tmp.path(), "wrong tarball");

        std::fs::write(&tarball, b"not a tarball").unwrap();
        assert_refused(&tarball, &paths, &kb, tmp.path(), "not a readable");

        write_tarball(&tarball, &good());
        let whole = std::fs::read(&tarball).unwrap();
        std::fs::write(&tarball, &whole[..whole.len() / 2]).unwrap();
        assert_refused(&tarball, &paths, &kb, tmp.path(), "not a readable");

        // Only the gzip checksum (the 8 trailing bytes) is wrong.
        let mut flipped = whole.clone();
        let n = flipped.len();
        flipped[n - 8] ^= 0xff;
        std::fs::write(&tarball, &flipped).unwrap();
        assert_refused(&tarball, &paths, &kb, tmp.path(), "not a readable");

        // A header that promises far more than the archive holds.
        let mut body = header(b"notes/index.db", FILE, 1 << 50).as_bytes().to_vec();
        body.resize(4096, 0);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&body).unwrap();
        std::fs::write(&tarball, gz.finish().unwrap()).unwrap();
        let before = snapshot(tmp.path());
        let err = restore(&paths, &kb, &tarball, true, &LIMITS).unwrap_err();
        assert!(err.to_string().contains("limit"), "{err}");
        assert_eq!(snapshot(tmp.path()), before);
    }

    #[test]
    fn a_good_archive_replaces_the_state_and_is_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, kb) = live_state(tmp.path());
        let tarball = tmp.path().join("b.tar.gz");
        let mut members = good();
        members.push(m(b"slates/p/ledger.jsonl", FILE, b"{}\n"));
        members.push(m(b"unknown.json", FILE, b"ignored"));
        write_tarball(&tarball, &members);

        restore(&paths, &kb, &tarball, true, &SMALL).unwrap();
        let state = paths.kb_state(&kb);
        assert_eq!(std::fs::read(state.join("index.db")).unwrap(), b"NEW-DB");
        assert_eq!(std::fs::read(state.join(".review/c.json")).unwrap(), b"{}");
        assert!(!state.join(".review/mine.json").exists(), "replaced whole");
        assert!(
            state.join(DELETES_HELD_FILE).is_file(),
            "files that are not back yet must not cost their comments"
        );
        assert!(paths.state.join("slates/p/ledger.jsonl").is_file());
        assert!(!paths.state.join("unknown.json").exists());

        let meta = std::fs::metadata(state.join("index.db")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            meta.modified().unwrap(),
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
        );
        let leftovers: Vec<_> = std::fs::read_dir(&paths.state)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_running_daemon_blocks_replacing_live_state() {
        let tmp = tempfile::tempdir().unwrap();
        let (paths, kb) = live_state(tmp.path());
        let tarball = tmp.path().join("b.tar.gz");
        write_tarball(&tarball, &good());
        let pid_file = std::fs::File::create(paths.daemon_pid_file()).unwrap();
        pid_file.lock().unwrap();
        assert_refused(&tarball, &paths, &kb, tmp.path(), "daemon is running");
        drop(pid_file);
        restore(&paths, &kb, &tarball, true, &SMALL).unwrap();
    }

    /// v0.44 B1 — daemon JSON files ride the tarball root beside `slates/`
    /// and must be recognised; a kb dir named like one must not be.
    #[test]
    fn daemon_members_are_recognised_at_the_tarball_root_only() {
        let listing = l(&[
            "notes",
            "notes/index.db",
            "notes/slates",
            "slates",
            "slates/proj/ledger.jsonl",
            "term-prompts",
            "term-prompts/proj.json",
            "term-commands.json",
            "term-launches.json",
            "dispatch",
            "dispatch/ledger.jsonl",
            "term-pauses",
            "term-pauses/ledger.jsonl",
            "saved-queries.json",
            "tombstone-era.json",
            "guest",
            "guest/acts.jsonl",
            "guest-access",
            "guest-access/access.jsonl",
        ]);
        assert_eq!(
            daemon_members_in(&listing),
            vec![
                "slates",
                "term-prompts",
                "term-commands.json",
                "term-launches.json",
                "dispatch",
                "term-pauses",
                "saved-queries.json",
                "tombstone-era.json",
                "guest"
            ]
        );
        assert!(daemon_members_in(&l(&["notes", "notes/slates/x"])).is_empty());
    }

    /// A pre-v0.44 tarball has no `.attachments/`/`.proposals/`; `--force`
    /// would delete the live ones, so the restore must say so first.
    #[test]
    fn force_warns_when_the_archive_predates_a_live_sidecar_dir() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".attachments/a1")).unwrap();
        std::fs::create_dir_all(tmp.path().join(".proposals")).unwrap();
        let old = l(&["notes", "notes/index.db", "notes/.review/c.json"]);
        assert_eq!(
            predated_members(&old, "notes", tmp.path()),
            vec![".attachments", ".proposals"]
        );
        let new = l(&[
            "notes/index.db",
            "notes/.attachments",
            "notes/.attachments/a1/blob",
            "notes/.proposals/p.json",
        ]);
        assert!(predated_members(&new, "notes", tmp.path()).is_empty());
        // Nothing live to lose → nothing to warn about.
        let empty = tempfile::tempdir().unwrap();
        assert!(predated_members(&old, "notes", empty.path()).is_empty());
    }
}

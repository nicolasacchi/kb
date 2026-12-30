//! The files of a rotation, and the rotation a full slate does by itself.
//!
//! What goes into the new ledger is `kb_core::slate::carry_over`; this module
//! moves the files in an order that loses nothing at any crash point:
//!
//! 1. the new ledger is written in full to a temporary file and synced;
//! 2. the current ledger gets its archive name as a second name;
//! 3. the temporary file takes the place of `ledger.jsonl`;
//! 4. `meta.json` moves to the next generation.
//!
//! An archive named after the CURRENT generation means that a rotation
//! stopped after 2 or after 3. [`settle`] tells which, and undoes or finishes
//! it: at start for every slate, and before every write.

use super::*;

/// Finish or undo a rotation that was cut off. Caller holds the per-slug lock
/// (or nothing serves yet).
pub(super) fn settle(
    paths: &KbPaths,
    slug: &SlateSlug,
    meta: &mut SlateMeta,
) -> kb_core::Result<()> {
    let archive = paths.slate_archive_file(slug, meta.generation);
    if !archive.exists() {
        return Ok(());
    }
    let live = paths.slate_ledger_file(slug);
    if !live.exists() {
        // An older version moved the ledger away before it wrote the new one.
        std::fs::rename(&archive, &live)?;
        return Ok(());
    }
    let archived = std::fs::read(&archive)?;
    if std::fs::read(&live)?.starts_with(&archived) {
        // Stopped before the new ledger took over: every line is still in it.
        std::fs::remove_file(&archive)?;
        return Ok(());
    }
    // The newest number may be in the archive only: it must not be given again.
    meta.head_seq = meta.head_seq.max(newest_seq(&archived));
    next_generation(meta);
    save_meta(paths, slug, meta)
}

fn newest_seq(ledger: &[u8]) -> u64 {
    let lines = ledger.split(|b| *b == b'\n');
    let posts = lines.filter_map(|l| serde_json::from_slice::<Post>(l).ok());
    posts.map(|p| p.seq).max().unwrap_or(0)
}

/// The ledger as every write must see it: a cut-off rotation settled, and
/// `head_seq` not behind the last line. A daemon killed between that line and
/// `meta.json` would otherwise give its number to a second post, and of two
/// posts with one number a rotation can carry only one.
pub(super) fn load_settled(
    paths: &KbPaths,
    slug: &SlateSlug,
    meta: &mut SlateMeta,
) -> kb_core::Result<Vec<Post>> {
    settle(paths, slug, meta)?;
    let posts = load_posts(paths, slug)?;
    let newest = posts.iter().map(|p| p.seq).max().unwrap_or(0);
    meta.head_seq = meta.head_seq.max(newest);
    Ok(posts)
}

/// [`settle`] for every slate. Best effort: a slate that cannot be settled is
/// logged, and its next write tries again.
pub(crate) fn settle_at_start(paths: &KbPaths) {
    for slug in list_slugs(paths) {
        let settled = load_meta(paths, &slug).and_then(|meta| match meta {
            Some(mut meta) => settle(paths, &slug, &mut meta),
            None => Ok(()),
        });
        if let Err(e) = settled {
            tracing::warn!(slate = %slug, error = %e, "slate rotation not settled at start");
        }
    }
}

fn next_generation(meta: &mut SlateMeta) {
    meta.rotated_from = Some(meta.generation);
    meta.generation += 1;
    meta.carry_left_out = 0;
}

/// Archive the ledger and start the next generation with what is still in
/// play. Returns the new ledger's posts. `head_seq`, `closed_unix` and the
/// read markers of the last 30 days stay as they are.
pub(super) fn rotate_files(
    paths: &KbPaths,
    slug: &SlateSlug,
    meta: &mut SlateMeta,
    posts: &[Post],
    keep: &[u64],
    now_unix: i64,
    presence: &[Presence],
) -> kb_core::Result<Vec<Post>> {
    let carry = slate::carry_over(
        posts,
        now_unix,
        &LivePolicy::default(),
        presence,
        keep,
        meta.generation,
    );
    let mut text = String::new();
    for p in &carry.posts {
        text.push_str(&slate::to_ledger_line(p)?);
        text.push('\n');
    }
    let live = paths.slate_ledger_file(slug);
    let archive = paths.slate_archive_file(slug, meta.generation);
    let staged = paths.slate_dir(slug).join("ledger.jsonl.tmp");
    write_synced(&staged, text.as_bytes())?;
    if live.exists() {
        keep_as(&live, &archive)?;
        // On disk before the rename takes the old ledger's first name away.
        sync_dir(paths, slug);
    }
    std::fs::rename(&staged, &live)?;
    sync_dir(paths, slug);

    next_generation(meta);
    meta.carry_left_out = carry.left_out;
    meta.cursors
        .retain(|_, c| now_unix.saturating_sub(c.at) <= CURSOR_TTL_SECS);
    save_meta(paths, slug, meta)?;
    if carry.left_out > 0 {
        tracing::warn!(
            slate = %slug,
            carried = carry.posts.len(),
            left_out = carry.left_out,
            "slate rotated; some posts still in play did not fit and are in the archive only"
        );
    }
    Ok(carry.posts)
}

fn write_synced(path: &std::path::Path, bytes: &[u8]) -> kb_core::Result<()> {
    kb_core::fsx::write_private(path, bytes)?;
    std::fs::File::open(path)?.sync_all()?;
    Ok(())
}

fn sync_dir(paths: &KbPaths, slug: &SlateSlug) {
    let synced = std::fs::File::open(paths.slate_dir(slug)).and_then(|d| d.sync_all());
    if let Err(e) = synced {
        tracing::debug!(slate = %slug, error = %e, "slate directory not synced");
    }
}

/// Give `live` a second name. An archive that exists is never written over.
fn keep_as(live: &std::path::Path, archive: &std::path::Path) -> kb_core::Result<()> {
    match std::fs::hard_link(live, archive) {
        Ok(()) => Ok(()),
        Err(e) if archive.exists() => Err(e.into()),
        Err(_) => copy_as(live, archive),
    }
}

/// For a file system without hard links: a full copy, with the same time,
/// that appears under its name only when complete.
fn copy_as(live: &std::path::Path, archive: &std::path::Path) -> kb_core::Result<()> {
    let staged = live.with_file_name("ledger.archive.tmp");
    write_synced(&staged, &std::fs::read(live)?)?;
    let written = std::fs::metadata(live)?.modified()?;
    std::fs::File::options()
        .write(true)
        .open(&staged)?
        .set_modified(written)?;
    std::fs::rename(&staged, archive)?;
    Ok(())
}

/// The temporary files of a rotation, for the clean-up at start.
pub(super) fn is_temporary(name: &str) -> bool {
    name.starts_with("meta.json.tmp")
        || name.starts_with("ledger.jsonl.tmp")
        || name.starts_with("ledger.archive.tmp")
}

/// Ledger bytes one post takes, with some slack for what the daemon adds.
pub(super) fn line_bytes(body: &PostBody) -> u64 {
    let post = Post::mint(body.clone(), u64::MAX, i64::MAX);
    slate::to_ledger_line(&post).map_or(0, |l| l.len() as u64) + 256
}

/// Rotate first when `count` more posts of `bytes` in all would pass a cap.
/// Returns the event to announce, before the event of the post itself.
///
/// One attempt and never a refusal: what is carried fills half of each cap at
/// most, so there is room afterwards. A rotation that fails is logged and the
/// post goes in all the same; the next post tries again.
#[allow(clippy::too_many_arguments)]
pub(super) fn make_room(
    paths: &KbPaths,
    slug: &SlateSlug,
    meta: &mut SlateMeta,
    posts: &mut Vec<Post>,
    count: usize,
    bytes: u64,
    keep: &[u64],
    now_unix: i64,
    presence: &[Presence],
) -> kb_core::Result<Option<serde_json::Value>> {
    if posts.len() + count <= slate::LEDGER_MAX_POSTS
        && ledger_bytes(paths, slug) + bytes <= slate::LEDGER_MAX_BYTES as u64
    {
        return Ok(None);
    }
    let generation = meta.generation;
    match rotate_files(paths, slug, meta, posts, keep, now_unix, presence) {
        Ok(carried) => *posts = carried,
        Err(e) => {
            tracing::warn!(slate = %slug, error = %e, "full slate not rotated; the post goes in anyway");
            if let Some(stored) = load_meta(paths, slug)? {
                *meta = stored;
            }
            *posts = load_settled(paths, slug, meta)?;
        }
    }
    Ok((meta.generation != generation).then(|| event(slug, meta)))
}

/// [`make_room`] for one post, which may name posts of the old ledger.
pub(super) fn make_room_for(
    paths: &KbPaths,
    slug: &SlateSlug,
    meta: &mut SlateMeta,
    posts: &mut Vec<Post>,
    body: &mut PostBody,
    now_unix: i64,
    presence: &[Presence],
) -> kb_core::Result<Option<serde_json::Value>> {
    let keep: Vec<u64> = [body.re, body.supersedes, body.over]
        .into_iter()
        .flatten()
        .collect();
    // `take #n` has its subject from the hand, which may stay behind.
    let inherited = body
        .re
        .filter(|_| body.kind == Kind::Take && body.subject.is_none())
        .and_then(|n| posts.iter().find(|p| p.seq == n))
        .and_then(|hand| hand.subject.clone());
    let bytes = line_bytes(body);
    let rotated = make_room(
        paths, slug, meta, posts, 1, bytes, &keep, now_unix, presence,
    )?;
    if rotated.is_some() {
        slate::retarget_carried(body, posts);
        body.subject = body.subject.take().or(inherited);
    }
    Ok(rotated)
}

/// `slate.updated` of a rotation, the same for the verb and the automatic one.
pub(super) fn event(slug: &SlateSlug, meta: &SlateMeta) -> serde_json::Value {
    json!({
        "slug": slug.as_str(),
        "seq": meta.head_seq,
        "kind": "rotate",
        "id": serde_json::Value::Null,
        "topic": serde_json::Value::Null,
        "re": serde_json::Value::Null,
        "hide": serde_json::Value::Null,
        "pin": serde_json::Value::Null,
    })
}

/// The newest post may be in an archive: the header shows the slate's head.
pub(super) fn show_head(digest: &mut SlateDigest, meta: &SlateMeta) {
    if digest.head_seq < meta.head_seq {
        digest.head_seq = meta.head_seq;
        digest.text = slate::render(digest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_767_225_600;

    /// A slate with a warn, which is carried, and a plain `tried`, which is not.
    fn slate() -> (tempfile::TempDir, KbPaths, SlateSlug, SlateMeta) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "smoke".to_string());
        let slug = SlateSlug::new("demo").unwrap();
        let mut meta = SlateMeta::new(&slug, NOW);
        for kind in ["warn", "tried"] {
            let v = json!({"kind": kind, "line": kind, "prov": {"harness": "claude"}});
            let post = Post::mint(serde_json::from_value(v).unwrap(), meta.head_seq + 1, NOW);
            append_line(&paths, &slug, &post).unwrap();
            meta.head_seq = post.seq;
        }
        save_meta(&paths, &slug, &meta).unwrap();
        (tmp, paths, slug, meta)
    }

    fn live(paths: &KbPaths, slug: &SlateSlug) -> Vec<u64> {
        let posts = load_posts(paths, slug).unwrap();
        posts.iter().map(|p| p.seq).collect()
    }

    fn generation(paths: &KbPaths, slug: &SlateSlug) -> (u32, Option<u32>) {
        let meta = load_meta(paths, slug).unwrap().unwrap();
        (meta.generation, meta.rotated_from)
    }

    #[test]
    fn stopped_before_the_new_ledger_took_over_is_undone() {
        let (_tmp, paths, slug, _) = slate();
        let archive = paths.slate_archive_file(&slug, 1);
        std::fs::hard_link(paths.slate_ledger_file(&slug), &archive).unwrap();
        std::fs::write(paths.slate_dir(&slug).join("ledger.jsonl.tmp"), b"half").unwrap();

        remove_leftover_meta_tmp(&paths);
        settle_at_start(&paths);
        assert_eq!(live(&paths, &slug), [1, 2], "every post is there");
        assert_eq!(generation(&paths, &slug), (1, None));
        assert!(!archive.exists());
        let files = std::fs::read_dir(paths.slate_dir(&slug)).unwrap().count();
        assert_eq!(files, 2, "ledger.jsonl and meta.json");
    }

    #[test]
    fn stopped_before_the_meta_was_written_is_finished() {
        let (_tmp, paths, slug, meta) = slate();
        let before = std::fs::read(paths.slate_ledger_file(&slug)).unwrap();
        let posts = load_posts(&paths, &slug).unwrap();
        rotate_files(&paths, &slug, &mut meta.clone(), &posts, &[], NOW, &[]).unwrap();
        // The meta of before the rotation: it never got written.
        save_meta(&paths, &slug, &meta).unwrap();

        settle_at_start(&paths);
        assert_eq!(live(&paths, &slug), [1]);
        assert_eq!(generation(&paths, &slug), (2, Some(1)));
        let archive = paths.slate_archive_file(&slug, 1);
        assert_eq!(std::fs::read(&archive).unwrap(), before);
        // Settled once: a second start changes nothing.
        settle_at_start(&paths);
        assert_eq!(generation(&paths, &slug), (2, Some(1)));
    }

    /// Killed after the ledger line and before `meta.json`: the number of that
    /// line is taken, also when a rotation left the line in the archive.
    #[test]
    fn a_number_is_never_given_twice() {
        let (_tmp, paths, slug, meta) = slate();
        let mut stale = meta.clone();
        stale.head_seq = 1;
        save_meta(&paths, &slug, &stale).unwrap();
        let body = json!({"kind": "idea", "line": "next", "prov": {"harness": "claude"}});
        let registry = crate::slate_registry::SlateRegistry::new();
        let appended = append_locked(
            &paths,
            &registry,
            &slug,
            serde_json::from_value(body).unwrap(),
            "me".to_string(),
            NOW,
            &[],
        );
        assert_eq!(appended.ok().unwrap().response.post.seq, 3);
        assert_eq!(live(&paths, &slug), [1, 2, 3]);

        let (_tmp, paths, slug, _) = slate();
        save_meta(&paths, &slug, &stale).unwrap();
        let (after, _) = rotate_locked(&paths, &slug, NOW, &[]).unwrap().unwrap();
        assert_eq!((live(&paths, &slug), after.head_seq), (vec![1], 2));
        // The same, with that rotation cut off before its meta.
        save_meta(&paths, &slug, &stale).unwrap();
        settle_at_start(&paths);
        let healed = load_meta(&paths, &slug).unwrap().unwrap();
        assert_eq!((healed.generation, healed.head_seq), (2, 2));
    }

    #[test]
    fn a_ledger_moved_away_by_an_older_version_comes_back() {
        let (_tmp, paths, slug, _) = slate();
        let archive = paths.slate_archive_file(&slug, 1);
        std::fs::rename(paths.slate_ledger_file(&slug), &archive).unwrap();
        settle_at_start(&paths);
        assert_eq!(live(&paths, &slug), [1, 2]);
        assert_eq!(generation(&paths, &slug), (1, None));
    }

    /// The crash is settled by the next write too, not only at start.
    #[test]
    fn the_verb_settles_first_and_overwrites_no_archive() {
        let (_tmp, paths, slug, meta) = slate();
        let posts = load_posts(&paths, &slug).unwrap();
        rotate_files(&paths, &slug, &mut meta.clone(), &posts, &[], NOW, &[]).unwrap();
        save_meta(&paths, &slug, &meta).unwrap();
        let first = std::fs::read(paths.slate_archive_file(&slug, 1)).unwrap();

        let (after, carried) = rotate_locked(&paths, &slug, NOW, &[]).unwrap().unwrap();
        assert_eq!((after.generation, carried), (3, 1));
        let kept = std::fs::read(paths.slate_archive_file(&slug, 1)).unwrap();
        assert_eq!(kept, first);
        assert_eq!(live(&paths, &slug), [1]);
    }

    /// The archive cannot be written: the post goes in all the same, nothing
    /// is lost, and the next post rotates.
    #[test]
    fn a_rotation_that_fails_refuses_nobody() {
        let (_tmp, paths, slug, mut meta) = slate();
        let blocked = paths.slate_dir(&slug).join("ledger.jsonl.tmp");
        std::fs::create_dir(&blocked).unwrap();
        let mut posts = load_posts(&paths, &slug).unwrap();
        let room = |meta: &mut SlateMeta, posts: &mut Vec<Post>| {
            let full = slate::LEDGER_MAX_POSTS;
            make_room(&paths, &slug, meta, posts, full, 0, &[], NOW, &[]).unwrap()
        };
        assert!(room(&mut meta, &mut posts).is_none());
        assert_eq!((posts.len(), meta.generation), (2, 1));

        std::fs::remove_dir(&blocked).unwrap();
        let told = room(&mut meta, &mut posts).unwrap();
        assert_eq!((&told["kind"], &told["seq"]), (&json!("rotate"), &json!(2)));
        assert_eq!((posts.len(), meta.generation), (1, 2));
    }

    #[test]
    fn a_copy_stands_in_for_a_hard_link_and_no_archive_is_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let (live, archive) = (tmp.path().join("ledger.jsonl"), tmp.path().join("a"));
        std::fs::write(&live, b"one\n").unwrap();
        copy_as(&live, &archive).unwrap();
        assert_eq!(std::fs::read(&archive).unwrap(), b"one\n");
        let time = |p: &std::path::Path| std::fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(time(&archive), time(&live));

        std::fs::write(&live, b"two\n").unwrap();
        assert!(keep_as(&live, &archive).is_err());
        assert_eq!(std::fs::read(&archive).unwrap(), b"one\n");
    }
}

//! The built web files a page asks for first, kept in memory.
//!
//! A page asks for dozens of files at once. When the disk is busy and the page
//! cache has let them go, each one waits for the disk. So the files under
//! `assets/` and `fonts/` are read once, in the background, and answered from
//! here. Everything else, and whatever is not here (yet), comes from the disk
//! as before, with the same bytes and headers.
//!
//! A `dist` can be replaced under a running daemon, so size and times decide
//! whether what is held still counts, without reading a file. Those of the
//! folder `assets/` show a new or missing name. They do not show new bytes
//! under an old name, nor the rest of a file that was still being written when
//! it was read, so those of the file itself are looked at too.

use crate::precompressed::{accepts, Form};
use axum::http::HeaderMap;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// A larger file stays on the disk. Among the build's compressed copies that is
/// the diagram renderer alone; without copies it is a handful that few pages load.
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Default)]
pub struct WebFiles {
    loaded: RwLock<Option<Arc<Loaded>>>,
    loading: AtomicBool,
}

#[derive(Debug)]
struct Loaded {
    /// `assets/` before it was read.
    assets: Option<Stamp>,
    /// By path inside `dist`.
    files: HashMap<String, Held>,
}

#[derive(Debug)]
struct Held {
    /// What was read: the brotli copy if there is one, else the file. A file
    /// with a copy, and its gzip copy, stay on the disk: every current browser
    /// takes the brotli one.
    form: Form,
    brotli: bool,
    /// Of what was read, before it was read.
    stamp: Stamp,
}

/// What changes when a file or the list of a folder does. No inode number: in
/// a container's layered file system it can change by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            size: meta.size(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// What [`WebFiles::find`] says.
pub(crate) struct Found {
    /// What to send. `None`: ask the disk.
    pub(crate) form: Option<Form>,
    /// What is held is out of date, or nothing is: [`WebFiles::load`] again.
    pub(crate) stale: bool,
}

impl WebFiles {
    /// Look for `rel`, a path inside `dist`. Asks the disk for times only, but
    /// even that blocks.
    pub(crate) fn find(&self, dist: &Path, rel: &str, request: &HeaderMap) -> Found {
        let miss = |stale| Found { form: None, stale };
        let asset = rel.starts_with("assets/");
        if !asset && !rel.starts_with("fonts/") {
            return miss(false);
        }
        let loaded = self
            .loaded
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(loaded) = loaded else {
            return miss(true);
        };
        if asset && Stamp::of(&dist.join("assets")) != loaded.assets {
            return miss(true);
        }
        let Some(held) = loaded.files.get(rel) else {
            return miss(false);
        };
        let now = if !held.brotli {
            Stamp::of(&dist.join(rel))
        } else if accepts(request, "br") {
            Stamp::of(&dist.join(format!("{rel}.br")))
        } else {
            return miss(false);
        };
        if now != Some(held.stamp) {
            return miss(true);
        }
        Found {
            form: Some(held.form.clone()),
            stale: false,
        }
    }

    /// Read the files of `dist`. Blocking. Returns at once while another call
    /// is at it; ends early, with nothing changed, once `stop` says so.
    pub(crate) fn load(&self, dist: &Path, stop: impl Fn() -> bool) {
        if self.loading.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(loaded) = read_dist(dist, stop) {
            tracing::info!(files = loaded.files.len(), "web files held in memory");
            let mut held = self.loaded.write().unwrap_or_else(|e| e.into_inner());
            *held = Some(Arc::new(loaded));
        }
        self.loading.store(false, Ordering::Release);
    }
}

fn read_dist(dist: &Path, stop: impl Fn() -> bool) -> Option<Loaded> {
    let mut files = HashMap::new();
    // Every stamp is taken before the read: a change in between then shows as
    // one, instead of being missed.
    let assets = Stamp::of(&dist.join("assets"));
    let names = regular_files(dist, "assets");
    for name in &names {
        if stop() {
            return None;
        }
        if name.ends_with(".br") || name.ends_with(".gz") {
            continue;
        }
        let copy = format!("{name}.br");
        let brotli = names.contains(&copy);
        if !brotli && names.contains(&format!("{name}.gz")) {
            continue;
        }
        let from = if brotli { &copy } else { name };
        if let Some(held) = read(&dist.join("assets").join(from), brotli) {
            files.insert(format!("assets/{name}"), held);
        }
    }
    for name in regular_files(dist, "fonts") {
        if stop() {
            return None;
        }
        if let Some(held) = read(&dist.join("fonts").join(&name), false) {
            files.insert(format!("fonts/{name}"), held);
        }
    }
    Some(Loaded { assets, files })
}

fn read(path: &Path, brotli: bool) -> Option<Held> {
    let stamp = Stamp::of(path)?;
    (stamp.size <= MAX_BYTES).then_some(())?;
    let form = Form::new(brotli.then_some("br"), std::fs::read(path).ok()?);
    Some(Held {
        form,
        brotli,
        stamp,
    })
}

/// The name of each file directly in `dist/<folder>`. No links: the disk
/// path decides about those, and none if the folder itself leads elsewhere.
fn regular_files(dist: &Path, folder: &str) -> HashSet<String> {
    let dir = dist.join(folder);
    let inside = match (dist.canonicalize(), dir.canonicalize()) {
        (Ok(dist), Ok(dir)) => dir == dist.join(folder),
        _ => false,
    };
    if !inside {
        return HashSet::new();
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            // Does not follow a link.
            entry.metadata().ok()?.is_file().then_some(())?;
            entry.file_name().into_string().ok()
        })
        .collect()
}

//! `kb model {list, download, set, rm}` — embedding-model lifecycle CLI
//! per topic 02 §Decisions.
//!
//! Storage layout (per spike-fastembed finding 5):
//!   <XDG_CACHE_HOME>/kb/models/<model-name>/<hf-revision>/
//! The `kb_core::embed` module owns the layout; this CLI is a thin wrapper
//! around `Embedder::new` (which triggers fastembed's hf-hub download on
//! first use) plus simple file-system bookkeeping.

use super::{load_config_or_default, resolve_config_path};
use anyhow::{anyhow, bail, Result};
use kb_core::embed::{model_info, models_cache_dir, SUPPORTED_MODELS};
use kb_core::embed_digests;
use kb_core::paths::KbPaths;
use kb_core::types::KbName;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub async fn run(args: ModelArgs, config_path: Option<&PathBuf>) -> Result<()> {
    match args {
        ModelArgs::List => list_models(config_path),
        ModelArgs::Download { name, from } => download_model(&name, from.as_deref()).await,
        ModelArgs::Set { name, kb, in_place } => {
            set_model(config_path, &name, kb.as_deref(), in_place).await
        }
        ModelArgs::Rm { name, force } => remove_model(config_path, &name, force),
    }
}

#[derive(Debug, Clone)]
pub enum ModelArgs {
    List,
    Download {
        name: String,
        from: Option<PathBuf>,
    },
    Set {
        name: String,
        kb: Option<String>,
        in_place: bool,
    },
    Rm {
        name: String,
        force: bool,
    },
}

fn cache_dir() -> Result<PathBuf> {
    let paths = KbPaths::new("default")?;
    Ok(models_cache_dir(&paths.cache))
}

/// Locate `model_name` in fastembed's on-disk cache. fastembed 5 stores
/// models under the HF-hub layout (`models--<org>--<name>`); a flat
/// `<name>` directory is also accepted (forward-compat / pre-seeded
/// caches like the Docker image's). Returns the cache subdir if present.
fn cached_model_dir(cache: &Path, model_name: &str) -> Option<PathBuf> {
    let flat = cache.join(model_name);
    if flat.exists() {
        return Some(flat);
    }
    let suffix = format!("--{model_name}");
    std::fs::read_dir(cache).ok()?.flatten().find_map(|e| {
        let n = e.file_name();
        let n = n.to_string_lossy();
        (n.starts_with("models--") && n.ends_with(suffix.as_str())).then(|| e.path())
    })
}

/// D3 — render the "daemon default" line shown above the `kb model list`
/// table. Pure function on the `[defaults]` block so the formatting is
/// unit-testable. Three states surfaced:
///
/// - `[defaults] embedding_model = "name"` → "from [defaults]"
/// - `disable_embedder_fallback = true` (no `embedding_model`) → "(none —
///   disabled)"
/// - neither set → "registry fallback" (currently `bge-small-en-v1.5`)
fn daemon_default_line(defaults: &kb_core::config::DefaultsSection) -> String {
    if let Some(name) = defaults.embedding_model.as_deref() {
        return match model_info(name) {
            Some(info) => format!(
                "daemon default: {} ({}-d, from [defaults])",
                info.name, info.dim
            ),
            None => format!(
                "daemon default: {name:?} (unknown — will fall through to registry default)"
            ),
        };
    }
    if defaults.disable_embedder_fallback {
        return "daemon default: (none — disable_embedder_fallback set; \
                semantic/hybrid disabled for kbs without an explicit model)"
            .to_string();
    }
    match SUPPORTED_MODELS.iter().find(|m| m.default) {
        Some(info) => format!(
            "daemon default: {} ({}-d, registry fallback)",
            info.name, info.dim
        ),
        None => "daemon default: (none — no registry default registered)".to_string(),
    }
}

fn list_models(config_path: Option<&PathBuf>) -> Result<()> {
    let cfg_path = resolve_config_path(config_path)?;
    let cfg = load_config_or_default(&cfg_path)?;
    // Map from model name → list of kbs that reference it. Pre-fix
    // (deep-review M-cli) this rendered USED-BY as literal "default
    // kb" whenever ANY kb used the model, regardless of which kb.
    let mut kbs_by_model: std::collections::BTreeMap<&str, Vec<&str>> =
        std::collections::BTreeMap::new();
    for (name, section) in &cfg.kb {
        if let Some(model) = cfg.resolved_embedding_model(section) {
            kbs_by_model.entry(model).or_default().push(name.as_str());
        }
    }

    let cache = cache_dir()?;
    println!("{}", daemon_default_line(&cfg.defaults));
    println!();

    println!(
        "{:<32} {:<8} {:<10} {:<10} USED-BY",
        "MODEL", "DIM", "LICENSE", "STATUS"
    );
    for m in SUPPORTED_MODELS {
        let status = if cached_model_dir(&cache, m.name).is_some() {
            "downloaded"
        } else {
            "(remote)"
        };
        let used_by = match kbs_by_model.get(m.name) {
            Some(kbs) => kbs.join(","),
            None => "-".to_string(),
        };
        println!(
            "{:<32} {:<8} {:<10} {:<10} {}",
            m.name, m.dim, m.license, status, used_by
        );
    }
    Ok(())
}

async fn download_model(name: &str, from: Option<&std::path::Path>) -> Result<()> {
    let info =
        model_info(name).ok_or_else(|| anyhow!("unknown model: {name:?}; try `kb model list`"))?;
    let cache = cache_dir()?;
    std::fs::create_dir_all(&cache)?;

    if let Some(_path) = from {
        // v0.2: extract a pre-downloaded tarball. v0.1 prints a clear note.
        anyhow::bail!(
            "--from <PATH> (air-gapped install) not implemented in v0.1; \
             remove the flag and let fastembed download from HF."
        );
    }

    eprintln!(
        "downloading {} ({} MB approx) to {} ...",
        info.name,
        info.approx_size_mb,
        cache.display()
    );
    // kb-cli links no ONNX — delegate the actual download to the kb-embedder
    // binary (`--download-only` loads the model into the cache, then exits).
    let bin = kb_core::embed_ipc::locate_embedder_bin()
        .map_err(|e| anyhow!("`kb model download` needs the kb-embedder binary: {e}"))?;
    let status = std::process::Command::new(&bin)
        .arg("--model")
        .arg(name)
        .arg("--cache")
        .arg(&cache)
        .arg("--download-only")
        .status()
        .map_err(|e| anyhow!("spawn {}: {e}", bin.display()))?;
    if !status.success() {
        bail!("failed to download {name} (kb-embedder exited with {status})");
    }
    // kb-embedder compared the files with the committed table and would have
    // failed on a difference; "ready" must not read as "verified" when the
    // table has no entry.
    match embed_digests::pinned(name) {
        Some(_) => println!("✓ {name} ready and verified at {}", cache.display()),
        None => {
            println!("✓ {name} ready at {}", cache.display());
            println!("  {}", embed_digests::unverified_note(name));
        }
    }
    Ok(())
}

async fn set_model(
    config_path: Option<&PathBuf>,
    name: &str,
    kb: Option<&str>,
    in_place: bool,
) -> Result<()> {
    let cfg_path = resolve_config_path(config_path)?;
    // The daemon name, not the kb name (deep-review C2).
    set_model_at(&cfg_path, name, kb, in_place, KbPaths::new).await
}

async fn set_model_at(
    cfg_path: &Path,
    name: &str,
    kb: Option<&str>,
    in_place: bool,
    paths_of: impl FnOnce(String) -> kb_core::Result<KbPaths>,
) -> Result<()> {
    let info =
        model_info(name).ok_or_else(|| anyhow!("unknown model: {name:?}; try `kb model list`"))?;
    let mut cfg = load_config_or_default(cfg_path)?;

    let target_kb = match kb {
        Some(k) => KbName::new(k).map_err(|e| anyhow!("invalid kb {k:?}: {e}"))?,
        None if cfg.kb.len() == 1 => cfg.kb.keys().next().unwrap().clone(),
        None => {
            return Err(anyhow!(
                "must specify --kb when multiple kbs are configured (or none)"
            ))
        }
    };

    let section = cfg
        .kb
        .get(&target_kb)
        .ok_or_else(|| anyhow!("kb {target_kb} not found in {}", cfg_path.display()))?;

    // The model in use, wherever it is set: here, in `[defaults]`, or nowhere.
    let old = cfg.resolved_embedding_model(section).and_then(model_info);
    if let Some(old) = old.filter(|old| old.dim != info.dim) {
        if in_place {
            return Err(anyhow!(
                "--in-place requires the new model to have the same embedding dim. \
                 A different-dim swap means the lance dataset's `embedding` column width \
                 differs from what the new model emits — `Storage::open` will refuse \
                 to reopen this kb on the daemon side, and an in-place NULL-out wouldn't \
                 help. Drop --in-place, accept the full reindex (stand up a fresh kb \
                 against the same source dir, or wipe `<state>/<daemon>/{target_kb}/lance` \
                 first), then run `kb daemon`."
            ));
        }
        eprintln!(
            "warning: changing model {} ({}-dim) → {} ({}-dim).\n\
             the vectors have another width, so the daemon will not open this kb's index:\n\
             with the daemon stopped, remove <state>/<daemon>/{target_kb}/lance.\n\
             the next start then builds it again and embeds every document.",
            old.name, old.dim, info.name, info.dim
        );
    }

    // v0.3 G4 — take the old vectors out, so that no search finds them and the
    // next start of the daemon embeds every document again.
    //
    // What decides is the flag, never the model kb.toml names: with the model
    // in `[defaults]`, or changed there before this ran, the file cannot say
    // which model made the vectors. The width is compared with the one on disk
    // when the index is opened. All of it comes before kb.toml is saved: a
    // refusal changes nothing.
    //
    // The clear runs by opening lance in-process via a one-shot
    // StorageActor, and only one writer per kb may hold the dataset; if the
    // daemon is up the live actor is the writer and ours would race with it.
    // Refuse loudly in that case (deep-review C1). The probe is best-effort —
    // false negatives are still possible.
    if in_place {
        if daemon_appears_running(&cfg.server.addr) {
            bail!(
                "daemon at {} appears to be running. Stop it before `kb model set --in-place` \
                 (only one writer per kb may hold the lance dataset; \
                 a concurrent in-place clear corrupts the daemon's open file handles). \
                 Or leave out --in-place and, once the daemon runs with the new model, \
                 use `kb reindex --kb {target_kb}`.",
                cfg.server.addr
            );
        }
        let daemon_name = cfg.daemon.name.as_deref().unwrap_or("default");
        let paths = paths_of(daemon_name.to_string())?;
        let lance = paths.kb_lance(&target_kb);
        if lance.exists() {
            let sqlite = paths.kb_sqlite(&target_kb);
            let dim = i32::try_from(info.dim)?;
            let handle = kb_core::storage::StorageActor::spawn(lance, sqlite, Some(dim)).await?;
            handle.clear_embeddings().await?;
            handle.shutdown().await;
            println!("✓ old vectors removed; the next `kb daemon` makes them again");
        } else {
            eprintln!(
                "(no existing lance table at {}; nothing to clear)",
                paths.kb_state(&target_kb).display()
            );
        }
    }

    if let Some(section) = cfg.kb.get_mut(&target_kb) {
        section.embedding_model = Some(name.to_string());
    }
    cfg.save(cfg_path)?;

    println!(
        "✓ kb {target_kb} embedding_model = {name:?} (in {})",
        cfg_path.display()
    );
    if !in_place && old.is_some_and(|old| old.name != info.name && old.dim == info.dim) {
        println!(
            "  the vectors are still those of the old model: restart the daemon, then run\n  \
             `kb reindex --kb {target_kb}`. Until that is done this kb is searched by words"
        );
    }
    if info.download_by_hand && cached_model_dir(&cache_dir()?, name).is_none() {
        println!("  this model is not here yet: `kb model download {name}`");
    }
    Ok(())
}

/// Same shape as `commands::reset::daemon_appears_running` — a TCP probe
/// against the configured listen address. False positives are possible
/// (another process holding the port), false negatives too on a busy
/// machine; this is a guardrail, not a guarantee. Stays local rather
/// than getting hoisted to a shared helper to keep the dependency
/// graph between commands flat.
///
/// K9: `to_socket_addrs` so `localhost:4000` (hostname) parses.
fn daemon_appears_running(addr: &str) -> bool {
    use std::net::ToSocketAddrs;
    let socket_addrs = match addr.to_socket_addrs() {
        Ok(it) => it.collect::<Vec<_>>(),
        Err(_) => return false,
    };
    socket_addrs
        .into_iter()
        .any(|sa| std::net::TcpStream::connect_timeout(&sa, Duration::from_millis(200)).is_ok())
}

fn remove_model(config_path: Option<&PathBuf>, name: &str, force: bool) -> Result<()> {
    let _info =
        model_info(name).ok_or_else(|| anyhow!("unknown model: {name:?}; try `kb model list`"))?;
    let cfg_path = resolve_config_path(config_path)?;
    let cfg = load_config_or_default(&cfg_path)?;

    let referencing: Vec<&KbName> = cfg
        .kb
        .iter()
        .filter(|(_, s)| cfg.resolved_embedding_model(s) == Some(name))
        .map(|(k, _)| k)
        .collect();

    if !referencing.is_empty() && !force {
        let names: Vec<_> = referencing.iter().map(|k| k.as_str()).collect();
        return Err(anyhow!(
            "model {name:?} is referenced by kb(s): {}; \
             use `--force` to remove anyway (those kbs will lose semantic+hybrid search)",
            names.join(", ")
        ));
    }

    let cache = cache_dir()?;
    match cached_model_dir(&cache, name) {
        Some(model_dir) => {
            std::fs::remove_dir_all(&model_dir)?;
            println!("✓ removed {}", model_dir.display());
        }
        None => println!("(model {name:?} was not in cache; nothing to remove)"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_appears_running_false_for_unresolvable_addr() {
        // Reset.rs has the same shape; lock the contract for model.rs's
        // own copy. Post-K9 `to_socket_addrs` resolves hostnames, so
        // garbage strings still fail (DNS won't resolve them).
        assert!(!daemon_appears_running("not an addr"));
        assert!(!daemon_appears_running(""));
    }

    #[test]
    fn daemon_appears_running_false_for_unbound_port() {
        // Pick a port that's almost certainly not in use. Test isn't
        // perfect (port could be in use by other workspace tests) but
        // the failure mode is a noisy false-positive — not silent.
        assert!(!daemon_appears_running("127.0.0.1:1"));
    }

    #[test]
    fn daemon_appears_running_handles_hostname_port() {
        // K9 regression: `SocketAddr::parse` rejects `localhost:4000`
        // (hostname not IP) and the guard silently false-negatived.
        // Post-fix `to_socket_addrs` resolves `localhost` and the
        // probe runs. Port 1 should fail to connect; the contract is
        // that the FUNCTION RETURNED without panicking and gave a
        // false (no connection) rather than a parse-failure short-
        // circuit.
        assert!(!daemon_appears_running("localhost:1"));
    }

    #[test]
    fn daemon_default_line_uses_registry_fallback_when_unset() {
        let defaults = kb_core::config::DefaultsSection::default();
        let line = daemon_default_line(&defaults);
        assert!(
            line.contains("bge-small-en-v1.5") && line.contains("384"),
            "default rendering must name the registry default + dim: {line}"
        );
        assert!(line.contains("registry fallback"), "got: {line}");
    }

    #[test]
    fn daemon_default_line_uses_defaults_section_when_set() {
        let defaults = kb_core::config::DefaultsSection {
            embedding_model: Some("bge-large-en-v1.5".into()),
            ..Default::default()
        };
        let line = daemon_default_line(&defaults);
        assert!(
            line.contains("bge-large-en-v1.5") && line.contains("1024"),
            "rendering must name the [defaults] model + dim: {line}"
        );
        assert!(line.contains("from [defaults]"), "got: {line}");
    }

    #[test]
    fn daemon_default_line_flags_unknown_model_name() {
        let defaults = kb_core::config::DefaultsSection {
            embedding_model: Some("not-a-real-model".into()),
            ..Default::default()
        };
        let line = daemon_default_line(&defaults);
        assert!(line.contains("not-a-real-model"), "got: {line}");
        assert!(line.contains("unknown"), "got: {line}");
    }

    #[test]
    fn daemon_default_line_reports_disabled_when_fallback_off() {
        let defaults = kb_core::config::DefaultsSection {
            disable_embedder_fallback: true,
            ..Default::default()
        };
        let line = daemon_default_line(&defaults);
        assert!(line.contains("disable_embedder_fallback"), "got: {line}");
        assert!(line.contains("disabled"), "got: {line}");
    }

    /// A stopped daemon with one stored document of bge-large, and the model in
    /// `[defaults]`, where the command used to skip the clearing in silence.
    async fn stored_vector_after(
        defaults: &str,
        model: &str,
        in_place: bool,
    ) -> (Result<()>, usize, usize, String) {
        use kb_core::storage::{schema::Doc, StorageActor};
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("kb.toml");
        std::fs::write(
            &cfg_path,
            format!(
                "[server]\naddr = \"127.0.0.1:1\"\n[defaults]\nembedding_model = \"{defaults}\"\n\
                 [kb.notes]\npath = {:?}\n",
                tmp.path()
            ),
        )
        .unwrap();
        let paths = KbPaths::rooted_at(tmp.path(), "default");
        let notes = KbName::new("notes").unwrap();
        let open =
            || StorageActor::spawn(paths.kb_lance(&notes), paths.kb_sqlite(&notes), Some(1024));
        std::fs::create_dir_all(paths.kb_state(&notes)).unwrap();
        let storage = open().await.unwrap();
        let mut doc = Doc::placeholder("a", "/tmp/a.html");
        doc.embedding = Some(vec![0.5; 1024]);
        doc.content_hash = Some("abc".into());
        storage.upsert_doc(doc).await.unwrap();
        storage.shutdown().await;

        let at = paths.clone();
        let done = set_model_at(&cfg_path, model, Some("notes"), in_place, |_| Ok(at)).await;

        let storage = open().await.unwrap();
        let vectors = storage.list_embeddings().await.unwrap().len();
        let known = storage.list_content_hashes().await.unwrap().len();
        storage.shutdown().await;
        let saved = std::fs::read_to_string(&cfg_path).unwrap();
        (done, vectors, known, saved)
    }

    #[tokio::test]
    async fn in_place_clears_the_vectors_when_the_model_is_set_in_defaults() {
        // Also when `[defaults]` names the new model already.
        for defaults in ["bge-large-en-v1.5", "bge-m3"] {
            let (done, vectors, known, saved) = stored_vector_after(defaults, "bge-m3", true).await;
            done.unwrap();
            assert_eq!(vectors, 0, "{defaults}");
            assert_eq!(known, 0, "the next start must embed it again: {defaults}");
            let cfg = kb_core::config::KbConfig::from_toml_str(&saved).unwrap();
            let notes = &cfg.kb[&KbName::new("notes").unwrap()];
            assert_eq!(notes.embedding_model.as_deref(), Some("bge-m3"));
        }
        // Without the flag nothing is removed.
        let (done, vectors, known, _) =
            stored_vector_after("bge-large-en-v1.5", "bge-m3", false).await;
        done.unwrap();
        assert_eq!((vectors, known), (1, 1));
    }

    #[tokio::test]
    async fn in_place_refuses_another_width_and_changes_nothing() {
        // The second: `[defaults]` was changed first, so only the index says it.
        for defaults in ["bge-large-en-v1.5", "bge-base-en-v1.5"] {
            let (done, vectors, _, saved) =
                stored_vector_after(defaults, "bge-base-en-v1.5", true).await;
            assert!(done.is_err(), "{defaults}");
            assert_eq!(vectors, 1, "{defaults}");
            let cfg = kb_core::config::KbConfig::from_toml_str(&saved).unwrap();
            let notes = &cfg.kb[&KbName::new("notes").unwrap()];
            assert_eq!(notes.embedding_model, None, "{defaults}: kb.toml was saved");
        }
    }

    #[test]
    fn a_model_that_defaults_name_is_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("kb.toml");
        std::fs::write(
            &cfg_path,
            "[defaults]\nembedding_model = \"bge-m3\"\n[kb.notes]\npath = \"/tmp/n\"\n",
        )
        .unwrap();
        let err = remove_model(Some(&cfg_path), "bge-m3", false).unwrap_err();
        assert!(err.to_string().contains("notes"), "{err}");
    }

    #[test]
    fn in_place_uses_daemon_name_not_kb_name_for_paths() {
        // Regression test for deep-review C2: the in-place lance clear
        // used `KbPaths::new(target_kb.as_str())` (kb name as daemon
        // name) instead of `cfg.daemon.name`. With the fix, both kbs
        // configured against one daemon resolve to the same state
        // root, and `kb_lance(kb)` puts them in sibling subdirs.
        let paths = KbPaths::rooted_at(std::path::Path::new("/tmp/kb-test"), "myhost");
        let kb_a = KbName::new("notes").unwrap();
        let kb_b = KbName::new("research").unwrap();
        let lance_a = paths.kb_lance(&kb_a);
        let lance_b = paths.kb_lance(&kb_b);
        // Both kbs share the daemon-name parent dir; only the kb-name
        // suffix differs. Pre-C2 the kb name took the daemon-name slot
        // and the paths landed under unrelated roots.
        let parent_a = lance_a.parent().and_then(|p| p.parent()).unwrap();
        let parent_b = lance_b.parent().and_then(|p| p.parent()).unwrap();
        assert_eq!(
            parent_a, parent_b,
            "both kbs in the same daemon must share a state root"
        );
        assert!(
            parent_a.to_string_lossy().contains("myhost"),
            "state root should include the daemon name, got {parent_a:?}"
        );
    }
}

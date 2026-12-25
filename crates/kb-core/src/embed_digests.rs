//! Which model files kb accepts: the committed table `model-digests.toml` and
//! the comparison with what a download left on disk.
//!
//! A model file is input for native ONNX Runtime code, and the image ships the
//! files it downloaded. Without a committed sha256, whoever controls the
//! upstream repository decides what both get.
//!
//! No ONNX and no network here, so every build of kb-core has it: `kb model
//! download` tells the user whether a model can be verified at all.
//! `embed::Embedder` and `embed::Reranker` call [`verify`] before they load.

use crate::{Error, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The committed table. `scripts/ci/model-digests.py` prints its entries and
/// checks its shape.
const TABLE: &str = include_str!("../model-digests.toml");

/// Written beside a model's snapshots once its files matched. Hashing 1.3 GB
/// at every start of the daemon would cost seconds for files that did not
/// change; the check guards the download, not the local disk.
const RECEIPT: &str = "kb-verified";

/// One model of the table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedModel {
    /// User-facing name, as in `embed::SUPPORTED_MODELS`.
    pub name: String,
    /// Hugging Face repository the files come from.
    pub repo: String,
    /// Commit of that repository a new download takes.
    pub revision: String,
    /// Path inside the repository -> lowercase hex sha256.
    pub files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(default)]
    model: Vec<PinnedModel>,
}

fn parse(text: &str) -> std::result::Result<Vec<PinnedModel>, toml::de::Error> {
    toml::from_str::<Table>(text).map(|table| table.model)
}

/// The table's entry for `name`; `None` means nobody committed its digests.
pub fn pinned(name: &str) -> Option<&'static PinnedModel> {
    // Compiled in and parsed by a unit test. Never "no entry" on an error: that
    // would read as "this model is just not pinned yet".
    static PARSED: LazyLock<Vec<PinnedModel>> =
        LazyLock::new(|| parse(TABLE).expect("model-digests.toml is valid"));
    PARSED.iter().find(|model| model.name == name)
}

/// What to tell the user about a model that has no entry.
pub fn unverified_note(name: &str) -> String {
    format!(
        "{name} is NOT verified: this build of kb has no sha256 for its files, \
         so a changed file at the download source would go unnoticed"
    )
}

/// Compare `files` (path inside the repository, path on disk) with the table.
/// `folder` is the model's directory in the cache. An error means: load
/// nothing.
pub fn verify(model: &PinnedModel, folder: &Path, files: &[(&str, PathBuf)]) -> Result<()> {
    let receipt = receipt(model, folder, files)?;
    let receipt_path = folder.join(RECEIPT);
    if std::fs::read_to_string(&receipt_path).is_ok_and(|old| old == receipt) {
        return Ok(());
    }
    for (name, path) in files {
        let want = committed(model, name)?;
        let got = sha256_file(path)?;
        if got != want {
            return Err(refusal(
                model,
                folder,
                &format!("{name} has sha256 {got}, but {want} is committed"),
            ));
        }
    }
    tracing::info!(model = %model.name, "model files match their committed sha256");
    if let Err(e) = std::fs::write(&receipt_path, receipt) {
        // The files are good. Only the next start hashes them again.
        tracing::debug!(path = %receipt_path.display(), error = %e, "verification not recorded");
    }
    Ok(())
}

/// Names everything the last comparison depended on: a new table entry,
/// another snapshot or a changed size makes the next start compare again.
fn receipt(model: &PinnedModel, folder: &Path, files: &[(&str, PathBuf)]) -> Result<String> {
    let mut out = String::new();
    for (name, path) in files {
        let want = committed(model, name)?;
        let len = std::fs::metadata(path)
            .map_err(|e| refusal(model, folder, &format!("{name} cannot be read ({e})")))?
            .len();
        let place = path.strip_prefix(folder).unwrap_or(path);
        let _ = writeln!(out, "{want} {len} {}", place.display());
    }
    Ok(out)
}

fn committed<'a>(model: &'a PinnedModel, file: &str) -> Result<&'a str> {
    model.files.get(file).map(String::as_str).ok_or_else(|| {
        Error::Storage(format!(
            "refusing to load {}: the committed table has no sha256 for its file {file}. \
             This build of kb is incomplete, please report it",
            model.name
        ))
    })
}

fn refusal(model: &PinnedModel, folder: &Path, what: &str) -> Error {
    Error::Storage(format!(
        "refusing to load {}: {what}. Delete {} and try again: kb then downloads \
         revision {} of {}. If the refusal comes back, do not use this model and report it",
        model.name,
        folder.display(),
        model.revision,
        model.repo,
    ))
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL_FILE: &str = "onnx/model.onnx";

    fn digest(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    /// A made-up model folder with one file, and the entry that matches it.
    fn made_up(folder: &Path, content: &[u8]) -> (PinnedModel, Vec<(&'static str, PathBuf)>) {
        let path = folder.join("snapshots/abc").join(MODEL_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        let model = PinnedModel {
            name: "made-up".into(),
            repo: "nobody/made-up".into(),
            revision: "0123456789abcdef0123456789abcdef01234567".into(),
            files: BTreeMap::from([(MODEL_FILE.to_string(), digest(content))]),
        };
        (model, vec![(MODEL_FILE, path)])
    }

    #[test]
    fn matching_files_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let (model, files) = made_up(dir.path(), b"weights");
        verify(&model, dir.path(), &files).unwrap();
    }

    #[test]
    fn a_changed_file_is_refused_on_every_start_and_the_message_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let (model, files) = made_up(dir.path(), b"weights");
        std::fs::write(&files[0].1, b"WEIGHTS").unwrap();
        for _ in 0..2 {
            let err = verify(&model, dir.path(), &files).unwrap_err().to_string();
            for part in [
                MODEL_FILE,
                &digest(b"WEIGHTS"),
                &digest(b"weights"),
                &model.revision,
                &format!("Delete {}", dir.path().display()),
            ] {
                assert!(err.contains(part), "{part:?} is not in: {err}");
            }
        }
    }

    #[test]
    fn a_missing_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (model, files) = made_up(dir.path(), b"weights");
        std::fs::remove_file(&files[0].1).unwrap();
        let err = verify(&model, dir.path(), &files).unwrap_err().to_string();
        assert!(err.contains("cannot be read"), "{err}");
    }

    #[test]
    fn a_file_the_table_does_not_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (model, mut files) = made_up(dir.path(), b"weights");
        let extra = dir.path().join("tokenizer.json");
        std::fs::write(&extra, b"{}").unwrap();
        files.push(("tokenizer.json", extra));
        let err = verify(&model, dir.path(), &files).unwrap_err().to_string();
        assert!(
            err.contains("no sha256 for its file tokenizer.json"),
            "{err}"
        );
    }

    /// The receipt spares the hashing, and only for what was hashed: another
    /// committed value or another size compares again.
    #[test]
    fn a_receipt_does_not_outlive_the_table_or_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut model, files) = made_up(dir.path(), b"weights");
        verify(&model, dir.path(), &files).unwrap();

        std::fs::write(&files[0].1, b"longer weights").unwrap();
        assert!(verify(&model, dir.path(), &files).is_err());

        std::fs::write(&files[0].1, b"weights").unwrap();
        verify(&model, dir.path(), &files).unwrap();
        model.files.insert(MODEL_FILE.into(), digest(b"other"));
        assert!(verify(&model, dir.path(), &files).is_err());
    }

    #[test]
    fn the_committed_table_parses_and_names_registered_models_once() {
        let mut seen = std::collections::HashSet::new();
        for model in parse(TABLE).unwrap() {
            assert!(
                crate::embed::model_info(&model.name).is_some()
                    || crate::embed::reranker_info(&model.name).is_some(),
                "{} is not a model kb knows",
                model.name
            );
            assert!(seen.insert(model.name.clone()), "{} twice", model.name);
        }
    }

    #[test]
    fn an_entry_with_a_misspelled_key_is_not_silently_ignored() {
        let good = "[[model]]\nname = \"m\"\nrepo = \"o/m\"\nrevision = \"r\"\n[model.files]\n\"a\" = \"b\"\n";
        assert_eq!(parse(good).unwrap().len(), 1);
        assert!(parse(&good.replace("[[model]]", "[[models]]")).is_err());
        assert!(parse(&good.replace("repo =", "repository =")).is_err());
    }
}

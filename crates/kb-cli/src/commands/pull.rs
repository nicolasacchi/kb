//! `kb pull --from URL --kb NAME --into DIR` — one-shot fetch of every
//! artifact in a remote kb that's missing from a local folder, written
//! as `<id>.html` for the local daemon's watcher to ingest. With `--update`
//! it also fetches the ones that are there and rewrites those that differ.
//!
//! Built for pulling from a kb behind Authelia (e.g. kb.example.com). When
//! `--oidc-token-url` + `--oidc-client-id` are supplied (and the
//! `KB_OIDC_CLIENT_SECRET` env var is set), pull first exchanges the
//! `client_credentials` grant for an Authelia access token and presents
//! it as the bearer. Authelia's forward-auth validates that token; the
//! kb daemon upstream sees the bearer Traefik injects for it
//! (`kb-inject-bearer`), so no kb-server change is needed.
//!
//! Without the OIDC flags, pull falls back to the local kb bearer token
//! (`~/.config/kb/token`) — the same auth path every other CLI verb
//! uses against an auth-on daemon.

use crate::commands::fleet::{check_ids, fetch_artifact_bytes, fetch_docs};
use crate::http::{client_with_timeout_and_bearer, encode_path_segment, fetch_oauth_token};
use anyhow::{Context, Result};
use std::path::Path;

/// Env var holding the OIDC client secret. Kept out of argv so it can be
/// supplied via the Proton Pass `pass-run.sh` wrapper without landing in
/// shell history or the process table.
const OIDC_SECRET_ENV: &str = "KB_OIDC_CLIENT_SECRET";

/// What a pull did with the artifacts of the remote kb.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    pulled: u32,
    /// Existing files, not looked at (no `--update`).
    not_compared: u32,
    updated: u32,
    unchanged: u32,
    failed: u32,
}

impl Counts {
    fn summary(&self, update: bool) -> String {
        let Counts {
            pulled,
            not_compared,
            updated,
            unchanged,
            failed,
        } = self;
        if update {
            return format!(
                "pulled {pulled}, updated {updated}, unchanged {unchanged}, failed {failed}"
            );
        }
        let hint = if *not_compared > 0 {
            " (not compared; --update refreshes them)"
        } else {
            ""
        };
        format!("pulled {pulled}, already there {not_compared}{hint}, failed {failed}")
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    from: &str,
    kb: &str,
    into: &Path,
    update: bool,
    oidc_token_url: Option<&str>,
    oidc_client_id: Option<&str>,
    scope: &str,
    fallback_bearer: Option<&str>,
) -> Result<()> {
    let counts = pull(
        from,
        kb,
        into,
        update,
        oidc_token_url,
        oidc_client_id,
        scope,
        fallback_bearer,
    )
    .await?;
    println!(
        "pull from {} kb={kb}: {} (into {})",
        from.trim_end_matches('/'),
        counts.summary(update),
        into.display()
    );
    if counts.failed > 0 {
        anyhow::bail!("{} artifact(s) failed to download", counts.failed);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn pull(
    from: &str,
    kb: &str,
    into: &Path,
    update: bool,
    oidc_token_url: Option<&str>,
    oidc_client_id: Option<&str>,
    scope: &str,
    fallback_bearer: Option<&str>,
) -> Result<Counts> {
    let base = from.trim_end_matches('/');

    // The OIDC token's audience must prefix-match the URLs we'll call,
    // so it's the kb origin itself — i.e. `--from`.
    let bearer =
        resolve_bearer(oidc_token_url, oidc_client_id, scope, base, fallback_bearer).await?;
    let client = client_with_timeout_and_bearer(30, bearer.as_deref())?;

    let docs_url = format!("{base}/api/kb/{}/docs?limit=10000", encode_path_segment(kb));
    let rows = fetch_docs(&client, &docs_url)
        .await
        .with_context(|| format!("list remote docs from {docs_url}"))?;
    // Before the target directory exists: one bad id refuses the whole pull.
    check_ids(&rows, base)?;

    std::fs::create_dir_all(into)
        .with_context(|| format!("create --into dir {}", into.display()))?;

    let mut counts = Counts::default();
    for row in &rows {
        // The id comes from the path, not from the content, so a file that is
        // there may be an older version. The listing has no content hash to
        // tell, and its mtime is from another clock than the local file's.
        let dest = into.join(format!("{}.html", row.id));
        let exists = dest.exists();
        if exists && !update {
            counts.not_compared += 1;
            continue;
        }
        let url = format!(
            "{base}/api/kb/{}/artifact/{}",
            encode_path_segment(kb),
            encode_path_segment(&row.id)
        );
        match fetch_artifact_bytes(&client, &url).await {
            Ok(bytes) => {
                if exists && std::fs::read(&dest).is_ok_and(|local| local == bytes) {
                    counts.unchanged += 1;
                    continue;
                }
                kb_core::fsx::write_atomic(&dest, &bytes)
                    .with_context(|| format!("write {} ({} bytes)", dest.display(), bytes.len()))?;
                if exists {
                    counts.updated += 1;
                } else {
                    counts.pulled += 1;
                }
            }
            Err(e) => {
                eprintln!("  fail {}: {e}", row.id);
                counts.failed += 1;
            }
        }
    }

    Ok(counts)
}

/// OIDC client_credentials when both `--oidc-*` flags are present, else
/// the local kb token. Supplying only one of the pair is a usage error.
async fn resolve_bearer(
    oidc_token_url: Option<&str>,
    oidc_client_id: Option<&str>,
    scope: &str,
    audience: &str,
    fallback_bearer: Option<&str>,
) -> Result<Option<String>> {
    match (oidc_token_url, oidc_client_id) {
        (Some(token_url), Some(client_id)) => {
            let secret = std::env::var(OIDC_SECRET_ENV).map_err(|_| {
                anyhow::anyhow!(
                    "OIDC client configured but {OIDC_SECRET_ENV} is unset — \
                     supply the client secret via the environment"
                )
            })?;
            let token = fetch_oauth_token(token_url, client_id, &secret, scope, audience)
                .await
                .context("fetch OIDC access token")?;
            Ok(Some(token))
        }
        (None, None) => Ok(fallback_bearer.map(str::to_string)),
        _ => anyhow::bail!("--oidc-token-url and --oidc-client-id must be supplied together"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_document_id_that_is_not_an_id_refuses_the_whole_pull() {
        for (body, bad) in [
            (r#"[{"id":"0123456789ab"},{"id":"../../x"}]"#, "../../x"),
            (r#"[{"id":"0123456789ab"},{"id":"/tmp/x"}]"#, "/tmp/x"),
            (r#"[{"id":"0123456789ab"},{"id":""}]"#, "\"\""),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let into = tmp.path().join("a/b/into");
            let (url, _rx) = crate::http::tests::recording_stub(body);
            let err = run(&url, "notes", &into, false, None, None, "", None)
                .await
                .unwrap_err()
                .to_string();
            assert!(err.contains(bad) && err.contains(&url), "{err}");
            assert_eq!(
                std::fs::read_dir(tmp.path()).unwrap().count(),
                0,
                "nothing may be written for {bad}"
            );
        }
    }

    #[tokio::test]
    async fn an_honest_list_is_pulled_under_its_ids() {
        let tmp = tempfile::tempdir().unwrap();
        // The stub answers every request with the list, so that is the file.
        let body = r#"[{"id":"0123456789ab"}]"#;
        let (url, _rx) = crate::http::tests::recording_stub(body);
        run(&url, "notes", tmp.path(), false, None, None, "", None)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("0123456789ab.html")).unwrap(),
            body
        );
    }

    #[tokio::test]
    async fn update_rewrites_only_what_changed() {
        // The stub answers every request with the list, so that is the remote
        // text of each document.
        let body = r#"[{"id":"0123456789ab"},{"id":"0123456789ac"},{"id":"0123456789ad"}]"#;
        let tmp = tempfile::tempdir().unwrap();
        let file = |id: &str| tmp.path().join(format!("{id}.html"));
        let (old, same, new) = ("0123456789ab", "0123456789ac", "0123456789ad");
        std::fs::write(file(old), "old text").unwrap();
        std::fs::write(file(same), body).unwrap();
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let handle = std::fs::File::options()
            .write(true)
            .open(file(same))
            .unwrap();
        handle.set_modified(long_ago).unwrap();
        let read = |id: &str| std::fs::read_to_string(file(id)).unwrap();
        let pull_from_stub = |update: bool| {
            let (url, rx) = crate::http::tests::recording_stub(body);
            let into = tmp.path().to_path_buf();
            async move {
                let counts = pull(&url, "notes", &into, update, None, None, "", None).await;
                drop(rx);
                counts.unwrap()
            }
        };

        let plain = pull_from_stub(false).await;
        assert_eq!((plain.pulled, plain.not_compared), (1, 2));
        assert_eq!(read(old), "old text");
        assert!(plain.summary(false).contains("not compared"));

        std::fs::remove_file(file(new)).unwrap();
        let update = pull_from_stub(true).await;
        let want = Counts {
            pulled: 1,
            updated: 1,
            unchanged: 1,
            ..Counts::default()
        };
        assert_eq!(update, want);
        assert_eq!(read(old), body);
        let mtime = std::fs::metadata(file(same)).unwrap().modified().unwrap();
        assert_eq!(mtime, long_ago, "an equal file is not written again");
    }
}

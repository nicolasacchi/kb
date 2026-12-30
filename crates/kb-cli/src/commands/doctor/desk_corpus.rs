//! `kb doctor --hooks` row `desk-corpus`: where `kb desk` puts a draft when no
//! `--kb` is given (`[server.capture] desk_kb`, from `GET /api/identity`).

use super::HookCheck;
use crate::http::SET_DESK_KB;

const ID: &str = "desk-corpus";

/// The `desk` block of `GET /api/identity`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(super) struct DeskLite {
    #[serde(default)]
    pub kb: Option<String>,
    /// `"reader"` / `"guest"`: the boundaries that may serve it.
    #[serde(default)]
    pub served_by: Vec<String>,
}

/// `desk`: `None` = the daemon did not answer, `Some(None)` = it is older than
/// the key. `loaded`: its corpora, when they could be read. `uploads`: the
/// upload corpus of the terminals.
pub(super) fn check(
    desk: Option<Option<&DeskLite>>,
    loaded: Option<&[String]>,
    uploads: Option<&str>,
) -> HookCheck {
    let desk =
        match desk {
            None => return HookCheck::skip(ID, "daemon unreachable: cannot read the desk corpus"),
            Some(None) => return HookCheck::skip(
                ID,
                "the daemon is too old for a desk corpus of its own; `kb desk` needs --kb with \
                 several corpora",
            ),
            Some(Some(desk)) => desk,
        };
    let Some(kb) = desk.kb.as_deref() else {
        return HookCheck::skip(
            ID,
            format!(
                "not set: with several corpora `kb desk` needs --kb. To set one, {SET_DESK_KB}"
            ),
        );
    };
    if loaded.is_some_and(|l| !l.iter().any(|k| k == kb)) {
        return HookCheck::warn(
            ID,
            format!("[server.capture] desk_kb names `{kb}`, which this daemon does not have"),
        )
        .with_fix("correct desk_kb in the kb.toml of the daemon and restart it");
    }
    if !desk.served_by.is_empty() {
        return HookCheck::warn(
            ID,
            format!(
                "drafts go to `{kb}`, and whoever has a {} link to `{kb}` can read them",
                desk.served_by.join(" or ")
            ),
        )
        .with_fix(
            "name another corpus in `[server.capture] desk_kb`, or take this one out of the \
             `corpora` of `[reader]` and `[guest]`, then restart the daemon",
        );
    }
    if uploads == Some(kb) {
        return HookCheck::warn(
            ID,
            format!(
                "drafts go to `{kb}`, which is also `[terminal.files] kb`: the Files tab of a \
                 terminal lists no draft from it"
            ),
        )
        .with_fix("name another corpus in `[server.capture] desk_kb` and restart the daemon");
    }
    HookCheck::pass(ID, format!("`kb desk` without --kb goes to `{kb}`"))
}

#[cfg(test)]
mod tests {
    use super::super::CheckStatus;
    use super::*;

    fn row(kb: Option<&str>, served_by: &[&str]) -> HookCheck {
        let desk = DeskLite {
            kb: kb.map(str::to_string),
            served_by: served_by.iter().map(|s| s.to_string()).collect(),
        };
        check(
            Some(Some(&desk)),
            Some(&["notes".to_string()]),
            Some("files"),
        )
    }

    #[test]
    fn a_desk_corpus_passes_only_when_it_is_there_and_private() {
        let c = row(Some("notes"), &[]);
        assert_eq!((c.id.as_str(), c.status), (ID, CheckStatus::Pass));

        let c = row(Some("nope"), &[]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("`nope`"), "{}", c.detail);

        let c = row(Some("notes"), &["reader", "guest"]);
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("reader or guest link"), "{}", c.detail);
        assert!(c.fix.is_some());

        let desk = DeskLite {
            kb: Some("files".into()),
            ..Default::default()
        };
        let c = check(Some(Some(&desk)), None, Some("files"));
        assert_eq!(c.status, CheckStatus::Warn);
        assert!(c.detail.contains("Files tab"), "{}", c.detail);
    }

    #[test]
    fn what_is_not_set_or_not_known_is_a_skip() {
        let c = row(None, &[]);
        assert_eq!(c.status, CheckStatus::Skip);
        assert!(c.detail.contains("desk_kb"), "{}", c.detail);
        assert_eq!(check(None, None, None).status, CheckStatus::Skip);
        let old = check(Some(None), None, None);
        assert_eq!(old.status, CheckStatus::Skip);
        assert!(!old.detail.contains("desk_kb"), "{}", old.detail);
    }
}

//! kbt2 DISPSLASH: the ONE pure place that says what a delegated slash
//! command may do to its target.
//!
//! A text whose very first character is `/` is pasted ALONE (no marker line)
//! so the harness reads it as a command. Some built-in commands open an
//! interactive panel that swallows every later keystroke until a human
//! presses Esc, so a paste into it is lost without a trace. The daemon cannot
//! see a panel, so it sorts the first token into three closed classes:
//!
//! - `Free`: acts or becomes a prompt without a panel. Normal consent rules
//!   for the bare command. With words after the name ([`has_arguments`]) an
//!   agent's delivery waits for the operator ([`agent_needs_ok`]): a slash
//!   text carries no marker line, so the target cannot tell who wrote them.
//! - `Panel`: a built-in known to open a panel. Refused `slash-panel`, for
//!   every caller (the operator included): nothing is pasted, nothing held.
//! - `Unknown`: anything else. An agent's send waits for the operator even
//!   on its own chain, with a fixed warning on the card; the operator's own
//!   send delivers with no second tap.
//!
//! Panel is checked FIRST and wins over the terminal command catalogue: the
//! shipped claude catalogue lists `/cost`, `/model`, `/config` and the like,
//! which are exactly the panel openers. A catalogue entry counts as Free only
//! when the operator authored it (overlay) or it is a shipped `kb` group
//! item (omp skills); shipped `slash` defaults never count, because their
//! effect is unverified.
//!
//! Verification of the Panel names (Claude Code docs through Context7, and
//! the operator's own observation for `/cost`): `/config` `/mcp` `/plugin`
//! `/ide` `/permissions` `/sandbox` `/resume` `/help` `/model` `/export`
//! `/tasks` `/bashes` are documented as opening a panel, dialog or picker;
//! `/cost` was observed opening one. Every other name (`/status`, `/agents`,
//! `/memory`, `/doctor`, `/hooks`, `/theme`, `/rewind`, `/add-dir`, ...) is
//! deliberately Unknown until someone verifies it.

use std::collections::{BTreeMap, BTreeSet};

use crate::terminal::command_store::{EffOrigin, MergedGroup};

/// The class of a delivery's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashClass {
    /// Not a slash command (first character is not `/`).
    NotSlash,
    /// Acts or becomes a prompt without a panel.
    Free,
    /// Opens a panel that only Esc closes: refused.
    Panel,
    /// Not known to kb: waits for the operator.
    Unknown,
}

/// Claude built-ins that need no panel (verified by the operator's ruling).
const CLAUDE_FREE: &[&str] = &["compact", "clear"];
/// Claude built-ins known to open a panel (see the module doc).
const CLAUDE_PANEL: &[&str] = &[
    "cost",
    "config",
    "model",
    "help",
    "resume",
    "permissions",
    "mcp",
    "plugin",
    "ide",
    "export",
    "tasks",
    "bashes",
    "sandbox",
];
/// omp: no built-in is verified either way.
const OMP_FREE: &[&str] = &[];
const OMP_PANEL: &[&str] = &[];

fn builtin(harness: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match harness {
        "claude" => (CLAUDE_FREE, CLAUDE_PANEL),
        "omp" => (OMP_FREE, OMP_PANEL),
        // A target whose harness the registry could not name: nothing is
        // Free (no verified harness), but the claude panel names are still
        // refused, so a missing harness never lets a panel opener through.
        "" => (&[], CLAUDE_PANEL),
        _ => (&[], &[]),
    }
}

/// The slash names the catalogue makes Free, per harness. Built once per
/// request; holds no text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCatalogue {
    free: BTreeMap<String, BTreeSet<String>>,
}

/// `/name` (nothing else, no whitespace) -> `name`, lowercased.
fn single_name(text: &str) -> Option<String> {
    let rest = text.strip_prefix('/')?;
    name_ok(rest).then(|| rest.to_ascii_lowercase())
}

fn name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl SlashCatalogue {
    /// No catalogue entries.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Build from the merged catalogue: `command` items in `paste` mode whose
    /// text is one `/name`, from the overlay or a shipped `kb` group.
    pub(crate) fn from_merged(merged: &BTreeMap<String, Vec<MergedGroup>>) -> Self {
        let mut free: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (harness, groups) in merged {
            for g in groups {
                for (item, origin) in &g.items {
                    if item.kind != "command" || item.mode.as_deref() != Some("paste") {
                        continue;
                    }
                    let counts = *origin == EffOrigin::Overlay
                        || (g.id == "kb" && *origin == EffOrigin::Default);
                    if !counts {
                        continue;
                    }
                    if let Some(name) = item.text.as_deref().and_then(single_name) {
                        free.entry(harness.clone()).or_default().insert(name);
                    }
                }
            }
        }
        Self { free }
    }

    /// Read the live catalogue. Any load error gives an empty one: a broken
    /// catalogue file never refuses a delivery. BLOCKING (file read).
    pub fn load_blocking(paths: &kb_core::paths::KbPaths) -> Self {
        match crate::terminal::command_store::merged_catalogue(paths) {
            Ok(m) => Self::from_merged(&m),
            Err(_) => Self::empty(),
        }
    }

    /// [`load_blocking`](Self::load_blocking) on the blocking pool.
    pub async fn load(paths: std::sync::Arc<kb_core::paths::KbPaths>) -> Self {
        tokio::task::spawn_blocking(move || Self::load_blocking(&paths))
            .await
            .unwrap_or_default()
    }

    /// Test seam: a catalogue that makes `names` Free for `harness`.
    pub fn with_free(harness: &str, names: &[&str]) -> Self {
        let mut free = BTreeMap::new();
        free.insert(
            harness.to_string(),
            names.iter().map(|n| n.to_string()).collect(),
        );
        Self { free }
    }

    fn is_free(&self, harness: &str, name: &str) -> bool {
        self.free.get(harness).is_some_and(|s| s.contains(name))
    }
}

/// The first token of a slash text (`/name`, lowercased, without the slash),
/// or `None` when the text is not a slash command.
pub fn first_name(text: &str) -> Option<String> {
    let rest = text.strip_prefix('/')?;
    let tok = rest.split_whitespace().next().unwrap_or("");
    // `split_whitespace` skips a leading space ("/ x"): the name must start
    // right after the slash.
    if rest.starts_with(char::is_whitespace) {
        return Some(String::new());
    }
    Some(tok.to_lowercase())
}

/// True when `text` is a slash command followed by words: the only slash text
/// that carries free text into the target.
pub fn has_arguments(text: &str) -> bool {
    text.strip_prefix('/')
        .is_some_and(|rest| rest.split_whitespace().nth(1).is_some())
}

/// Whether an AGENT's delivery of `text`, already sorted into `class`, waits
/// for the operator whatever the chain rules say. Never asked about the
/// operator's own gesture; a Panel text is refused before this matters.
pub fn agent_needs_ok(class: SlashClass, text: &str) -> bool {
    match class {
        SlashClass::Unknown => true,
        SlashClass::Free => has_arguments(text),
        SlashClass::NotSlash | SlashClass::Panel => false,
    }
}

/// Classify `text` for a target running `harness`. Pure; arguments never
/// change the class ([`agent_needs_ok`] is where they matter).
pub fn classify(harness: &str, text: &str, cat: &SlashCatalogue) -> SlashClass {
    let Some(name) = first_name(text) else {
        return SlashClass::NotSlash;
    };
    if !name_ok(&name) {
        return SlashClass::Unknown;
    }
    let (free, panel) = builtin(harness);
    if panel.contains(&name.as_str()) {
        return SlashClass::Panel;
    }
    if free.contains(&name.as_str()) || cat.is_free(harness, &name) {
        return SlashClass::Free;
    }
    SlashClass::Unknown
}

/// The refusal detail of a Panel text.
pub fn panel_detail(act_id: &str, text: &str) -> String {
    let name = first_name(text).unwrap_or_default();
    format!(
        "{act_id} refused: slash-panel; /{name} opens a panel in the terminal that only Esc \
         closes, so it is not pasted"
    )
}

/// The card paragraph of a pending Unknown slash command.
pub const NOTE_SLASH_UNKNOWN: &str =
    "This command is not known to kb and may open a panel that only Esc closes.";
/// The card paragraph of a pending Free slash command that carries words.
pub const NOTE_SLASH_WORDS: &str =
    "The words after this command reach the session with no line that names their sender.";

#[cfg(test)]
mod tests {
    use super::*;

    fn c() -> SlashCatalogue {
        SlashCatalogue::empty()
    }

    #[test]
    fn golden_table_per_harness() {
        use SlashClass::*;
        let rows: &[(&str, &str, SlashClass)] = &[
            ("claude", "hello", NotSlash),
            ("claude", " /compact", NotSlash),
            ("claude", "", NotSlash),
            ("claude", "/compact", Free),
            ("claude", "/clear", Free),
            ("claude", "/COMPACT keep the plan", Free),
            ("claude", "/compact\tx", Free),
            ("claude", "/cost", Panel),
            ("claude", "/Cost now", Panel),
            ("claude", "/model sonnet", Panel),
            ("claude", "/config", Panel),
            ("claude", "/help", Panel),
            ("claude", "/resume", Panel),
            ("claude", "/permissions", Panel),
            ("claude", "/mcp", Panel),
            ("claude", "/plugin install x", Panel),
            ("claude", "/ide", Panel),
            ("claude", "/export", Panel),
            ("claude", "/tasks", Panel),
            ("claude", "/bashes", Panel),
            ("claude", "/sandbox", Panel),
            ("claude", "/review", Unknown),
            ("claude", "/init", Unknown),
            ("claude", "/context", Unknown),
            ("claude", "/status", Unknown),
            ("claude", "/rewind", Unknown),
            ("claude", "/a:b", Unknown),
            ("claude", "//x", Unknown),
            ("claude", "/", Unknown),
            ("claude", "/ compact", Unknown),
            ("claude", "/usr/bin/x", Unknown),
            ("omp", "/compact", Unknown),
            ("omp", "/model", Unknown),
            ("omp", "/tree", Unknown),
            ("omp", "hi", NotSlash),
            ("", "/compact", Unknown),
            ("", "/cost", Panel),
            ("", "/Sandbox on", Panel),
            ("", "/review", Unknown),
            ("bogus", "/clear", Unknown),
        ];
        for (h, t, want) in rows {
            assert_eq!(classify(h, t, &c()), *want, "{h} {t:?}");
        }
    }

    #[test]
    fn a_free_command_with_words_needs_the_operator_and_a_bare_one_does_not() {
        let ask = |h: &str, t: &str, cat: &SlashCatalogue| agent_needs_ok(classify(h, t, cat), t);
        for bare in ["/compact", "/clear", "/COMPACT", "/compact  "] {
            assert!(!ask("claude", bare, &c()), "{bare:?}");
        }
        for words in ["/compact keep the plan", "/compact\tx", "/clear now"] {
            assert_eq!(classify("claude", words, &c()), SlashClass::Free);
            assert!(ask("claude", words, &c()), "{words:?}");
        }
        // The operator's own catalogue commands follow the same rule.
        let cat = SlashCatalogue::with_free("omp", &["kb-slate"]);
        assert!(!ask("omp", "/kb-slate", &cat));
        assert!(ask("omp", "/kb-slate take it", &cat));
        // Unknown always asks; a plain text and a panel opener never reach it.
        assert!(ask("claude", "/review", &c()));
        assert!(!ask("claude", "plain words here", &c()));
        assert!(!ask("claude", "/cost now", &c()));
    }

    #[test]
    fn catalogue_free_applies_per_harness_and_panel_beats_it() {
        let cat = SlashCatalogue::with_free("omp", &["kb-slate", "model"]);
        assert_eq!(classify("omp", "/kb-slate x", &cat), SlashClass::Free);
        assert_eq!(classify("claude", "/kb-slate", &cat), SlashClass::Unknown);
        let cl = SlashCatalogue::with_free("claude", &["cost", "myskill"]);
        assert_eq!(classify("claude", "/myskill", &cl), SlashClass::Free);
        assert_eq!(classify("claude", "/cost", &cl), SlashClass::Panel);
    }

    #[test]
    fn only_overlay_and_kb_group_items_enter_the_catalogue() {
        use crate::terminal::command_store::{merge, OvGroup, OvHarness, OvItem, OverlayPut};
        let item = |id: &str, text: &str| OvItem {
            id: id.into(),
            kind: "command".into(),
            label: id.into(),
            description: None,
            text: Some(text.into()),
            mode: Some("paste".into()),
            args: None,
            keys: None,
            unverified: None,
            verified: None,
        };
        let mut overlay = OverlayPut::default();
        overlay.harnesses.insert(
            "claude".into(),
            OvHarness {
                groups: vec![OvGroup {
                    id: "mine".into(),
                    label: "Mine".into(),
                    items: vec![item("mine-x", "/mine"), item("mine-args", "/mine a b")],
                }],
            },
        );
        let mut defaults = BTreeMap::new();
        defaults.insert(
            "claude".to_string(),
            OvHarness {
                groups: vec![OvGroup {
                    id: "slash".into(),
                    label: "Slash".into(),
                    items: vec![item("review", "/review")],
                }],
            },
        );
        defaults.insert(
            "omp".to_string(),
            OvHarness {
                groups: vec![OvGroup {
                    id: "kb".into(),
                    label: "kb".into(),
                    items: vec![item("kb-desk", "/kb-desk")],
                }],
            },
        );
        let cat = SlashCatalogue::from_merged(&merge(&defaults, &overlay));
        assert_eq!(classify("claude", "/mine", &cat), SlashClass::Free);
        // Shipped slash defaults never count; an item with arguments in its
        // text is not a bare name.
        assert_eq!(classify("claude", "/review", &cat), SlashClass::Unknown);
        assert_eq!(classify("omp", "/kb-desk", &cat), SlashClass::Free);
    }

    #[test]
    fn the_refusal_text_names_the_command() {
        let d = panel_detail("d-4", "/Cost now");
        assert!(d.starts_with("d-4 refused: slash-panel; /cost opens a panel"));
    }
}

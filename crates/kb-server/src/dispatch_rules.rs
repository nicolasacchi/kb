//! kbt2 DISP43 (sessctl unit U4.3) -- standing permission rules: the pure
//! half.
//!
//! A rule is an operator-created ledger record `{scope, tool, arg_field,
//! match, effect, pattern, expires_at, note}`. This module owns the grammar,
//! the derivation of the ACTIVE set from ledger rows, and the matcher. It does
//! no I/O and reads no clock: `now` is always passed in.
//!
//! Scope. A permission request's sender and its target are the same session,
//! so a rule carries ONE scope (`session`, `harness` or `project`; a project
//! is the working directory's basename), not a sender scope and a target
//! scope.
//!
//! Matching is on the RAW argument held in memory (the Bash `command`, the
//! `file_path` of a file tool), never on the scrubbed text the ledger keeps.
//! `complete` is false when the request's argument was cut or dropped by the
//! caps, when a file tool's input names more than one place to act on, or
//! when the tool has no direct field: no rule ever matches then.
//!
//! - `exact`: the whole raw argument equals the pattern byte for byte.
//! - `prefix` on a Bash `command`: the argument starts with the pattern, the
//!   next character is the end or a space/tab (a token boundary: `npm testx`
//!   never matches `npm test`), and the REMAINDER holds none of
//!   `; & | ` backtick `$ ( ) < >`, a newline or a carriage return. A prefix
//!   pattern that itself holds one of those is malformed (never matches).
//! - `prefix` on a `file_path`: both sides are absolute, lexically normalised
//!   (`//` collapsed, `.` dropped) and compared by path component; a `..` in
//!   the argument or the pattern never matches; the root alone is not a
//!   usable pattern. Symlinks are not resolved: the match is lexical.
//! - Whitespace (DISPCLEAN): for a Bash `command`, runs of spaces and tabs
//!   are collapsed to one space in BOTH the argument and the pattern before
//!   `exact` and `prefix` matching, for deny and allow alike (a newline or a
//!   carriage return is never collapsed and stays forbidden). That is the
//!   whole of the normalisation: a quoted (`'rm' -rf x`), an env-prefixed
//!   (`FOO=1 rm -rf x`), a path (`/bin/rm`) or an aliased variant of a
//!   command is a different string and is NOT matched. A deny rule is a
//!   convenience for the operator, never a guard: it must not be read as
//!   "this command cannot run".
//! - Invisible characters (the table of `kb_core::invisible`: zero-width,
//!   bidirectional overrides and the like): no allow rule matches an argument
//!   that holds one, because it does not read as what it does. A deny rule
//!   still does.
//! - Glob is NOT built in v1.
//!
//! Order: any matching `deny` wins over any matching `allow`; among equals
//! the oldest rule (lowest ledger seq) is the one named. An expired
//! (`now >= expires_at`), revoked or malformed rule never matches.
//!
//! Ledger shape (no new kind): create = `Kind::Rule`, `from` the operator,
//! `consent: free`, `reason: "rule-create"`, `body` = the canonical JSON of
//! [`RuleDef`]; revoke = `Kind::Rule`, `of` = the create row's id,
//! `reason: "rule-revoke"`. The rule id IS the create row's id (`d-N`). The
//! active set is derived from the rows and `now` on every read; nothing is
//! stored as state.

use kb_core::dispatch::{FromKind, Kind, Row, Strength};
use serde::{Deserialize, Serialize};

/// `reason` of a create row.
pub const CREATE_REASON: &str = "rule-create";
/// `reason` of a revoke row.
pub const REVOKE_REASON: &str = "rule-revoke";
/// `reason` of the approve/deny row a rule makes.
pub const DECISION_REASON: &str = "rule";
/// Active rules the daemon will hold at once.
pub const ACTIVE_CAP: usize = 50;
/// Longest pattern, in bytes.
pub const PATTERN_MAX: usize = 1000;
/// Longest note, in characters.
pub const NOTE_MAX: usize = 200;
/// The tools a rule may name (each has exactly one argument field).
pub const RULE_TOOLS: [&str; 6] = ["Bash", "Write", "Edit", "Read", "MultiEdit", "NotebookEdit"];

/// Characters a Bash prefix remainder (and a Bash prefix pattern) may not hold.
const BASH_FORBIDDEN: [char; 11] = [';', '&', '|', '`', '$', '(', ')', '<', '>', '\n', '\r'];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    Session,
    Harness,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub kind: ScopeKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgField {
    Command,
    FilePath,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Exact,
    Prefix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Deny,
}

/// One rule's definition, as stored in the create row's body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleDef {
    pub scope: Scope,
    pub tool: String,
    pub arg_field: ArgField,
    #[serde(rename = "match")]
    pub match_kind: MatchKind,
    pub effect: Effect,
    pub pattern: String,
    pub expires_at: i64,
    #[serde(default)]
    pub note: String,
}

/// The argument field a tool's rules may name, or `None` for a tool no rule
/// may name.
pub fn field_for_tool(tool: &str) -> Option<ArgField> {
    match tool {
        "Bash" => Some(ArgField::Command),
        "Write" | "Edit" | "Read" | "MultiEdit" | "NotebookEdit" => Some(ArgField::FilePath),
        _ => None,
    }
}

/// True when `path` is absolute and holds no `..` component.
fn path_components(path: &str) -> Option<Vec<&str>> {
    if !path.starts_with('/') {
        return None;
    }
    let mut out = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

impl RuleDef {
    /// Parse the stored body; any shape or enum this binary does not know is
    /// `None` (a malformed rule is never listed and never matches).
    pub fn from_json(text: &str) -> Option<RuleDef> {
        serde_json::from_str(text).ok()
    }

    /// The canonical JSON stored in the create row.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Whether the definition can ever match: non-empty tool, pattern and
    /// scope value, an argument field the tool actually has, and a prefix
    /// pattern that is itself safe.
    pub fn well_formed(&self) -> bool {
        if self.tool.is_empty() || self.pattern.is_empty() || self.scope.value.is_empty() {
            return false;
        }
        if field_for_tool(&self.tool) != Some(self.arg_field) {
            return false;
        }
        if self.match_kind == MatchKind::Prefix {
            return match self.arg_field {
                ArgField::Command => !self.pattern.contains(BASH_FORBIDDEN),
                ArgField::FilePath => path_components(&self.pattern).is_some_and(|c| !c.is_empty()),
            };
        }
        true
    }
}

/// A rule as derived from the ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRecord {
    /// The create row's id (`d-N`).
    pub id: String,
    pub seq: u64,
    pub def: RuleDef,
    pub created_at: i64,
    pub created_by: String,
    /// When a revoke row landed, if one did.
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleState {
    Active,
    Expired,
    Revoked,
}

impl RuleState {
    pub fn as_wire(self) -> &'static str {
        match self {
            RuleState::Active => "active",
            RuleState::Expired => "expired",
            RuleState::Revoked => "revoked",
        }
    }
}

impl RuleRecord {
    pub fn state(&self, now: i64) -> RuleState {
        if self.revoked_at.is_some() {
            RuleState::Revoked
        } else if now >= self.def.expires_at {
            RuleState::Expired
        } else {
            RuleState::Active
        }
    }
}

fn is_rule_create(r: &Row) -> bool {
    r.kind == Kind::Rule
        && r.of.is_none()
        && r.reason.as_deref() == Some(CREATE_REASON)
        && r.from.kind == FromKind::Operator
        && r.from.strength == Strength::Operator
}

fn is_rule_revoke(r: &Row) -> bool {
    r.kind == Kind::Rule
        && r.of.is_some()
        && r.reason.as_deref() == Some(REVOKE_REASON)
        && r.from.kind == FromKind::Operator
        && r.from.strength == Strength::Operator
}

/// Every rule the ledger holds (any state), oldest first. Only an operator
/// row written with the operator's own strength creates or revokes one; a
/// create row whose body this binary cannot parse is skipped.
pub fn records_from_rows(rows: &[Row]) -> Vec<RuleRecord> {
    let mut out: Vec<RuleRecord> = rows
        .iter()
        .filter(|r| is_rule_create(r))
        .filter_map(|r| {
            let def = RuleDef::from_json(&r.body.as_ref()?.scrubbed)?;
            Some(RuleRecord {
                id: r.id.clone(),
                seq: r.seq,
                def,
                created_at: r.at,
                created_by: r.from.id.clone(),
                revoked_at: None,
            })
        })
        .collect();
    out.sort_by_key(|r| r.seq);
    for rv in rows.iter().filter(|r| is_rule_revoke(r)) {
        let of = rv.of.as_deref().unwrap_or_default();
        if let Some(rec) = out.iter_mut().find(|c| c.id == of && c.seq < rv.seq) {
            rec.revoked_at = Some(rec.revoked_at.map_or(rv.at, |t| t.min(rv.at)));
        }
    }
    out
}

/// How many decision rows (approve or deny) a rule has made.
pub fn use_count(rows: &[Row], rule_id: &str) -> usize {
    rows.iter()
        .filter(|r| {
            // The decision rows a rule makes (an approve or a deny) are the only
            // rows that carry its id besides its own.
            r.kind != Kind::Rule
                && r.reason.as_deref() == Some(DECISION_REASON)
                && r.rule_id.as_deref() == Some(rule_id)
        })
        .count()
}

/// Who is asking: the session, its harness and its working directory's
/// basename (empty when unknown: a project rule then never matches).
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub session: &'a str,
    pub harness: &'a str,
    pub project: &'a str,
}

/// The raw argument of a request. `complete` is false when it was cut or
/// dropped by the caps, when it is not the only place the call names, or
/// when the tool has no direct field.
#[derive(Debug, Clone, Copy)]
pub struct ArgInput<'a> {
    pub raw: &'a str,
    pub complete: bool,
    /// DISPFIX3: a Bash call that asks to run OUTSIDE the sandbox
    /// (`dangerouslyDisableSandbox: true`). No allow rule answers it; a deny
    /// rule still does. `run_in_background` is deliberately NOT carried: the
    /// rule answers the same command either way.
    pub sandbox_off: bool,
}

/// Collapse every run of spaces and tabs to one space (DISPCLEAN). A newline
/// or carriage return is left alone.
fn squash_blanks(s: &str) -> std::borrow::Cow<'_, str> {
    let needs = s.contains('\t') || s.contains("  ");
    if !needs {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut prev_blank = false;
    for c in s.chars() {
        let blank = c == ' ' || c == '\t';
        if blank {
            if !prev_blank {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
        prev_blank = blank;
    }
    std::borrow::Cow::Owned(out)
}

fn bash_prefix(arg: &str, pat: &str) -> bool {
    let Some(rest) = arg.strip_prefix(pat) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let boundary = pat.ends_with([' ', '\t']) || rest.starts_with([' ', '\t']);
    boundary && !rest.contains(BASH_FORBIDDEN)
}

fn path_prefix(arg: &str, pat: &str) -> bool {
    let (Some(a), Some(p)) = (path_components(arg), path_components(pat)) else {
        return false;
    };
    !p.is_empty() && a.len() >= p.len() && a[..p.len()] == p[..]
}

/// Whether `rec` answers a request of `tool` with `arg` from `ctx` at `now`.
pub fn matches(rec: &RuleRecord, ctx: &Ctx<'_>, tool: &str, arg: &ArgInput<'_>, now: i64) -> bool {
    let d = &rec.def;
    if !arg.complete || rec.state(now) != RuleState::Active || !d.well_formed() || d.tool != tool {
        return false;
    }
    let in_scope = match d.scope.kind {
        ScopeKind::Session => d.scope.value == ctx.session,
        ScopeKind::Harness => d.scope.value == ctx.harness,
        ScopeKind::Project => !ctx.project.is_empty() && d.scope.value == ctx.project,
    };
    if !in_scope {
        return false;
    }
    match (d.match_kind, d.arg_field) {
        (MatchKind::Exact, ArgField::Command) => {
            squash_blanks(arg.raw) == squash_blanks(&d.pattern)
        }
        (MatchKind::Exact, _) => arg.raw == d.pattern,
        (MatchKind::Prefix, ArgField::Command) => {
            bash_prefix(&squash_blanks(arg.raw), &squash_blanks(&d.pattern))
        }
        (MatchKind::Prefix, ArgField::FilePath) => path_prefix(arg.raw, &d.pattern),
    }
}

/// The rule that decides this request, if any: a matching deny first, then a
/// matching allow; the oldest of equals.
pub fn verdict<'a>(
    recs: &'a [RuleRecord],
    ctx: &Ctx<'_>,
    tool: &str,
    arg: &ArgInput<'_>,
    now: i64,
) -> Option<&'a RuleRecord> {
    let no_allow = arg.sandbox_off || arg.raw.chars().any(kb_core::invisible::is_format_char);
    [Effect::Deny, Effect::Allow].into_iter().find_map(|eff| {
        if eff == Effect::Allow && no_allow {
            return None;
        }
        recs.iter()
            .filter(|r| r.def.effect == eff && matches(r, ctx, tool, arg, now))
            .min_by_key(|r| r.seq)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const GOLDEN: &str = include_str!("../tests/fixtures/dispatch_rules.golden.json");

    fn records(case: &Value) -> Vec<RuleRecord> {
        case["rules"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let def = RuleDef::from_json(&r["def"].to_string())?;
                Some(RuleRecord {
                    id: r["name"].as_str().unwrap().to_string(),
                    seq: i as u64 + 1,
                    def,
                    created_at: 0,
                    created_by: "op".into(),
                    revoked_at: r["revoked_at"].as_i64(),
                })
            })
            .collect()
    }

    fn run(case: &Value, recs: &[RuleRecord]) -> Option<String> {
        let ctx = &case["ctx"];
        let ctx = Ctx {
            session: ctx["session"].as_str().unwrap(),
            harness: ctx["harness"].as_str().unwrap(),
            project: ctx["project"].as_str().unwrap(),
        };
        let arg = ArgInput {
            raw: case["raw"].as_str().unwrap(),
            complete: case["complete"].as_bool().unwrap(),
            sandbox_off: case["sandbox_off"].as_bool().unwrap_or(false),
        };
        verdict(
            recs,
            &ctx,
            case["tool"].as_str().unwrap(),
            &arg,
            case["now"].as_i64().unwrap(),
        )
        .map(|r| format!("{}:{:?}", r.id, r.def.effect).to_lowercase())
    }

    #[test]
    fn the_golden_match_table_holds() {
        let table: Value = serde_json::from_str(GOLDEN).unwrap();
        let cases = table["cases"].as_array().unwrap();
        assert!(
            cases.len() >= 60,
            "the table is the contract: {}",
            cases.len()
        );
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let recs = records(case);
            let want = case["expect"].as_str().map(str::to_string);
            assert_eq!(run(case, &recs), want, "case {name}");
            // Order never changes the answer.
            let mut rev = recs.clone();
            rev.reverse();
            let mut shuffled = rev.clone();
            if !shuffled.is_empty() {
                shuffled.rotate_left(1);
            }
            for variant in [&rev, &shuffled] {
                let got = run(case, variant);
                // `min_by_key(seq)` names the same rule whatever the slice order.
                assert_eq!(got, want, "case {name} (reordered)");
            }
        }
    }

    #[test]
    fn a_rule_this_binary_cannot_read_is_not_a_rule() {
        assert!(RuleDef::from_json("{}").is_none());
        assert!(RuleDef::from_json("not json").is_none());
        let bad_enum = r#"{"scope":{"kind":"session","value":"s"},"tool":"Bash","arg_field":"command","match":"glob","effect":"allow","pattern":"ls","expires_at":9}"#;
        assert!(RuleDef::from_json(bad_enum).is_none(), "glob is not built");
        let extra = r#"{"scope":{"kind":"session","value":"s"},"tool":"Bash","arg_field":"command","match":"exact","effect":"allow","pattern":"ls","expires_at":9,"x":1}"#;
        assert!(RuleDef::from_json(extra).is_none());
    }

    #[test]
    fn the_stored_json_round_trips_and_names_match_not_match_kind() {
        let d = RuleDef {
            scope: Scope {
                kind: ScopeKind::Project,
                value: "proj".into(),
            },
            tool: "Bash".into(),
            arg_field: ArgField::Command,
            match_kind: MatchKind::Prefix,
            effect: Effect::Deny,
            pattern: "rm ".into(),
            expires_at: 10,
            note: "no".into(),
        };
        let j = d.to_json();
        assert!(j.contains("\"match\":\"prefix\""), "{j}");
        assert_eq!(RuleDef::from_json(&j), Some(d));
    }

    fn bash_rec(id: &str, effect: Effect, match_kind: MatchKind, pattern: &str) -> RuleRecord {
        RuleRecord {
            id: id.into(),
            seq: 1,
            def: RuleDef {
                scope: Scope {
                    kind: ScopeKind::Session,
                    value: "s".into(),
                },
                tool: "Bash".into(),
                arg_field: ArgField::Command,
                match_kind,
                effect,
                pattern: pattern.into(),
                expires_at: 100_000,
                note: String::new(),
            },
            created_at: 0,
            created_by: "op".into(),
            revoked_at: None,
        }
    }

    #[test]
    fn no_allow_rule_answers_an_argument_with_an_invisible_character_and_a_deny_rule_does() {
        let ctx = Ctx {
            session: "s",
            harness: "claude",
            project: "",
        };
        let ask = |rec: &RuleRecord, raw: &str| {
            let arg = ArgInput {
                raw,
                complete: true,
                sandbox_off: false,
            };
            verdict(std::slice::from_ref(rec), &ctx, "Bash", &arg, 5).is_some()
        };
        let allow = bash_rec("d-1", Effect::Allow, MatchKind::Prefix, "npm test");
        let deny = bash_rec("d-2", Effect::Deny, MatchKind::Prefix, "npm test");
        assert!(ask(&allow, "npm test --silent"));
        for hidden in ['\u{202e}', '\u{200b}', '\u{2066}', '\u{feff}'] {
            let raw = format!("npm test {hidden}tnelis--");
            assert!(!ask(&allow, &raw), "{hidden:?}");
            assert!(ask(&deny, &raw), "{hidden:?}");
            // Not even a rule written with the character in it.
            let exact = bash_rec("d-3", Effect::Allow, MatchKind::Exact, &raw);
            assert!(!ask(&exact, &raw), "{hidden:?}");
        }
    }

    /// The operator's policy as the daemon folds it, before and after the
    /// ledger starts a new file.
    #[test]
    fn pause_hands_off_rules_and_a_stopped_chain_hold_across_a_ledger_rotation() {
        use crate::dispatch_delivery::PolicyView;
        use kb_core::dispatch::{
            stopped_sessions, Consent, DispatchLedger, NewRow, OutcomeState, Target,
        };
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "rules-unit");
        let l = DispatchLedger::open_with(&paths, 6_000).unwrap();
        let op = || actor(FromKind::Operator, Strength::Operator);
        let at = 1_000;
        let row = |kind: Kind, reason: Option<&str>| {
            let mut n = NewRow::new(at, kind, op());
            n.reason = reason.map(str::to_string);
            n.consent = Consent::Free;
            n
        };
        let to = |sid: &str| {
            Some(Target {
                session_id: Some(sid.into()),
                ..Target::default()
            })
        };
        l.append(row(Kind::Policy, Some("pause"))).unwrap();
        let mut n = row(Kind::Policy, Some("hands-off"));
        n.to = to("s-off");
        l.append(n).unwrap();
        let create = |effect: Effect, pattern: &str| {
            let json = bash_rec("", effect, MatchKind::Exact, pattern)
                .def
                .to_json();
            let mut n = row(Kind::Rule, Some(CREATE_REASON));
            n.body_raw = Some(&json);
            l.append(n).unwrap().id
        };
        let deny = create(Effect::Deny, "rm -rf build");
        let allow = create(Effect::Allow, "npm test");
        let revoked = create(Effect::Allow, "npm publish");
        let mut n = row(Kind::Rule, Some(REVOKE_REASON));
        n.of = Some(revoked);
        l.append(n).unwrap();
        let mut n = NewRow::new(at, Kind::Start, actor(FromKind::Session, Strength::Claimed));
        n.consent = Consent::Free;
        let start = l.append(n).unwrap().id;
        let mut n = row(Kind::Outcome, None);
        n.of = Some(start.clone());
        n.state = Some(OutcomeState::Delivered);
        n.to = to("s-child");
        l.append(n).unwrap();
        let mut n = row(Kind::Stop, None);
        n.of = Some(start);
        let last = l.append(n).unwrap().seq;

        let check = |when: &str| {
            let rows = l.read_rows().unwrap();
            let policy = PolicyView::from_rows(&rows);
            assert!(policy.paused(), "{when}");
            assert!(policy.is_hands_off("s-off"), "{when}");
            assert!(stopped_sessions(&rows).contains("s-child"), "{when}");
            let recs = records_from_rows(&rows);
            let ctx = Ctx {
                session: "s",
                harness: "claude",
                project: "",
            };
            let ask = |raw: &str| {
                let arg = ArgInput {
                    raw,
                    complete: true,
                    sandbox_off: false,
                };
                verdict(&recs, &ctx, "Bash", &arg, at + 10).map(|r| r.id.clone())
            };
            assert_eq!(ask("rm -rf build").as_ref(), Some(&deny), "{when}");
            assert_eq!(ask("npm test").as_ref(), Some(&allow), "{when}");
            assert_eq!(ask("npm publish"), None, "{when}: revoked stays revoked");
        };
        check("before");
        let mut seq = last;
        while !paths.dispatch_archive_file(2).is_file() {
            // An outcome of nothing: a row no rotation carries over.
            let mut n = row(Kind::Outcome, Some("filler"));
            n.of = Some("d-0".into());
            let next = l.append(n).unwrap().seq;
            assert_eq!(next, seq + 1, "seq goes on across a rotation");
            seq = next;
        }
        check("after two rotations");
        // A daemon that opens the ledger now reads the same policy.
        let reopened = DispatchLedger::open(&paths).unwrap().read_rows().unwrap();
        assert!(PolicyView::from_rows(&reopened).paused());
    }

    fn actor(kind: FromKind, strength: Strength) -> kb_core::dispatch::Actor {
        kb_core::dispatch::Actor {
            kind,
            id: "who".into(),
            harness: String::new(),
            strength,
        }
    }

    fn def_json(expires_at: i64) -> String {
        format!(
            r#"{{"scope":{{"kind":"session","value":"s"}},"tool":"Bash","arg_field":"command","match":"exact","effect":"allow","pattern":"ls","expires_at":{expires_at},"note":""}}"#
        )
    }

    #[test]
    fn only_an_operator_row_creates_or_revokes_a_rule() {
        use kb_core::dispatch::{Consent, DispatchLedger, NewRow};
        let tmp = tempfile::tempdir().unwrap();
        let paths = kb_core::paths::KbPaths::rooted_at(tmp.path(), "rules-unit");
        let l = DispatchLedger::open(&paths).unwrap();
        let text = def_json(10_000);
        let add = |kind: FromKind, strength: Strength, reason: &str, of: Option<&str>| {
            let mut n = NewRow::new(100, Kind::Rule, actor(kind, strength));
            if of.is_none() {
                n.body_raw = Some(&text);
            }
            n.of = of.map(str::to_string);
            n.reason = Some(reason.into());
            n.consent = Consent::Free;
            l.append(n).unwrap().id
        };
        // A claimed session, an unknown actor, an operator label with only
        // claimed strength: none of them makes a rule.
        add(FromKind::Session, Strength::Claimed, CREATE_REASON, None);
        add(FromKind::Unknown, Strength::Operator, CREATE_REASON, None);
        add(FromKind::Operator, Strength::Claimed, CREATE_REASON, None);
        assert!(records_from_rows(&l.read_rows().unwrap()).is_empty());
        let rid = add(FromKind::Operator, Strength::Operator, CREATE_REASON, None);
        assert_eq!(records_from_rows(&l.read_rows().unwrap()).len(), 1);
        // A revoke by anyone but the operator changes nothing.
        add(
            FromKind::Session,
            Strength::Claimed,
            REVOKE_REASON,
            Some(&rid),
        );
        add(
            FromKind::Operator,
            Strength::Claimed,
            REVOKE_REASON,
            Some(&rid),
        );
        let recs = records_from_rows(&l.read_rows().unwrap());
        assert_eq!(recs[0].state(500), RuleState::Active);
        add(
            FromKind::Operator,
            Strength::Operator,
            REVOKE_REASON,
            Some(&rid),
        );
        let recs = records_from_rows(&l.read_rows().unwrap());
        assert_eq!(recs[0].state(500), RuleState::Revoked);
        assert_eq!(
            recs[0].state(20_000),
            RuleState::Revoked,
            "revoked beats expired"
        );
        assert_eq!(recs[0].id, rid);
        assert_eq!(recs[0].created_by, "who");
    }

    #[test]
    fn a_rule_expires_exactly_at_its_expiry_and_the_state_is_never_stored() {
        let d = RuleDef::from_json(&def_json(1_000)).unwrap();
        let rec = RuleRecord {
            id: "d-1".into(),
            seq: 1,
            def: d,
            created_at: 0,
            created_by: "op".into(),
            revoked_at: None,
        };
        assert_eq!(rec.state(999), RuleState::Active);
        assert_eq!(rec.state(1_000), RuleState::Expired);
        assert_eq!(rec.state(999).as_wire(), "active");
    }
}

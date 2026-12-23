//! Stack awareness (V3.3 R10 / V3.3-S2) — detect dependent-branch stacks
//! and serve each layer's INCREMENTAL diff.
//!
//! Operators build dependent-branch stacks (`B` atop `A` atop `main`);
//! reviewing `B` against `main` drowns the reviewer in `A`'s diff. This
//! module SEES the stack (deterministic base detection over local branch
//! tips + first-parent walks) and exposes each layer as `base_tip..tip`.
//!
//! Absolute boundary: pure derivation over existing refs. Never writes a
//! ref, never touches the working tree. All git I/O is blocking —
//! route handlers MUST run it inside `spawn_blocking`.
//!
//! # Base detection (deterministic)
//!
//! For each branch `B ≠ D` (D = default):
//! 1. Same tip as another branch: the lex-smaller name is the base
//!    candidate; both layers get `tip_shared: true`.
//! 2. Otherwise, walk `B`'s first-parent chain (at most
//!    [`MAX_FIRST_PARENT_WALK`] commits). For every other local branch
//!    `X`, compute `mb = merge-base(B, X)`. `X` is a candidate when `mb`
//!    lies on that first-parent walk and is strictly behind `B`'s tip.
//!    Rank candidates by (distance tip→mb ascending, tip-on-chain first,
//!    name ascending). Distance-nearest wins — so a moved base whose fork
//!    point still sits on the chain remains the base (and is later
//!    flagged `stale`).
//! 3. If the nearest hit is the merge-base with D / D's tip (or no other
//!    branch qualifies before the walk ends), the base is D.
//! 4. Walk bound exceeded with no candidate → `unresolved: true` (never
//!    silently classified).
//! 5. Stale: `merge-base(layer, base) ≠ base's tip` — the base moved
//!    since the layer was cut. Surfaced, never "fixed".
//!
//! Chains of base-links form stacks: maximal chains `D ← A ← B ← …`.
//! Single-layer stacks (branch based on D with no dependents) are
//! excluded from the default listing; `include_all` keeps them.
//!
//! # Cost
//!
//! Step 2 needs a merge base for every pair of branches, so `History`
//! walks the commit graph in-process and remembers what it finds by commit
//! id. Git is asked only for what the walk cannot settle.

use super::{
    branches::{ahead_behind, AheadBehind},
    compare::{compare, Compare},
    merge_base, parse_log_summary_line, reject_dash_prefixed, resolve_sha, run_git_raw,
    HistoryError, Result, LOG_SUMMARY_FMT,
};
use crate::git::roots::GitRoot;
use crate::git::{GitRepo, RefRange, Revspec};
use gix::revision::plumbing::merge_base::Flags;
use gix::ObjectId;
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::LazyLock;

/// First-parent walk ceiling per branch — exceeded ⇒ `unresolved: true`.
pub const MAX_FIRST_PARENT_WALK: usize = 2000;

/// Entries one map of [`Pairs`] or [`Memo`] may hold. Enough for every
/// ordered pair of about 440 branches.
const MAX_MEMO_ENTRIES: usize = 200_000;

/// One branch tip's identity + summary, for wire/CLI.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LayerTip {
    pub sha: String,
    pub subject: String,
    /// Author unix seconds (`%at`) — same epoch the rest of this crate's
    /// commit surfaces use (`CommitSummary::author_time`, branches
    /// `last.author_time`).
    pub date: i64,
}

/// One stack layer (a branch relative to its detected base).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Layer {
    pub branch: String,
    /// Empty string when [`Layer::unresolved`] — never a guessed base.
    pub base: String,
    pub ahead: u32,
    pub behind: u32,
    pub stale: bool,
    pub tip_shared: bool,
    pub unresolved: bool,
    pub tip: LayerTip,
}

/// One maximal dependent-branch chain from the default branch upward
/// (default itself is NOT listed as a layer — layers are the successors).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stack {
    pub layers: Vec<Layer>,
}

/// Full detection result for a repo.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Stacks {
    pub default_branch: Option<String>,
    pub stacks: Vec<Stack>,
}

/// Incremental layer diff envelope: the compare shape (files, numstat
/// totals, commits) plus the layer's own identity so the SPA can reuse
/// the compare renderer without a second round-trip.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LayerDiff {
    pub branch: String,
    pub base: String,
    pub base_tip: String,
    pub tip: String,
    pub stale: bool,
    pub compare: Compare,
}

/// A local branch name + tip sha — the same enumeration
/// `routes::branches_route` builds from `GitRepo::list_refs` (kind=Branch).
#[derive(Debug, Clone)]
pub struct BranchTip {
    pub name: String,
    pub tip_sha: String,
}

/// Detect stacks over `branches` with default branch `default`.
///
/// `include_all`: when false (default listing), drop single-layer stacks
/// (a branch based on D with no dependents). When true, keep them.
///
/// Ordering is total and deterministic: stacks sorted by first layer's
/// branch name ascending; layers ordered base-first along the chain.
pub fn detect_stacks(
    repo_root: &dyn GitRoot,
    branches: &[BranchTip],
    default: Option<&str>,
    include_all: bool,
) -> Result<Stacks> {
    detect_stacks_within(
        repo_root,
        branches,
        default,
        include_all,
        MAX_FIRST_PARENT_WALK,
    )
}

/// [`detect_stacks`] with the first-parent ceiling as a parameter, so a test
/// can reach it. `max_walk` is at most [`MAX_FIRST_PARENT_WALK`].
fn detect_stacks_within(
    repo_root: &dyn GitRoot,
    branches: &[BranchTip],
    default: Option<&str>,
    include_all: bool,
    max_walk: usize,
) -> Result<Stacks> {
    let Some(default_name) = default else {
        return Ok(Stacks {
            default_branch: None,
            stacks: vec![],
        });
    };

    // Tip → sorted branch names at that tip (lex order for multi-tip).
    let mut tip_to_names: HashMap<ObjectId, Vec<String>> = HashMap::new();
    let mut name_to_tip: BTreeMap<String, ObjectId> = BTreeMap::new();
    for b in branches {
        let tip = parse_id(&b.tip_sha)?;
        name_to_tip.insert(b.name.clone(), tip);
        tip_to_names.entry(tip).or_default().push(b.name.clone());
    }
    for names in tip_to_names.values_mut() {
        names.sort();
    }

    let source = HistorySource::open(repo_root, tip_to_names.len());
    let mut history = source.history(repo_root);
    let tip_meta = history.load_tips(tip_to_names.keys())?;
    if let Some(&trunk) = name_to_tip.get(default_name) {
        history.settle_unrelated(trunk, &tip_to_names);
    }

    // base_of[branch] = (base_name, tip_shared, unresolved)
    let mut base_of: BTreeMap<String, (String, bool, bool)> = BTreeMap::new();

    for (name, tip) in &name_to_tip {
        if name == default_name {
            continue;
        }
        let found = detect_base(
            &mut history,
            name,
            *tip,
            default_name,
            &tip_to_names,
            &name_to_tip,
            max_walk,
        )?;
        base_of.insert(name.clone(), found);
    }

    // Build dependent adjacency: base → sorted children.
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (branch, (base, _, unresolved)) in &base_of {
        if *unresolved || base.is_empty() {
            continue;
        }
        children
            .entry(base.clone())
            .or_default()
            .push(branch.clone());
    }
    for kids in children.values_mut() {
        kids.sort();
    }

    let layer_names: BTreeSet<&str> = base_of
        .iter()
        .filter(|(_, (_, _, unresolved))| !unresolved)
        .flat_map(|(branch, (base, _, _))| [branch.as_str(), base.as_str()])
        .filter(|name| Revspec::parse(name).is_ok())
        .collect();
    let name_ids = resolve_names(repo_root, &layer_names);

    // Emit every maximal chain starting from each direct child of D.
    // A diamond (A←B, A←C) yields two stacks sharing the A layer.
    let mut stacks: Vec<Stack> = Vec::new();
    let direct = children.get(default_name).cloned().unwrap_or_default();
    let ctx = ChainCtx {
        default_name,
        children: &children,
        base_of: &base_of,
        name_to_tip: &name_to_tip,
        tip_meta: &tip_meta,
        name_ids: &name_ids,
    };
    for root_layer in direct {
        emit_chains(
            &root_layer,
            &ctx,
            &mut history,
            &mut Vec::new(),
            &mut stacks,
        )?;
    }

    // Unresolved branches never join a chain via base_of — surface each
    // as its own single-layer stack so the operator still sees them
    // (only when include_all, since a lone unresolved is single-layer).
    for (branch, (base, tip_shared, unresolved)) in &base_of {
        if !*unresolved {
            continue;
        }
        let layer = finish_layer(&mut history, &ctx, branch, base, *tip_shared, true)?;
        stacks.push(Stack {
            layers: vec![layer],
        });
    }

    // Default listing drops single-layer stacks (real stacks only).
    // Unresolved layers always surface — "never silently classified."
    if !include_all {
        stacks.retain(|s| s.layers.len() >= 2 || s.layers.iter().any(|l| l.unresolved));
    }

    // Total order: first layer's branch name ascending.
    stacks.sort_by(|a, b| {
        let an = a.layers.first().map(|l| l.branch.as_str()).unwrap_or("");
        let bn = b.layers.first().map(|l| l.branch.as_str()).unwrap_or("");
        an.cmp(bn)
    });

    Ok(Stacks {
        default_branch: Some(default_name.to_string()),
        stacks,
    })
}

/// Immutable detection context threaded through the `emit_chains`
/// recursion (one logical unit — not nine loose parameters).
struct ChainCtx<'a> {
    default_name: &'a str,
    children: &'a BTreeMap<String, Vec<String>>,
    base_of: &'a BTreeMap<String, (String, bool, bool)>,
    name_to_tip: &'a BTreeMap<String, ObjectId>,
    tip_meta: &'a HashMap<ObjectId, LayerTip>,
    name_ids: &'a HashMap<&'a str, ObjectId>,
}

/// DFS: extend the current path from `branch` (whose base is already
/// known) and push a stack whenever `branch` has no further dependents
/// (a leaf of the base-link tree). Shared prefixes (diamonds) are emitted
/// once per leaf path so each maximal chain is present.
fn emit_chains(
    branch: &str,
    ctx: &ChainCtx<'_>,
    history: &mut History<'_>,
    path: &mut Vec<Layer>,
    out: &mut Vec<Stack>,
) -> Result<()> {
    let (base, tip_shared, unresolved) = ctx
        .base_of
        .get(branch)
        .cloned()
        .unwrap_or_else(|| (ctx.default_name.to_string(), false, false));
    if unresolved {
        // Unresolved branches are handled separately.
        return Ok(());
    }
    // Defensive backstop: `detect_base`'s direction filter should make
    // base-links acyclic, but nothing PROVES it for exotic multi-branch
    // divergence topologies — and an undetected cycle here would recurse
    // to stack overflow inside a route handler. If the branch is already
    // on the current path, emit the chain up to this point (visible, not
    // silently dropped) and stop.
    if path.iter().any(|l| l.branch == branch) {
        out.push(Stack {
            layers: path.clone(),
        });
        return Ok(());
    }
    let layer = finish_layer(history, ctx, branch, &base, tip_shared, false)?;
    path.push(layer);

    let kids = ctx.children.get(branch).cloned().unwrap_or_default();
    if kids.is_empty() {
        out.push(Stack {
            layers: path.clone(),
        });
    } else {
        for kid in kids {
            emit_chains(&kid, ctx, history, path, out)?;
        }
    }
    path.pop();
    Ok(())
}

fn finish_layer(
    history: &mut History<'_>,
    ctx: &ChainCtx<'_>,
    branch: &str,
    base: &str,
    tip_shared: bool,
    unresolved: bool,
) -> Result<Layer> {
    let tip = ctx
        .name_to_tip
        .get(branch)
        .and_then(|id| ctx.tip_meta.get(id))
        .cloned()
        .ok_or_else(|| HistoryError::GitFailed {
            status: -1,
            stderr: format!("missing tip for branch {branch:?}"),
        })?;
    let (ahead, behind, stale) = if unresolved || base.is_empty() {
        (0, 0, false)
    } else {
        // Branch names come from ref ENUMERATION, but git permits a ref
        // whose name starts with `-` — so a repo-controlled string still
        // reaches argv here. V70-A2 validates it through the same
        // `Revspec` constructor a caller-supplied ref goes through
        // (strictly stronger than the `reject_dash_prefixed` `is_stale`
        // does one line below), and fails closed.
        let range = RefRange::new(Revspec::parse(base)?, Revspec::parse(branch)?, true);
        let (ab, stale) = match (ctx.name_ids.get(base), ctx.name_ids.get(branch)) {
            (Some(&base_id), Some(&branch_id)) => (
                history.ahead_behind(base_id, branch_id)?,
                history.merge_base(branch_id, base_id) != Some(base_id),
            ),
            // Asking by name reports git's own error for the one that is missing.
            _ => (
                ahead_behind(history.repo_root, &range)?,
                is_stale(history.repo_root, branch, base)?,
            ),
        };
        (ab.ahead, ab.behind, stale)
    };
    Ok(Layer {
        branch: branch.to_string(),
        base: base.to_string(),
        ahead,
        behind,
        stale,
        tip_shared,
        unresolved,
        tip,
    })
}

/// `merge-base(layer, base) ≠ base's tip` ⇒ the base moved since the
/// layer was cut.
fn is_stale(repo_root: &dyn GitRoot, layer: &str, base: &str) -> Result<bool> {
    // Branch names come from ref enumeration, but git permits refs that
    // START with `-` — the same argv-injection surface `resolve_sha`'s
    // module doc guards `compare` against. Fail closed, never pass a
    // dash-prefixed name into a composed revspec.
    reject_dash_prefixed(layer)?;
    reject_dash_prefixed(base)?;
    let layer_sha = resolve_sha(repo_root, layer)?;
    let base_sha = resolve_sha(repo_root, base)?;
    match merge_base(repo_root, &layer_sha, &base_sha) {
        Some(mb) => Ok(mb != base_sha),
        None => Ok(true), // disjoint histories — honest "not on base tip"
    }
}

/// The commit each of `names` means to git, which prefers a tag to a branch
/// of the same name. Empty unless git resolves every one of them.
fn resolve_names<'n>(
    repo_root: &dyn GitRoot,
    names: &BTreeSet<&'n str>,
) -> HashMap<&'n str, ObjectId> {
    if names.is_empty() {
        return HashMap::new();
    }
    let specs: Vec<String> = names.iter().map(|n| format!("{n}^{{commit}}")).collect();
    let mut args = vec!["rev-parse", "--revs-only"];
    args.extend(specs.iter().map(String::as_str));
    let Ok(out) = run_git_raw(repo_root, &args) else {
        return HashMap::new();
    };
    let ids: Vec<ObjectId> = String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|line| ObjectId::from_hex(line.as_bytes()).ok())
        .collect();
    // `--revs-only` stops silently at a name it cannot resolve.
    if ids.len() != names.len() {
        return HashMap::new();
    }
    names.iter().copied().zip(ids).collect()
}

/// Detect base for one branch. Returns `(base_name, tip_shared, unresolved)`.
///
/// `max_walk` is the first-parent ceiling (production:
/// [`MAX_FIRST_PARENT_WALK`]; tests may lower it to exercise the bound).
fn detect_base(
    history: &mut History<'_>,
    branch: &str,
    tip: ObjectId,
    default_name: &str,
    tip_to_names: &HashMap<ObjectId, Vec<String>>,
    name_to_tip: &BTreeMap<String, ObjectId>,
    max_walk: usize,
) -> Result<(String, bool, bool)> {
    // Fast path: same-tip group — lex-smallest name is the base candidate
    // for every larger name; both sides get tip_shared.
    if let Some(names) = tip_to_names.get(&tip) {
        if names.len() > 1 {
            let smallest = names[0].as_str();
            if smallest != branch {
                return Ok((smallest.to_string(), true, false));
            }
            // We ARE the lex-smallest — continue to score other branches
            // for our own base; tip_shared stays true (spec: "on both").
        }
    }

    let tip_shared = tip_to_names.get(&tip).is_some_and(|n| n.len() > 1);

    // Rank key: (dist tip→mb, tip_not_on_chain, name). Lower wins.
    // tip_on_chain preferred so a live ancestor tip beats a sibling that
    // merely shares an older merge-base at the same distance.
    let mut candidates: Vec<(u32, bool, &str, ObjectId)> = Vec::new();
    for (x_name, &x_tip) in name_to_tip {
        // Skip same-tip cohort members (already handled / not our base).
        if x_tip == tip {
            continue;
        }
        let Some(mb) = history.merge_base(tip, x_tip) else {
            continue;
        };
        // X is a descendant of B, never its base.
        if mb == tip {
            continue;
        }
        let Some(dist) = history.first_parent_depth(tip, mb)? else {
            continue;
        };
        if dist as usize >= max_walk {
            continue;
        }
        // X's tip is an ancestor of B's exactly when it is the merge base.
        candidates.push((dist, mb != x_tip, x_name.as_str(), x_tip));
    }
    candidates.sort_unstable();

    // Direction filter (cycle break): when A advances after B was cut from
    // A, both tips diverge from the old fork — without a filter each would
    // pick the other as base (A↔B cycle, no chain from D). Allow X as base
    // of B only when tip(X) is an ancestor of tip(B), or (diverged/stale)
    // X ranks "below" B toward D (fewer first-parent commits from D, else
    // lex-smaller name).
    let default_tip = name_to_tip.get(default_name).copied();
    for (_, diverged, x_name, x_tip) in candidates {
        if !diverged || ranks_below(history, (x_name, x_tip), (branch, tip), default_tip)? {
            return Ok((x_name.to_string(), tip_shared, false));
        }
    }

    // No other-branch candidate inside the walk window.
    if history.first_parent_len(tip)? > max_walk {
        return Ok((String::new(), tip_shared, true));
    }

    // Exhausted first-parent chain (or only D would qualify and D was
    // absent from name_to_tip — still default to D).
    Ok((default_name.to_string(), tip_shared, false))
}

/// Whether diverged branch `x` is the side "closer to D" of the pair
/// (lex-smaller name on a tie), so A↔B cycles cannot form.
fn ranks_below(
    history: &mut History<'_>,
    x: (&str, ObjectId),
    branch: (&str, ObjectId),
    default_tip: Option<ObjectId>,
) -> Result<bool> {
    if let Some(d) = default_tip {
        let dx = history.fp_distance(d, x.1)?;
        let db = history.fp_distance(d, branch.1)?;
        if dx != db {
            return Ok(dx < db);
        }
    }
    Ok(x.0 < branch.0)
}

fn parse_id(sha: &str) -> Result<ObjectId> {
    ObjectId::from_hex(sha.as_bytes()).map_err(|_| HistoryError::GitFailed {
        status: -1,
        stderr: format!("not a commit id: {sha:?}"),
    })
}

/// What pairs of tips have in common. The history behind an id is fixed
/// (exceptions: [`ids_fix_history`]), so only the size of a map needs a bound.
#[derive(Default)]
struct Pairs {
    /// `git merge-base a b`. Ordered: with several equally good bases git's
    /// choice depends on the order of the arguments.
    merge_bases: HashMap<(ObjectId, ObjectId), Option<ObjectId>>,
    /// Position of the second commit on the first-parent chain of the first.
    depths: HashMap<(ObjectId, ObjectId), Option<u32>>,
}

/// The facts there is at most one of per branch, as fixed as [`Pairs`].
#[derive(Default)]
struct Memo {
    chain_lens: HashMap<ObjectId, usize>,
    fp_distances: HashMap<(ObjectId, ObjectId), u32>,
    ahead_behind: HashMap<(ObjectId, ObjectId), AheadBehind>,
    tips: HashMap<ObjectId, LayerTip>,
}

static PAIRS: LazyLock<Mutex<Pairs>> = LazyLock::new(Default::default);
static MEMO: LazyLock<Mutex<Memo>> = LazyLock::new(Default::default);

/// Stores `value`. A full map starts over with `evict`, and otherwise keeps
/// what it has.
fn remember<K: Eq + Hash, V>(map: &mut HashMap<K, V>, key: K, value: V, evict: bool) {
    if map.len() >= MAX_MEMO_ENTRIES {
        if !evict {
            return;
        }
        // `clear` would keep the memory.
        *map = HashMap::new();
    }
    map.insert(key, value);
}

type CommitGraph<'a> = gix::revwalk::Graph<'a, 'a, gix::revwalk::graph::Commit<Flags>>;

/// The object database with a missing object as an error. gix walks on past
/// one, as if its child had no parents.
struct Strict<'a>(&'a gix::OdbHandle);

impl gix::objs::Find for Strict<'_> {
    fn try_find<'b>(
        &self,
        id: &gix::oid,
        buffer: &'b mut Vec<u8>,
    ) -> std::result::Result<Option<gix::objs::Data<'b>>, gix::objs::find::Error> {
        match gix::objs::Find::try_find(self.0, id, buffer)? {
            None => Err(format!("object {id} is missing").into()),
            found => Ok(found),
        }
    }
}

/// What a [`History`] borrows for one detection.
struct HistorySource {
    /// `None` when git has to answer everything: see [`ids_fix_history`].
    repo: Option<GitRepo>,
    commit_graph: Option<gix::commitgraph::Graph>,
    /// Whether [`PAIRS`] can hold every pair of this detection. One that
    /// cannot would only evict what other repositories stored.
    shares_pairs: bool,
    /// Used instead of the shared maps, and dropped with the detection.
    own_pairs: Mutex<Pairs>,
    own_memo: Mutex<Memo>,
}

impl HistorySource {
    fn open(repo_root: &dyn GitRoot, tips: usize) -> Self {
        let repo = GitRepo::open(repo_root.git_path())
            .ok()
            .filter(ids_fix_history);
        let commit_graph = repo
            .as_ref()
            .and_then(|git| git.repo.commit_graph_if_enabled().ok().flatten());
        Self {
            shares_pairs: repo.is_some() && tips * tips <= MAX_MEMO_ENTRIES,
            repo,
            commit_graph,
            own_pairs: Mutex::default(),
            own_memo: Mutex::default(),
        }
    }

    fn history<'a>(&'a self, repo_root: &'a dyn GitRoot) -> History<'a> {
        let pairs: &Mutex<Pairs> = if self.shares_pairs {
            &PAIRS
        } else {
            &self.own_pairs
        };
        let memo: &Mutex<Memo> = match self.repo {
            Some(_) => &MEMO,
            None => &self.own_memo,
        };
        History {
            repo_root,
            repo: self.repo.as_ref(),
            shares_pairs: self.shares_pairs,
            pairs,
            memo,
            graph: self.repo.as_ref().map(|git| {
                gix::revwalk::Graph::new(Strict(&git.repo.objects), self.commit_graph.as_ref())
            }),
            broken: false,
            chain: Chain {
                tip: ObjectId::null(gix::hash::Kind::Sha1),
                positions: HashMap::new(),
                keep: false,
            },
        }
    }
}

/// A shallow boundary, a graft or a replacement gives a commit other parents
/// under the same id, and can be changed at any time.
fn ids_fix_history(git: &GitRepo) -> bool {
    !git.is_shallow()
        && !git.common_dir().join("info/grafts").exists()
        && git.repo.references().is_ok_and(|refs| {
            refs.prefixed("refs/replace/")
                .is_ok_and(|mut replaced| replaced.next().is_none())
        })
}

/// A first-parent chain, one commit longer than [`MAX_FIRST_PARENT_WALK`] so
/// a caller can tell a longer one.
struct Chain {
    tip: ObjectId,
    /// Commit → distance from `tip`.
    positions: HashMap<ObjectId, u32>,
    /// Whether what is read off this chain may be remembered.
    keep: bool,
}

/// Ancestry questions of one detection, answered from [`Pairs`] and [`Memo`],
/// then by a walk in this process, then by git.
struct History<'a> {
    repo_root: &'a dyn GitRoot,
    /// The repository when answers go to the process-wide maps.
    repo: Option<&'a GitRepo>,
    /// Whether `pairs` is [`PAIRS`]. A full map of one detection keeps its
    /// first entries, which are the ones `settle_unrelated` paid most for.
    shares_pairs: bool,
    pairs: &'a Mutex<Pairs>,
    memo: &'a Mutex<Memo>,
    graph: Option<CommitGraph<'a>>,
    /// A walk met a missing or unreadable object.
    broken: bool,
    /// The last chain read.
    chain: Chain,
}

impl History<'_> {
    /// Whether an answer git has just given holds for these ids everywhere.
    /// Git reads the repository as it is now, not as it was when opened.
    fn keeps_git_answer(&self) -> bool {
        self.repo
            .is_none_or(|git| !self.broken && ids_fix_history(git))
    }

    /// Answers every pair with a tip unrelated to `trunk`, then empties the
    /// graph. Such a walk loads both histories to their roots, and gix visits
    /// every loaded commit again for each later pair. When most tips are
    /// unrelated, `trunk` is the odd one and the other pairs are ordinary.
    fn settle_unrelated(&mut self, trunk: ObjectId, tips: &HashMap<ObjectId, Vec<String>>) {
        if self.graph.is_none() {
            return;
        }
        let mut unrelated = Vec::new();
        for &tip in tips.keys() {
            if self.merge_base(tip, trunk).is_none() {
                unrelated.push(tip);
            }
        }
        if self.broken || unrelated.is_empty() {
            return;
        }
        if unrelated.len() * 2 <= tips.len() {
            for tip in unrelated {
                for &other in tips.keys() {
                    self.merge_base(tip, other);
                }
            }
        }
        if let Some(graph) = &mut self.graph {
            graph.clear();
        }
    }

    /// The commit `git merge-base a b` prints.
    fn merge_base(&mut self, a: ObjectId, b: ObjectId) -> Option<ObjectId> {
        if let Some(&known) = self.pairs.lock().merge_bases.get(&(a, b)) {
            return known;
        }
        let walked = self
            .graph
            .as_mut()
            .map(|graph| walk_merge_base(graph, a, b));
        match walked {
            Some(Walked::Settled(base)) => {
                let mut pairs = self.pairs.lock();
                remember(&mut pairs.merge_bases, (a, b), base, self.shares_pairs);
                remember(&mut pairs.merge_bases, (b, a), base, self.shares_pairs);
                return base;
            }
            Some(Walked::Broken) => self.broken = true,
            Some(Walked::Several) | None => {}
        }
        // Not remembered when absent: that also covers a git that failed.
        let base = merge_base(self.repo_root, &a.to_string(), &b.to_string())
            .and_then(|sha| ObjectId::from_hex(sha.as_bytes()).ok())?;
        if self.keeps_git_answer() {
            let mut pairs = self.pairs.lock();
            remember(
                &mut pairs.merge_bases,
                (a, b),
                Some(base),
                self.shares_pairs,
            );
        }
        Some(base)
    }

    /// Position of `commit` on `tip`'s first-parent chain, `None` when it is
    /// not within [`MAX_FIRST_PARENT_WALK`] of the tip.
    fn first_parent_depth(&mut self, tip: ObjectId, commit: ObjectId) -> Result<Option<u32>> {
        if let Some(&known) = self.pairs.lock().depths.get(&(tip, commit)) {
            return Ok(known);
        }
        self.read_chain(tip)?;
        let depth = self.chain.positions.get(&commit).copied();
        if self.chain.keep {
            let mut pairs = self.pairs.lock();
            remember(&mut pairs.depths, (tip, commit), depth, self.shares_pairs);
        }
        Ok(depth)
    }

    /// Length of `tip`'s first-parent chain, counted to one commit past
    /// [`MAX_FIRST_PARENT_WALK`].
    fn first_parent_len(&mut self, tip: ObjectId) -> Result<usize> {
        if let Some(&known) = self.memo.lock().chain_lens.get(&tip) {
            return Ok(known);
        }
        self.read_chain(tip)?;
        let len = self.chain.positions.len();
        if self.chain.keep {
            remember(&mut self.memo.lock().chain_lens, tip, len, true);
        }
        Ok(len)
    }

    /// Makes `self.chain` the chain of `tip`.
    fn read_chain(&mut self, tip: ObjectId) -> Result<()> {
        if self.chain.tip == tip {
            return Ok(());
        }
        let walked = self
            .graph
            .as_mut()
            .and_then(|graph| walk_first_parents(graph, tip));
        let (positions, keep) = match walked {
            Some(positions) => (positions, true),
            None => {
                let positions = list_first_parents(self.repo_root, tip)?;
                (positions, self.keeps_git_answer())
            }
        };
        self.chain = Chain {
            tip,
            positions,
            keep,
        };
        Ok(())
    }

    /// First-parent commit count from `from` to `to` (`from..to` exclusive of
    /// `from`) — used only for the diverged-base direction tie-break.
    fn fp_distance(&mut self, from: ObjectId, to: ObjectId) -> Result<u32> {
        // A merge base on `to`'s first-parent chain is the first commit there
        // that `from` reaches, so its position is the count.
        if let Some(base) = self.merge_base(to, from) {
            if let Some(depth) = self.first_parent_depth(to, base)? {
                return Ok(depth);
            }
        }
        if let Some(&known) = self.memo.lock().fp_distances.get(&(from, to)) {
            return Ok(known);
        }
        let revspec = format!("{from}..{to}");
        let out = run_git_raw(
            self.repo_root,
            &["rev-list", "--first-parent", "--count", &revspec],
        )?;
        let text = String::from_utf8_lossy(&out).trim().to_string();
        let count: u32 = text.parse().map_err(|_| HistoryError::GitFailed {
            status: -1,
            stderr: format!("malformed rev-list --count output: {text:?}"),
        })?;
        if self.keeps_git_answer() {
            remember(&mut self.memo.lock().fp_distances, (from, to), count, true);
        }
        Ok(count)
    }

    fn ahead_behind(&mut self, base: ObjectId, tip: ObjectId) -> Result<AheadBehind> {
        if let Some(&known) = self.memo.lock().ahead_behind.get(&(base, tip)) {
            return Ok(known);
        }
        let range = RefRange::new(
            Revspec::trusted(base.to_string()),
            Revspec::trusted(tip.to_string()),
            true,
        );
        let counts = ahead_behind(self.repo_root, &range)?;
        if self.keeps_git_answer() {
            remember(
                &mut self.memo.lock().ahead_behind,
                (base, tip),
                counts,
                true,
            );
        }
        Ok(counts)
    }

    /// Subject and date of every id, the unknown ones read by one `git log`.
    fn load_tips<'t>(
        &self,
        ids: impl Iterator<Item = &'t ObjectId>,
    ) -> Result<HashMap<ObjectId, LayerTip>> {
        let mut tips = HashMap::new();
        let mut unread = Vec::new();
        {
            let memo = self.memo.lock();
            for id in ids {
                match memo.tips.get(id) {
                    Some(tip) => {
                        tips.insert(*id, tip.clone());
                    }
                    None => unread.push(id.to_string()),
                }
            }
        }
        // Without an id `git log` would describe HEAD.
        if unread.is_empty() {
            return Ok(tips);
        }
        let format = format!("--format={LOG_SUMMARY_FMT}");
        let mut args = vec!["log", "--no-walk=unsorted", format.as_str()];
        args.extend(unread.iter().map(String::as_str));
        let out = run_git_raw(self.repo_root, &args)?;
        let keep = self.keeps_git_answer();
        let mut memo = self.memo.lock();
        for line in String::from_utf8_lossy(&out).lines() {
            let summary = parse_log_summary_line(line).ok_or_else(|| HistoryError::GitFailed {
                status: -1,
                stderr: format!("malformed tip log: {line:?}"),
            })?;
            let id = parse_id(&summary.sha)?;
            let tip = LayerTip {
                sha: summary.sha,
                subject: summary.subject,
                date: summary.author_time,
            };
            if keep {
                remember(&mut memo.tips, id, tip.clone(), true);
            }
            tips.insert(id, tip);
        }
        Ok(tips)
    }
}

/// What a walk in this process says about the merge base of two commits.
enum Walked {
    /// Their only merge base, or `None` for unrelated histories.
    Settled(Option<ObjectId>),
    /// Git has to choose: it prints the one its own date order puts first.
    Several,
    /// The history could not be read in full.
    Broken,
}

fn walk_merge_base(graph: &mut CommitGraph<'_>, a: ObjectId, b: ObjectId) -> Walked {
    match gix::revision::plumbing::merge_base(a, &[b], graph) {
        Ok(Some(bases)) if bases.len() == 1 => Walked::Settled(Some(*bases.first())),
        Ok(Some(_)) => Walked::Several,
        // An id that names no commit is not in the graph.
        Ok(None) if graph.contains(&a) && graph.contains(&b) => Walked::Settled(None),
        Ok(None) | Err(_) => Walked::Broken,
    }
}

/// The positions of a [`Chain`], `None` when an object on it is missing.
fn walk_first_parents(
    graph: &mut CommitGraph<'_>,
    tip: ObjectId,
) -> Option<HashMap<ObjectId, u32>> {
    let mut positions = HashMap::new();
    let mut next = Some(tip);
    while let Some(id) = next {
        positions.insert(id, positions.len() as u32);
        if positions.len() > MAX_FIRST_PARENT_WALK {
            break;
        }
        let commit = graph.get_or_insert_commit(id, |_| {}).ok()??;
        next = commit.parents.first().copied();
    }
    Some(positions)
}

/// [`walk_first_parents`] by `git rev-list`.
fn list_first_parents(repo_root: &dyn GitRoot, tip: ObjectId) -> Result<HashMap<ObjectId, u32>> {
    let limit = (MAX_FIRST_PARENT_WALK + 1).to_string();
    let tip = tip.to_string();
    let out = run_git_raw(
        repo_root,
        &["rev-list", "--first-parent", "-n", &limit, &tip],
    )?;
    let text = String::from_utf8_lossy(&out);
    text.lines()
        .zip(0..)
        .map(|(sha, position)| Ok((parse_id(sha)?, position)))
        .collect()
}

/// Incremental diff of one layer: `base_tip..branch_tip` (two-dot),
/// reusing [`compare`] so the response shape matches `/api/compare`.
///
/// When the layer is stale we still diff against the RECORDED base tip
/// (honest incremental view of what the layer actually contains vs the
/// base as detection named it).
pub fn layer_diff(
    repo_root: &dyn GitRoot,
    branches: &[BranchTip],
    default: Option<&str>,
    branch: &Revspec,
) -> Result<LayerDiff> {
    // V70-A2 (SEC-17) — `?branch=` is caller-supplied and reaches
    // `resolve_sha`/`compare` below, so it arrives as a validated
    // `Revspec` rather than a bare `&str` a guard has to remember.
    let branch = branch.as_str();
    if default == Some(branch) {
        return Err(HistoryError::GitFailed {
            status: -1,
            stderr: format!("branch {branch:?} is the default branch — not a stack layer"),
        });
    }
    let tip_entry =
        branches
            .iter()
            .find(|b| b.name == branch)
            .ok_or_else(|| HistoryError::GitFailed {
                status: -1,
                stderr: format!("unknown branch {branch:?}"),
            })?;

    // Re-run detection for this one branch (cheap relative to the diff).
    let stacks = detect_stacks(repo_root, branches, default, true)?;
    let layer = stacks
        .stacks
        .iter()
        .flat_map(|s| s.layers.iter())
        .find(|l| l.branch == branch)
        .ok_or_else(|| HistoryError::GitFailed {
            status: -1,
            stderr: format!("branch {branch:?} not present in stack detection"),
        })?;

    if layer.unresolved || layer.base.is_empty() {
        return Err(HistoryError::GitFailed {
            status: -1,
            stderr: format!("branch {branch:?} base is unresolved — cannot compute layer-diff"),
        });
    }

    let base_tip = resolve_sha(repo_root, &layer.base)?;
    let tip = tip_entry.tip_sha.clone();
    // Two-dot: exact commits unique to the layer vs its base tip.
    // Both endpoints are shas this daemon just resolved itself, never
    // caller text — `Revspec::trusted` is the honest spelling of that.
    let cmp = compare(
        repo_root,
        &Revspec::trusted(base_tip.clone()),
        &Revspec::trusted(tip.clone()),
        false,
    )?;

    Ok(LayerDiff {
        branch: branch.to_string(),
        base: layer.base.clone(),
        base_tip,
        tip,
        stale: layer.stale,
        compare: cmp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command as StdCommand;

    fn git(dir: &Path, args: &[&str]) {
        let out = StdCommand::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git -C {} {:?} failed: {}",
            dir.display(),
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = StdCommand::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn init_repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);
        // Deterministic timestamps so tip.date is stable across runs.
        git(dir, &["config", "commit.gpgsign", "false"]);
        tmp
    }

    fn commit(dir: &Path, file: &str, contents: &str, msg: &str) {
        std::fs::write(dir.join(file), contents).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", msg]);
    }

    fn list_branch_tips(dir: &Path) -> Vec<BranchTip> {
        let out = git_out(
            dir,
            &[
                "for-each-ref",
                "--format=%(refname:short) %(objectname)",
                "refs/heads",
            ],
        );
        let mut tips: Vec<BranchTip> = out
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let mut parts = l.splitn(2, ' ');
                let name = parts.next().unwrap().to_string();
                let tip_sha = parts.next().unwrap().to_string();
                BranchTip { name, tip_sha }
            })
            .collect();
        tips.sort_by(|a, b| a.name.cmp(&b.name));
        tips
    }

    /// D ← A ← B chain fixture.
    fn stack_fixture() -> tempfile::TempDir {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        git(dir, &["checkout", "-q", "-b", "A"]);
        commit(dir, "a.txt", "a\n", "A one");
        git(dir, &["checkout", "-q", "-b", "B"]);
        commit(dir, "b.txt", "b\n", "B one");
        git(dir, &["checkout", "-q", "main"]);
        tmp
    }

    #[test]
    fn detects_two_layer_stack_d_a_b() {
        let tmp = stack_fixture();
        let dir = tmp.path();
        let tips = list_branch_tips(dir);
        let stacks = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            false,
        )
        .unwrap();
        assert_eq!(stacks.default_branch.as_deref(), Some("main"));
        assert_eq!(
            stacks.stacks.len(),
            1,
            "one real stack: {:?}",
            stacks.stacks
        );
        let layers = &stacks.stacks[0].layers;
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].branch, "A");
        assert_eq!(layers[0].base, "main");
        assert_eq!(layers[0].ahead, 1);
        assert!(!layers[0].stale);
        assert!(!layers[0].unresolved);
        assert_eq!(layers[1].branch, "B");
        assert_eq!(layers[1].base, "A");
        assert_eq!(layers[1].ahead, 1);
        assert!(!layers[1].stale);
    }

    #[test]
    fn single_layer_off_d_excluded_by_default_included_with_all() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        git(dir, &["checkout", "-q", "-b", "feature"]);
        commit(dir, "f.txt", "f\n", "feature one");
        git(dir, &["checkout", "-q", "main"]);

        let tips = list_branch_tips(dir);
        let def = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            false,
        )
        .unwrap();
        assert!(
            def.stacks.is_empty(),
            "single-layer excluded by default: {:?}",
            def.stacks
        );

        let all = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            true,
        )
        .unwrap();
        assert_eq!(all.stacks.len(), 1);
        assert_eq!(all.stacks[0].layers.len(), 1);
        assert_eq!(all.stacks[0].layers[0].branch, "feature");
        assert_eq!(all.stacks[0].layers[0].base, "main");
    }

    #[test]
    fn stale_layer_when_base_advances_after_cut() {
        let tmp = stack_fixture();
        let dir = tmp.path();
        // Fills the memo for the tips as they are before A moves.
        let before = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &list_branch_tips(dir),
            Some("main"),
            false,
        )
        .unwrap();
        assert!(before.stacks[0].layers.iter().all(|l| !l.stale));
        // Advance A after B was cut from it.
        git(dir, &["checkout", "-q", "A"]);
        commit(dir, "a2.txt", "a2\n", "A two (after B cut)");
        git(dir, &["checkout", "-q", "main"]);

        let tips = list_branch_tips(dir);
        let stacks = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            false,
        )
        .unwrap();
        assert_eq!(
            stacks.stacks.len(),
            1,
            "expected one multi-layer stack: {stacks:?}"
        );
        let layers = &stacks.stacks[0].layers;
        // B's base is still A (nearest fork on first-parent), but stale.
        let b = layers.iter().find(|l| l.branch == "B").expect("B layer");
        assert_eq!(b.base, "A", "B base wrong: {stacks:?}");
        assert!(b.stale, "B should be stale after A advanced: {b:?}");
        // A itself is not stale vs main.
        let a = layers.iter().find(|l| l.branch == "A").expect("A layer");
        assert!(!a.stale);
    }

    #[test]
    fn merge_bases_are_the_ones_git_prints_for_either_argument_order() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        // Commits of one second, so git orders the two bases of p and q by
        // the order of its arguments.
        let tree = git_out(dir, &["rev-parse", "HEAD^{tree}"]);
        let make = |msg: &str, parents: &[&str]| {
            let mut args = vec!["commit-tree", &tree, "-m", msg];
            args.extend(parents.iter().flat_map(|p| ["-p", *p]));
            let out = StdCommand::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .env("GIT_AUTHOR_DATE", "1700000000 +0000")
                .env("GIT_COMMITTER_DATE", "1700000000 +0000")
                .output()
                .expect("git runs");
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let root = make("root", &[]);
        let (left, right) = (make("left", &[&root]), make("right", &[&root]));
        let p = make("p", &[&left, &right]);
        let q = make("q", &[&right, &left]);
        let unrelated = make("unrelated", &[]);
        let best = |a: &str, b: &str| git_out(dir, &["merge-base", a, b]);
        assert_ne!(best(&p, &q), best(&q, &p), "the fixture must be ambiguous");

        let work = crate::git::roots::WorkTreeRoot::user_clone(dir);
        let source = HistorySource::open(&work, 6);
        assert!(source.repo.is_some(), "the in-process walk must be in use");
        let id = |sha: &str| parse_id(sha).unwrap();
        // The second round answers from the memo.
        for _ in 0..2 {
            let mut history = source.history(&work);
            let mut base = |a: &str, b: &str| {
                history
                    .merge_base(id(a), id(b))
                    .map(|base| base.to_string())
            };
            for (a, b) in [(&left, &right), (&p, &left)] {
                let expected = best(a, b);
                assert_eq!(base(a, b).as_ref(), Some(&expected));
                assert_eq!(
                    PAIRS.lock().merge_bases.get(&(id(b), id(a))),
                    Some(&Some(id(&expected))),
                    "one walk must answer both orders"
                );
                assert_eq!(base(b, a), Some(best(b, a)));
            }
            assert_eq!(base(&p, &q), Some(best(&p, &q)));
            assert_eq!(base(&q, &p), Some(best(&q, &p)));
            assert_eq!(base(&p, &unrelated), None);
            assert_eq!(base(&unrelated, &p), None);
        }
    }

    #[test]
    fn a_missing_commit_is_not_remembered_as_unrelated_history() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        commit(dir, "fork.txt", "fork\n", "missing commit: fork");
        git(dir, &["branch", "a"]);
        git(dir, &["branch", "b"]);
        let fork = git_out(dir, &["rev-parse", "HEAD"]);
        git(dir, &["checkout", "-q", "a"]);
        commit(dir, "a.txt", "a\n", "missing commit: a");
        git(dir, &["checkout", "-q", "b"]);
        commit(dir, "b.txt", "b\n", "missing commit: b");
        let tip = |name: &str| parse_id(&git_out(dir, &["rev-parse", name])).unwrap();
        let (a, b) = (tip("a"), tip("b"));

        let object = dir.join(".git/objects").join(&fork[..2]).join(&fork[2..]);
        let aside = dir.join("aside");
        let work = crate::git::roots::WorkTreeRoot::user_clone(dir);
        let ask = || {
            HistorySource::open(&work, 2)
                .history(&work)
                .merge_base(a, b)
                .map(|base| base.to_string())
        };
        std::fs::rename(&object, &aside).unwrap();
        assert_eq!(ask(), None, "git cannot answer either");
        std::fs::rename(&aside, &object).unwrap();
        assert_eq!(ask(), Some(fork));
    }

    #[test]
    fn settling_an_orphan_keeps_what_it_shares_through_a_second_root() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "settle: base");
        git(dir, &["checkout", "-q", "--orphan", "pages"]);
        commit(dir, "page.txt", "page\n", "settle: pages");
        git(dir, &["checkout", "-q", "-b", "both", "main"]);
        git(
            dir,
            &[
                "merge",
                "-q",
                "--no-edit",
                "--allow-unrelated-histories",
                "pages",
            ],
        );
        let id = |name: &str| parse_id(&git_out(dir, &["rev-parse", name])).unwrap();
        let (main, pages, both) = (id("main"), id("pages"), id("both"));
        let tips = HashMap::from([(main, vec![]), (pages, vec![]), (both, vec![])]);
        let work = crate::git::roots::WorkTreeRoot::user_clone(dir);
        let source = HistorySource::open(&work, 3);
        let mut history = source.history(&work);
        history.settle_unrelated(main, &tips);
        assert!(history.graph.as_ref().unwrap().is_empty());
        assert_eq!(history.merge_base(pages, main), None);
        assert_eq!(history.merge_base(both, pages), Some(pages));
    }

    #[test]
    fn a_repository_whose_ids_do_not_fix_history_is_left_to_git() {
        let tmp = stack_fixture();
        let dir = tmp.path();
        let head = git_out(dir, &["rev-parse", "B"]);
        let id = |name: &str| parse_id(&git_out(dir, &["rev-parse", name])).unwrap();
        let (main, b) = (id("main"), id("B"));
        let work = crate::git::roots::WorkTreeRoot::user_clone(dir);
        let source = HistorySource::open(&work, 3);
        assert!(source.repo.is_some());
        let walks = || HistorySource::open(&work, 3).repo.is_some();

        for file in ["shallow", "info/grafts"] {
            let path = dir.join(".git").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("{head}\n")).unwrap();
            assert!(!walks(), "{file} changes the parents of a commit");
            std::fs::remove_file(&path).unwrap();
            assert!(walks());
        }

        // A replacement that appears after the repository was opened.
        git(dir, &["replace", "--graft", &head]);
        assert!(!walks());
        source.history(&work).ahead_behind(main, b).unwrap();
        assert!(
            !MEMO.lock().ahead_behind.contains_key(&(main, b)),
            "an answer about replaced history must not be shared"
        );
    }

    #[test]
    fn same_tip_tie_break_lex_smaller_is_base() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        git(dir, &["checkout", "-q", "-b", "zebra"]);
        commit(dir, "z.txt", "z\n", "zebra one");
        // Point apple at the same tip as zebra.
        git(dir, &["branch", "apple", "zebra"]);
        git(dir, &["checkout", "-q", "main"]);

        let tips = list_branch_tips(dir);
        // With only same-tip pair on main: apple base? zebra base?
        // apple (lex smaller) walks to main; zebra's base = apple (tip_shared).
        let all = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            true,
        )
        .unwrap();
        // Maximal chain: main ← apple ← zebra  OR  main ← apple  and zebra on apple.
        // Default listing wants multi-layer: main ← apple ← zebra.
        let stacks = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            false,
        )
        .unwrap();
        assert_eq!(stacks.stacks.len(), 1, "got: {:?}", stacks.stacks);
        let layers = &stacks.stacks[0].layers;
        assert_eq!(layers[0].branch, "apple");
        assert_eq!(layers[0].base, "main");
        assert!(layers[0].tip_shared);
        assert_eq!(layers[1].branch, "zebra");
        assert_eq!(layers[1].base, "apple");
        assert!(layers[1].tip_shared);
        assert_eq!(layers[1].ahead, 0);
        assert_eq!(layers[1].behind, 0);
        let _ = all;
    }

    #[test]
    fn walk_bound_marks_unresolved_when_ceiling_too_low() {
        // A linear feature branch several commits long with a walk
        // ceiling of 2: the first-parent chain is longer than 2 and
        // neither D's tip nor any other branch tip sits inside the
        // window → unresolved (never silently classified as based on D).
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        git(dir, &["checkout", "-q", "-b", "long"]);
        for i in 1..=5 {
            commit(
                dir,
                &format!("l{i}.txt"),
                &format!("{i}\n"),
                &format!("long {i}"),
            );
        }
        git(dir, &["checkout", "-q", "main"]);
        let tips = list_branch_tips(dir);
        let stacks = detect_stacks_within(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            true,
            2,
        )
        .unwrap();
        let long = stacks
            .stacks
            .iter()
            .flat_map(|s| s.layers.iter())
            .find(|l| l.branch == "long")
            .expect("long layer");
        assert!(long.unresolved, "expected unresolved, got {long:?}");
        assert!(long.base.is_empty());
    }

    #[test]
    fn layer_diff_of_b_shows_only_b_files() {
        let tmp = stack_fixture();
        let dir = tmp.path();
        let tips = list_branch_tips(dir);
        for s in detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            true,
        )
        .unwrap()
        .stacks
        {
            for l in s.layers {
                assert!(!l.unresolved, "{l:?}");
            }
        }

        let ld = layer_diff(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            &Revspec::parse("B").unwrap(),
        )
        .unwrap();
        assert_eq!(ld.base, "A");
        assert!(!ld.stale);
        let paths: Vec<&str> = ld.compare.files.iter().map(|f| f.path.as_str()).collect();
        assert!(
            paths.contains(&"b.txt"),
            "B layer-diff must include B's file: {paths:?}"
        );
        assert!(
            !paths.contains(&"a.txt"),
            "B layer-diff must NOT include A's file: {paths:?}"
        );
        assert!(
            !paths.contains(&"base.txt"),
            "B layer-diff must NOT include base: {paths:?}"
        );
    }

    #[test]
    fn stacks_sorted_by_first_layer_name() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        // Two independent two-layer stacks: main←y←y2 and main←x←x2
        git(dir, &["checkout", "-q", "-b", "y"]);
        commit(dir, "y.txt", "y\n", "y");
        git(dir, &["checkout", "-q", "-b", "y2"]);
        commit(dir, "y2.txt", "y2\n", "y2");
        git(dir, &["checkout", "-q", "main"]);
        git(dir, &["checkout", "-q", "-b", "x"]);
        commit(dir, "x.txt", "x\n", "x");
        git(dir, &["checkout", "-q", "-b", "x2"]);
        commit(dir, "x2.txt", "x2\n", "x2");
        git(dir, &["checkout", "-q", "main"]);

        let tips = list_branch_tips(dir);
        let stacks = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            Some("main"),
            false,
        )
        .unwrap();
        assert_eq!(stacks.stacks.len(), 2);
        assert_eq!(stacks.stacks[0].layers[0].branch, "x");
        assert_eq!(stacks.stacks[1].layers[0].branch, "y");
    }

    #[test]
    fn no_default_yields_empty() {
        let tmp = init_repo();
        let dir = tmp.path();
        commit(dir, "base.txt", "base\n", "base");
        let tips = list_branch_tips(dir);
        let stacks = detect_stacks(
            &crate::git::roots::WorkTreeRoot::user_clone(dir),
            &tips,
            None,
            true,
        )
        .unwrap();
        assert!(stacks.stacks.is_empty());
        assert!(stacks.default_branch.is_none());
    }
}

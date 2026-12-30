//! kb-session-work/1 — a pure, LLM-free, unscored grouping of sessions into
//! pieces of work by a FIXED ladder of named terms. Surfaced, never scored
//! (#11): no module under `sessions/` that ranks may name this module.
//!
//! The ladder is the wire contract: [`TERMS`] lists the six grouping
//! terms in the order edges are applied, and a group's `term` is the first
//! term that contributed an edge (`"alone"` when none did). There is no
//! score, rank, weight, confidence or relevance anywhere in this module:
//! groups are ordered by recency only (last activity, newest first).
//!
//! Inputs are the per-capture rows the route scans (newest capture per
//! session), plus slate-takeover edges derived from slate structure only, plus
//! which conversation a session is of ([`super::links`]): the ways of one, and
//! what it was handed over to, are one piece of work.
//! [`group_work`] is deterministic and independent of input order.

use std::collections::{BTreeMap, HashMap, HashSet};

/// The fixed ladder: term names in the order edges are applied. `term` of
/// a group is the first of these that contributed at least one edge.
pub const TERMS: [&str; 6] = ["tree", "segment", "link", "job", "slate_take", "cwd_time"];

/// Weak `cwd_time` links only join two singletons whose start follows the
/// previous one's end by at most this many seconds (inclusive).
pub const WORK_CWD_GAP_SECS: i64 = 1800;

/// A job ulid carried by more than this many logical sessions is not
/// trusted as a grouping signal: it adds no edges and is reported as a
/// skipped term instead. Exactly this many still joins.
pub const WORK_JOB_FANOUT_CAP: usize = 50;

/// Members surfaced per group; the full count still rides as
/// `members_total`.
pub const WORK_MEMBERS_CAP: usize = 25;

/// One scanned (newest-capture) session row, normalised for grouping.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkSession {
    pub kb: String,
    pub session_id: String,
    pub segment_of: Option<String>,
    pub root_session_id: Option<String>,
    pub parent_session_id: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub active_secs: i64,
    pub harness: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub job_ulids: Vec<String>,
}

/// One slate-takeover edge: session `from_session` handed its work to
/// session `to_session` (a `take` post replying to a `take`/`hand` post).
#[derive(Debug, Clone, PartialEq)]
pub struct TakeEdge {
    pub slug: String,
    pub from_session: String,
    pub to_session: String,
}

/// Which conversation a session is of. Two sessions of one conversation join,
/// whether or not the first one of it is in the window or saved at all.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkLink {
    /// By the id of its first part.
    pub session: String,
    pub conversation: String,
    /// A side question, or a way in which nothing was said yet, is no member of
    /// the conversation: while one of its members is in the window it is left
    /// out, and counted nowhere.
    pub member: bool,
}

/// One logical session inside a group: the row set of one
/// `(kb, segment_of or session_id)` node, surfaced as its earliest row.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkMember {
    pub kb: String,
    pub session_id: String,
    pub role: &'static str,
    pub via: &'static str,
    pub started_at: i64,
    pub ended_at: i64,
    pub harness: String,
    pub title: Option<String>,
}

/// The shape counts a group carries. `active_secs` sums non-child members
/// only (a parent's capture already includes its subagents' time, so
/// summing children would double-count).
#[derive(Debug, Clone, PartialEq)]
pub struct WorkCounts {
    pub logical_sessions: u32,
    pub subagents: u32,
    pub parts: u32,
    pub active_secs: i64,
}

/// One piece of work: a connected component of logical sessions joined by
/// the ladder's terms.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkGroup {
    /// `"{kb}:{logical_id}"` of the earliest member. Not a permalink: a
    /// wider scan window can change it.
    pub key: String,
    /// The first ladder term that contributed an edge, or `"alone"`.
    pub term: &'static str,
    /// Every ladder term that contributed at least one edge, ladder order.
    pub terms: Vec<&'static str>,
    pub members: Vec<WorkMember>,
    pub members_total: u32,
    pub counts: WorkCounts,
    pub started_at: i64,
    pub last_activity: i64,
}

/// A ladder term that was applied but skipped, with why.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedTerm {
    pub term: String,
    pub reason: String,
    pub detail: String,
}

/// The grouping output: recency-ordered groups plus any skipped terms.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkOutcome {
    pub groups: Vec<WorkGroup>,
    pub skipped: Vec<SkippedTerm>,
}

/// One logical session (union-find node): every row sharing
/// `(kb, segment_of or session_id)`.
#[derive(Debug, Clone)]
struct Node {
    kb: String,
    /// The logical id: `segment_of` when segmented, else `session_id`.
    id: String,
    rows: Vec<usize>,
    /// Node-level lineage: the earliest row's stamps win (rows agree in
    /// practice; a stale part's stamp must not split the node).
    root_session_id: Option<String>,
    parent_session_id: Option<String>,
    /// `cwd` of the earliest row — the weak `cwd_time` key.
    cwd: Option<String>,
    started_at: i64,
    ended_at: i64,
    active_secs: i64,
}

impl Node {
    fn parts(&self) -> u32 {
        self.rows.len() as u32
    }
    fn is_child(&self) -> bool {
        self.parent_session_id.is_some()
    }
}

/// The representative (earliest) row of a node, by `(started_at, session_id)`.
fn rep_row<'a>(node: &Node, rows: &[&'a WorkSession]) -> Option<&'a WorkSession> {
    node.rows
        .iter()
        .map(|&i| rows[i])
        .min_by(|a, b| (a.started_at, &a.session_id).cmp(&(b.started_at, &b.session_id)))
}

// The weak `cwd_time` phase links ONLY between singleton components
// (a single node with no strong edge), per the brief's step 3. The
// singleton check in the weak phase below is the entire candidacy
// predicate: lineage stamps and job-ulid presence are NOT additional
// bars. A unique ulid adds no edge (the job phase only unions when
// more than one node carries it) and a lone stamped child whose root
// is outside the window likewise gets no tree union, so excluding
// either from the weak chain would under-link against the brief.

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        let next = parent[x];
        parent[x] = parent[next];
        x = next;
    }
    x
}

fn union(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        // Keep the smaller index as root for determinism.
        if ra < rb {
            parent[rb] = ra;
        } else {
            parent[ra] = rb;
        }
    }
}

fn node_order(nodes: &[Node], a: usize, b: usize) -> std::cmp::Ordering {
    (nodes[a].started_at, &nodes[a].kb, &nodes[a].id).cmp(&(
        nodes[b].started_at,
        &nodes[b].kb,
        &nodes[b].id,
    ))
}

/// The member display order: `(started_at, kb, session_id)` where the
/// session id is the member's REPRESENTATIVE row id (what the wire
/// shows), per the brief's step 4. `node_order` orders by logical id
/// (`segment_of` for chains) and is used for the group key and the
/// internal weak-chain sequencing; the member list uses this one.
fn member_order(nodes: &[Node], rows: &[&WorkSession], a: usize, b: usize) -> std::cmp::Ordering {
    let ra = rep_row(&nodes[a], rows)
        .map(|r| r.session_id.as_str())
        .unwrap_or("");
    let rb = rep_row(&nodes[b], rows)
        .map(|r| r.session_id.as_str())
        .unwrap_or("");
    (nodes[a].started_at, &nodes[a].kb, ra).cmp(&(nodes[b].started_at, &nodes[b].kb, rb))
}

/// Group `sessions` into pieces of work. Deterministic: inputs are sorted
/// by `(started_at, kb, session_id)` first, so the output is identical for
/// any permutation of the inputs.
pub fn group_work(sessions: &[WorkSession], takes: &[TakeEdge], links: &[WorkLink]) -> WorkOutcome {
    let by_session: HashMap<&str, &WorkLink> =
        links.iter().map(|l| (l.session.as_str(), l)).collect();
    let link_of = |r: &WorkSession| {
        let id = r.segment_of.as_deref().unwrap_or(&r.session_id);
        by_session.get(id).copied()
    };
    let present: HashSet<&str> = sessions
        .iter()
        .filter_map(link_of)
        .filter(|l| l.member)
        .map(|l| l.conversation.as_str())
        .collect();
    let left_out = |r: &WorkSession| {
        link_of(r).is_some_and(|l| !l.member && present.contains(l.conversation.as_str()))
    };

    // Canonical order first: every later iteration is then input-order
    // independent.
    let mut rows: Vec<&WorkSession> = sessions.iter().filter(|r| !left_out(r)).collect();
    rows.sort_by(|a, b| {
        (a.started_at, &a.kb, &a.session_id).cmp(&(b.started_at, &b.kb, &b.session_id))
    });

    // --- step 1: fold rows into logical-session nodes -------------------
    let mut nodes: Vec<Node> = Vec::new();
    let mut node_index: HashMap<(String, String), usize> = HashMap::new();
    for (idx, r) in rows.iter().enumerate() {
        let logical = r.segment_of.clone().unwrap_or_else(|| r.session_id.clone());
        let key = (r.kb.clone(), logical.clone());
        if let Some(&ni) = node_index.get(&key) {
            let node = &mut nodes[ni];
            node.rows.push(idx);
            node.started_at = node.started_at.min(r.started_at);
            node.ended_at = node.ended_at.max(r.ended_at);
            node.active_secs = node.active_secs.saturating_add(r.active_secs);
            if node.root_session_id.is_none() {
                node.root_session_id = r.root_session_id.clone();
            }
            if node.parent_session_id.is_none() {
                node.parent_session_id = r.parent_session_id.clone();
            }
        } else {
            node_index.insert(key, nodes.len());
            nodes.push(Node {
                kb: r.kb.clone(),
                id: logical,
                rows: vec![idx],
                root_session_id: r.root_session_id.clone(),
                parent_session_id: r.parent_session_id.clone(),
                cwd: r.cwd.clone(),
                started_at: r.started_at,
                ended_at: r.ended_at,
                active_secs: r.active_secs,
            });
        }
    }

    let mut parent: Vec<usize> = (0..nodes.len()).collect();
    let mut skipped: Vec<SkippedTerm> = Vec::new();

    // --- step 2a: tree ---------------------------------------------------
    // Every node whose row carries a root unions to the node
    // `(kb, root)` when that root's capture is in the window. Children of
    // a root outside the window union to each other through the shared
    // root id, so the orphan tree is still one piece of work.
    {
        let mut root_groups: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            if let Some(root) = &node.root_session_id {
                root_groups
                    .entry((node.kb.clone(), root.clone()))
                    .or_default()
                    .push(i);
            }
        }
        for (i, node) in nodes.iter().enumerate() {
            if let Some(root) = &node.root_session_id {
                if let Some(&ri) = node_index.get(&(node.kb.clone(), root.clone())) {
                    union(&mut parent, i, ri);
                }
            }
        }
        for (key, members) in root_groups.iter() {
            if !node_index.contains_key(key) && members.len() > 1 {
                let first = members[0];
                for &other in &members[1..] {
                    union(&mut parent, first, other);
                }
            }
        }
    }

    // --- step 2b: link ---------------------------------------------------
    // The sessions of one conversation join, by its name: the one the others
    // came from can lie outside the window, or be deleted.
    let conversations: Vec<Option<&str>> = nodes
        .iter()
        .map(|n| {
            by_session
                .get(n.id.as_str())
                .map(|l| l.conversation.as_str())
        })
        .collect();
    {
        let mut first: HashMap<&str, usize> = HashMap::new();
        for (i, conversation) in conversations.iter().enumerate() {
            let Some(conversation) = *conversation else {
                continue;
            };
            let &mut at = first.entry(conversation).or_insert(i);
            union(&mut parent, at, i);
        }
    }

    // --- step 2c: job ----------------------------------------------------
    // Nodes sharing a job ulid join. A ulid carried by more than
    // `WORK_JOB_FANOUT_CAP` nodes adds no edges and is skipped instead.
    {
        let mut by_ulid: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, node) in nodes.iter().enumerate() {
            let mut seen: HashSet<&str> = HashSet::new();
            for &ri in &node.rows {
                for ulid in &rows[ri].job_ulids {
                    if seen.insert(ulid.as_str()) {
                        by_ulid.entry(ulid.clone()).or_default().push(i);
                    }
                }
            }
        }
        for (ulid, members) in by_ulid.iter() {
            if members.len() > WORK_JOB_FANOUT_CAP {
                skipped.push(SkippedTerm {
                    term: "job".to_string(),
                    reason: "fanout_cap".to_string(),
                    detail: format!("{ulid} on {} sessions", members.len()),
                });
                continue;
            }
            if members.len() > 1 {
                let first = members[0];
                for &other in &members[1..] {
                    union(&mut parent, first, other);
                }
            }
        }
    }

    // --- step 2d: slate_take ---------------------------------------------
    // An edge joins only when BOTH session ids resolve to a node. Either
    // a row `session_id` or a row `segment_of` resolves, so a takeover
    // onto a chain resolves to its logical node.
    let resolve = resolve_map(&rows, &node_index);
    {
        let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();
        for edge in takes {
            for cand_kb in node_index
                .keys()
                .map(|(kb, _)| kb.clone())
                .collect::<HashSet<_>>()
            {
                let Some(&a) = resolve.get(&(&cand_kb, edge.from_session.as_str())) else {
                    continue;
                };
                let Some(&b) = resolve.get(&(&cand_kb, edge.to_session.as_str())) else {
                    continue;
                };
                if a == b {
                    continue;
                }
                if seen_edges.insert((a.min(b), a.max(b))) {
                    union(&mut parent, a, b);
                }
            }
        }
    }

    // --- step 3: cwd_time (weak, last) -----------------------------------
    // Only between groups that are a single node with no strong edge:
    // same non-empty cwd and a start that follows the previous end by
    // 0..=WORK_CWD_GAP_SECS, chained in time order over adjacent pairs.
    // Snapshot the component sizes now (before any cwd union) so the
    // mutability of `parent` is simple.
    let comp_sizes: HashMap<usize, usize> = {
        let mut comps: HashMap<usize, usize> = HashMap::new();
        for i in 0..nodes.len() {
            *comps.entry(find(&mut parent, i)).or_insert(0) += 1;
        }
        comps
    };
    {
        let mut by_cwd: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, node) in nodes.iter().enumerate() {
            let root = find(&mut parent, i);
            if comp_sizes.get(&root).copied().unwrap_or(0) != 1 {
                continue;
            }
            // No stamp/ulid bar: a singleton with no strong edge is a
            // candidate regardless of lineage stamps or a unique ulid
            // (brief step 3).
            if let Some(cwd) = node.cwd.clone() {
                if !cwd.is_empty() {
                    by_cwd.entry(cwd).or_default().push(i);
                }
            }
        }
        for (_cwd, members) in by_cwd.iter() {
            let mut seq: Vec<usize> = members.clone();
            seq.sort_by(|&a, &b| node_order(&nodes, a, b));
            for pair in seq.windows(2) {
                let (prev, next) = (pair[0], pair[1]);
                let gap = nodes[next].started_at - nodes[prev].ended_at;
                if (0..=WORK_CWD_GAP_SECS).contains(&gap) {
                    union(&mut parent, prev, next);
                }
            }
        }
    }

    // --- step 4: build groups --------------------------------------------
    let mut comps: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..nodes.len() {
        comps.entry(find(&mut parent, i)).or_default().push(i);
    }

    let mut groups: Vec<WorkGroup> = Vec::new();
    for (_root, members) in comps.iter() {
        // Which terms contributed an edge inside this component? The same
        // predicates as the strong phases, evaluated per component.
        let terms = component_terms(
            members,
            &nodes,
            &rows,
            &node_index,
            &resolve,
            &conversations,
            takes,
        );
        let term = terms.first().copied().unwrap_or("alone");

        let mut members = members.clone();
        members.sort_by(|&a, &b| member_order(&nodes, &rows, a, b));
        // Root first: a node whose logical id is one of the component's
        // root ids leads the member list.
        let root_ids: HashSet<(String, String)> = members
            .iter()
            .filter_map(|&i| {
                nodes[i]
                    .root_session_id
                    .clone()
                    .map(|r| (nodes[i].kb.clone(), r))
            })
            .filter(|(kb, root)| {
                node_index
                    .get(&(kb.clone(), root.clone()))
                    .is_some_and(|&ri| members.contains(&ri))
            })
            .collect();
        if let Some(pos) = members
            .iter()
            .position(|&i| root_ids.contains(&(nodes[i].kb.clone(), nodes[i].id.clone())))
        {
            let first = members.remove(pos);
            members.insert(0, first);
        }

        let members_total = members.len() as u32;
        let started_at = members
            .iter()
            .map(|&i| nodes[i].started_at)
            .min()
            .unwrap_or(0);
        let last_activity = members
            .iter()
            .map(|&i| nodes[i].ended_at)
            .max()
            .unwrap_or(0);
        let counts = WorkCounts {
            logical_sessions: members.len() as u32,
            subagents: members.iter().filter(|&&i| nodes[i].is_child()).count() as u32,
            parts: members.iter().map(|&i| nodes[i].parts()).sum(),
            active_secs: members
                .iter()
                .filter(|&&i| !nodes[i].is_child())
                .map(|&i| nodes[i].active_secs)
                .sum(),
        };

        let shown: Vec<WorkMember> = members
            .iter()
            .take(WORK_MEMBERS_CAP)
            .map(|&i| {
                let node = &nodes[i];
                let (role, via) = if term == "alone" {
                    // No edge contributed, so `via` stays `alone`, but a
                    // lone child is still a child: its parent stamp is
                    // the role source (brief tree role rule).
                    let role = if node.is_child() { "child" } else { "member" };
                    (role, "alone")
                } else if node.is_child() {
                    ("child", "tree")
                } else if root_ids.contains(&(node.kb.clone(), node.id.clone())) {
                    ("root", "tree")
                } else {
                    ("member", term)
                };
                let rep = rep_row(node, &rows);
                WorkMember {
                    kb: node.kb.clone(),
                    session_id: rep
                        .map(|r| r.session_id.clone())
                        .unwrap_or_else(|| node.id.clone()),
                    role,
                    via,
                    started_at: node.started_at,
                    ended_at: node.ended_at,
                    harness: rep.map(|r| r.harness.clone()).unwrap_or_default(),
                    title: rep.and_then(|r| r.title.clone()),
                }
            })
            .collect();

        let earliest = members
            .iter()
            .min_by(|&&a, &&b| node_order(&nodes, a, b))
            .map(|&i| &nodes[i])
            .unwrap();
        let key = format!("{}:{}", earliest.kb, earliest.id);

        groups.push(WorkGroup {
            key,
            term,
            terms,
            members: shown,
            members_total,
            counts,
            started_at,
            last_activity,
        });
    }

    // --- step 5: recency order only ---------------------------------------
    groups.sort_by(|a, b| {
        b.last_activity
            .cmp(&a.last_activity)
            .then_with(|| a.key.cmp(&b.key))
    });

    WorkOutcome { groups, skipped }
}

/// Map every (kb, session id / segment_of) spelling to its node.
fn resolve_map<'a>(
    rows: &[&'a WorkSession],
    node_index: &HashMap<(String, String), usize>,
) -> HashMap<(&'a str, &'a str), usize> {
    let mut resolve: HashMap<(&str, &str), usize> = HashMap::new();
    for r in rows {
        let ni = node_index[&(
            r.kb.clone(),
            r.segment_of.clone().unwrap_or_else(|| r.session_id.clone()),
        )];
        resolve
            .entry((r.kb.as_str(), r.session_id.as_str()))
            .or_insert(ni);
        if let Some(of) = &r.segment_of {
            resolve.entry((r.kb.as_str(), of.as_str())).or_insert(ni);
        }
    }
    resolve
}

/// The ladder terms that contributed at least one edge inside one
/// component, in ladder order.
fn component_terms(
    members: &[usize],
    nodes: &[Node],
    rows: &[&WorkSession],
    node_index: &HashMap<(String, String), usize>,
    resolve: &HashMap<(&str, &str), usize>,
    conversations: &[Option<&str>],
    takes: &[TakeEdge],
) -> Vec<&'static str> {
    let mut terms: Vec<&'static str> = Vec::new();
    let member_set: HashSet<usize> = members.iter().copied().collect();

    // tree: a member's root node is also a member (or 2+ members share an
    // out-of-window root).
    {
        let mut shared_root: HashMap<(String, String), usize> = HashMap::new();
        let mut tree = false;
        for &i in members {
            if let Some(root) = &nodes[i].root_session_id {
                let key = (nodes[i].kb.clone(), root.clone());
                *shared_root.entry(key.clone()).or_insert(0) += 1;
                if let Some(&ri) = node_index.get(&key) {
                    if member_set.contains(&ri) {
                        tree = true;
                    }
                }
            }
        }
        if tree || shared_root.values().any(|&c| c > 1) {
            terms.push(TERMS[0]);
        }
    }

    // segment: some member node has more than one part.
    if members.iter().any(|&i| nodes[i].parts() > 1) {
        terms.push(TERMS[1]);
    }

    // link: two members are of one conversation.
    {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut named = members.iter().filter_map(|&i| conversations[i]);
        if named.any(|c| !seen.insert(c)) {
            terms.push(TERMS[2]);
        }
    }

    // job: two members share a ulid that step 2c actually joined with.
    // A ulid carried by more than WORK_JOB_FANOUT_CAP nodes added no
    // edges there (it is a skipped term), so crediting it here would
    // over-report — the same cap, applied to global carrier counts,
    // regardless of how the component was otherwise joined.
    {
        let mut global: HashMap<&str, usize> = HashMap::new();
        for node in nodes {
            let mut seen: HashSet<&str> = HashSet::new();
            for &ri in &node.rows {
                for ulid in &rows[ri].job_ulids {
                    if seen.insert(ulid.as_str()) {
                        *global.entry(ulid.as_str()).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut ulid_nodes: HashMap<&str, usize> = HashMap::new();
        let mut job = false;
        for &i in members {
            let mut seen: HashSet<&str> = HashSet::new();
            for &ri in &nodes[i].rows {
                for ulid in &rows[ri].job_ulids {
                    if !seen.insert(ulid.as_str()) {
                        continue;
                    }
                    if global.get(ulid.as_str()).copied().unwrap_or(0) > WORK_JOB_FANOUT_CAP {
                        continue;
                    }
                    if let Some(&prev) = ulid_nodes.get(ulid.as_str()) {
                        if prev != i {
                            job = true;
                        }
                    } else {
                        ulid_nodes.insert(ulid.as_str(), i);
                    }
                }
            }
        }
        if job {
            terms.push(TERMS[3]);
        }
    }

    // slate_take: a take edge between two members.
    {
        let mut take = false;
        'outer: for edge in takes {
            for cand_kb in node_index
                .keys()
                .map(|(kb, _)| kb.clone())
                .collect::<HashSet<_>>()
            {
                let (Some(&a), Some(&b)) = (
                    resolve.get(&(&cand_kb, edge.from_session.as_str())),
                    resolve.get(&(&cand_kb, edge.to_session.as_str())),
                ) else {
                    continue;
                };
                if a != b && member_set.contains(&a) && member_set.contains(&b) {
                    take = true;
                    break 'outer;
                }
            }
        }
        if take {
            terms.push(TERMS[4]);
        }
    }

    // cwd_time: 2+ candidate members chained weakly. `cwd_time` never
    // attaches to a group with a strong edge (the weak phase only runs
    // over singleton components), so it is credited only when no strong
    // term landed inside this component. `segment` is a fold (step 1),
    // not an edge, so it does not block attribution: two segment chains
    // joined only by the weak phase attribute as [segment, cwd_time].
    let has_strong = [0, 2, 3, 4].iter().any(|&i| terms.contains(&TERMS[i]));
    if !has_strong && members.len() > 1 {
        let mut seq: Vec<usize> = members.to_vec();
        seq.sort_by(|&a, &b| node_order(nodes, a, b));
        let mut chained = false;
        for pair in seq.windows(2) {
            let (prev, next) = (pair[0], pair[1]);
            if let (Some(pc), Some(nc)) = (&nodes[prev].cwd, &nodes[next].cwd) {
                if !pc.is_empty() && pc == nc {
                    let gap = nodes[next].started_at - nodes[prev].ended_at;
                    if (0..=WORK_CWD_GAP_SECS).contains(&gap) {
                        chained = true;
                        break;
                    }
                }
            }
        }
        if chained {
            terms.push(TERMS[5]);
        }
    }

    terms
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(kb: &str, session_id: &str, started_at: i64, ended_at: i64) -> WorkSession {
        WorkSession {
            kb: kb.to_string(),
            session_id: session_id.to_string(),
            segment_of: None,
            root_session_id: None,
            parent_session_id: None,
            started_at,
            ended_at,
            active_secs: ended_at - started_at,
            harness: "omp".to_string(),
            cwd: Some("/w/x".to_string()),
            title: None,
            job_ulids: Vec::new(),
        }
    }

    #[test]
    fn ladder_order_is_the_wire_contract() {
        assert_eq!(
            TERMS,
            ["tree", "segment", "link", "job", "slate_take", "cwd_time"]
        );
        assert_eq!(WORK_CWD_GAP_SECS, 1800);
        assert_eq!(WORK_JOB_FANOUT_CAP, 50);
        assert_eq!(WORK_MEMBERS_CAP, 25);
    }

    #[test]
    fn tree_groups_children_under_their_root_even_when_the_root_is_outside_the_window() {
        let mut a = ws("smoke", "child-a", 100, 200);
        a.root_session_id = Some("root-x".to_string());
        a.parent_session_id = Some("root-x".to_string());
        let mut b = ws("smoke", "child-b", 150, 250);
        b.root_session_id = Some("root-x".to_string());
        b.parent_session_id = Some("root-x".to_string());
        let out = group_work(&[a, b], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!(g.term, "tree");
        assert_eq!(g.terms, vec!["tree"]);
        assert_eq!(g.members_total, 2);
        // The missing root is not a member; the key uses the earliest
        // member (child-a).
        assert_eq!(g.key, "smoke:child-a");
        assert!(g.members.iter().all(|m| m.role == "child"));
    }

    #[test]
    fn tree_group_with_root_present_lists_the_root_first() {
        let root = ws("smoke", "root-x", 50, 500);
        let mut a = ws("smoke", "child-a", 100, 200);
        a.root_session_id = Some("root-x".to_string());
        a.parent_session_id = Some("root-x".to_string());
        let mut b = ws("smoke", "child-b", 150, 250);
        b.root_session_id = Some("root-x".to_string());
        b.parent_session_id = Some("root-x".to_string());
        let out = group_work(&[a, b, root], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!(g.key, "smoke:root-x");
        assert_eq!(g.members[0].session_id, "root-x");
        assert_eq!(g.members[0].role, "root");
        assert_eq!(g.members_total, 3);
        assert_eq!(g.counts.logical_sessions, 3);
        assert_eq!(g.counts.subagents, 2);
    }

    #[test]
    fn segment_parts_are_one_logical_session() {
        let mut p1 = ws("smoke", "x-p01", 100, 200);
        p1.segment_of = Some("x".to_string());
        let mut p2 = ws("smoke", "x-p02", 300, 450);
        p2.segment_of = Some("x".to_string());
        let out = group_work(&[p1, p2], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!(g.counts.logical_sessions, 1);
        assert_eq!(g.counts.parts, 2);
        assert_eq!(g.counts.active_secs, 250);
        assert!(g.terms.contains(&"segment"), "{g:?}");
    }

    #[test]
    fn job_joins_nodes_sharing_a_ulid_and_skips_a_ulid_over_the_fanout_cap() {
        let mut a = ws("smoke", "a", 100, 200);
        a.job_ulids = vec!["ulid-1".to_string()];
        let mut b = ws("smoke", "b", 300, 400);
        b.job_ulids = vec!["ulid-1".to_string()];
        let out = group_work(&[a, b], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "job");

        // 51 carriers: no edges, one SkippedTerm.
        let mut many = Vec::new();
        for i in 0..51 {
            let mut s = ws("smoke", &format!("s{i}"), 100 + i as i64, 200 + i as i64);
            s.job_ulids = vec!["ulid-big".to_string()];
            many.push(s);
        }
        let out = group_work(&many, &[], &[]);
        assert!(out
            .skipped
            .iter()
            .any(|s| s.term == "job" && s.reason == "fanout_cap"));
        assert!(out.groups.iter().all(|g| g.term != "job"), "{out:?}");

        // Exactly 50 still joins.
        let mut fifty = Vec::new();
        for i in 0..50 {
            let mut s = ws("smoke", &format!("t{i}"), 100 + i as i64, 200 + i as i64);
            s.job_ulids = vec!["ulid-50".to_string()];
            fifty.push(s);
        }
        let out = group_work(&fifty, &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "job");
        assert!(out.skipped.is_empty());
    }

    #[test]
    fn slate_take_edge_joins_only_resolvable_distinct_sessions() {
        let a = ws("smoke", "a", 100, 200);
        let b = ws("smoke", "b", 300, 400);
        let takes = vec![
            TakeEdge {
                slug: "s".into(),
                from_session: "a".into(),
                to_session: "b".into(),
            },
            TakeEdge {
                slug: "s".into(),
                from_session: "a".into(),
                to_session: "a".into(),
            },
            TakeEdge {
                slug: "s".into(),
                from_session: "a".into(),
                to_session: "unknown".into(),
            },
        ];
        let out = group_work(&[a, b.clone()], &takes, &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "slate_take");

        // An edge naming a segment chain's raw id resolves to its node.
        let mut p1 = ws("smoke", "x-p01", 0, 100);
        p1.segment_of = Some("x".to_string());
        let edges = vec![TakeEdge {
            slug: "s".into(),
            from_session: "x".into(),
            to_session: "b".into(),
        }];
        let out = group_work(&[p1, b], &edges, &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].counts.logical_sessions, 2);
        assert_eq!(out.groups[0].terms, vec!["slate_take"]);
    }

    #[test]
    fn cwd_time_links_only_singletons_within_the_gap() {
        let a = ws("smoke", "a", 1000, 1100);
        let b = ws("smoke", "b", 2900, 3000); // gap exactly 1800
        let out = group_work(&[a.clone(), b.clone()], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "cwd_time");

        let c = ws("smoke", "c", 2901, 3000); // gap 1801
        let out = group_work(&[a.clone(), c.clone()], &[], &[]);
        assert_eq!(out.groups.len(), 2);

        let d = ws("smoke", "d", 1050, 1200); // overlap
        let out = group_work(&[a.clone(), d.clone()], &[], &[]);
        assert_eq!(out.groups.len(), 2);

        let mut e = ws("smoke", "e", 1900, 2000);
        e.cwd = Some("/w/other".to_string());
        let out = group_work(&[a.clone(), e.clone()], &[], &[]);
        assert_eq!(out.groups.len(), 2);

        let mut f = ws("smoke", "f", 1900, 2000);
        f.cwd = Some(String::new());
        let out = group_work(&[a.clone(), f], &[], &[]);
        assert_eq!(out.groups.len(), 2);

        // 60 s after a TREE group: the tree group is not a singleton.
        let root = ws("smoke", "root-x", 1000, 1100);
        let mut child = ws("smoke", "child-a", 1000, 1100);
        child.root_session_id = Some("root-x".to_string());
        child.parent_session_id = Some("root-x".to_string());
        let late = ws("smoke", "late", 1160, 1200);
        let out = group_work(&[root, child, late], &[], &[]);
        assert_eq!(out.groups.len(), 2, "{out:?}");
    }

    #[test]
    fn group_work_is_independent_of_input_order() {
        let mut root = ws("smoke", "root-x", 0, 1000);
        root.title = Some("Root".to_string());
        let mut child = ws("smoke", "child-a", 100, 200);
        child.root_session_id = Some("root-x".to_string());
        child.parent_session_id = Some("root-x".to_string());
        let mut p1 = ws("smoke", "x-p01", 50, 60);
        p1.segment_of = Some("x".to_string());
        let mut p2 = ws("smoke", "x-p02", 70, 80);
        p2.segment_of = Some("x".to_string());
        let mut j1 = ws("smoke", "j1", 200, 210);
        j1.job_ulids = vec!["ulid-1".to_string()];
        let mut j2 = ws("smoke", "j2", 220, 230);
        j2.job_ulids = vec!["ulid-1".to_string()];
        let takes = vec![TakeEdge {
            slug: "s".into(),
            from_session: "j1".into(),
            to_session: "x".into(),
        }];
        let base = vec![root, child, p1, p2, j1, j2];
        let expected = group_work(&base, &takes, &[]);
        // Every rotation plus the reverse.
        for shift in 0..base.len() {
            let rotated: Vec<WorkSession> = base
                .iter()
                .cycle()
                .skip(shift)
                .take(base.len())
                .cloned()
                .collect();
            assert_eq!(
                group_work(&rotated, &takes, &[]),
                expected,
                "rotation {shift}"
            );
        }
        let mut reversed = base.clone();
        reversed.reverse();
        assert_eq!(group_work(&reversed, &takes, &[]), expected, "reverse");
    }

    #[test]
    fn child_active_secs_are_not_summed_into_the_group() {
        let root = ws("smoke", "root-x", 0, 100);
        let mut sessions = vec![root];
        for i in 0..5 {
            let mut c = ws("smoke", &format!("child-{i}"), i, i + 100);
            c.root_session_id = Some("root-x".to_string());
            c.parent_session_id = Some("root-x".to_string());
            c.active_secs = 100;
            sessions.push(c);
        }
        let out = group_work(&sessions, &[], &[]);
        assert_eq!(out.groups.len(), 1);
        assert_eq!(out.groups[0].counts.subagents, 5);
        assert_eq!(out.groups[0].counts.active_secs, 100);
    }

    #[test]
    fn members_are_capped_and_totalled() {
        let root = ws("smoke", "root-x", 0, 9000);
        let mut sessions = vec![root];
        for i in 0..60 {
            let mut c = ws("smoke", &format!("child-{i:02}"), i + 1, i + 2);
            c.root_session_id = Some("root-x".to_string());
            c.parent_session_id = Some("root-x".to_string());
            sessions.push(c);
        }
        let out = group_work(&sessions, &[], &[]);
        assert_eq!(out.groups.len(), 1);
        let g = &out.groups[0];
        assert_eq!(g.members.len(), WORK_MEMBERS_CAP);
        assert_eq!(g.members_total, 61);
        assert_eq!(g.members[0].session_id, "root-x");
    }

    #[test]
    fn groups_are_ordered_by_recency_then_key() {
        let a = ws("smoke", "a", 0, 100);
        let b = ws("smoke", "b", 0, 500);
        let c = ws("smoke", "c", 0, 500);
        let out = group_work(&[a, b, c], &[], &[]);
        // b and c share last_activity 500: key ascending breaks the tie.
        assert_eq!(out.groups[0].key, "smoke:b");
        assert_eq!(out.groups[1].key, "smoke:c");
        assert_eq!(out.groups[2].key, "smoke:a");
    }
    #[test]
    fn capped_ulid_overlapping_tree_does_not_report_job() {
        // 51 carriers of one ulid: step 2c adds no job edges (fanout cap),
        // so attribution must not credit `job` even where two carriers are
        // also joined by a tree edge.
        let mut root = ws("smoke", "root-x", 50, 500);
        root.job_ulids = vec!["ulid-big".to_string()];
        let mut child = ws("smoke", "child-a", 100, 200);
        child.root_session_id = Some("root-x".to_string());
        child.parent_session_id = Some("root-x".to_string());
        child.job_ulids = vec!["ulid-big".to_string()];
        let mut sessions = vec![root, child];
        for i in 0..49 {
            let mut s = ws("smoke", &format!("s{i}"), 100 + i as i64, 200 + i as i64);
            s.job_ulids = vec!["ulid-big".to_string()];
            sessions.push(s);
        }
        let out = group_work(&sessions, &[], &[]);
        assert!(
            out.skipped
                .iter()
                .any(|s| s.term == "job" && s.reason == "fanout_cap"),
            "{out:?}"
        );
        let tree_groups: Vec<&WorkGroup> = out.groups.iter().filter(|g| g.term == "tree").collect();
        assert_eq!(tree_groups.len(), 1, "{out:?}");
        assert_eq!(tree_groups[0].terms, vec!["tree"]);
        assert_eq!(tree_groups[0].term, "tree");
        assert!(
            out.groups.iter().all(|g| !g.terms.contains(&"job")),
            "{out:?}"
        );
    }

    #[test]
    fn segment_chains_joined_by_cwd_time_report_both_terms() {
        // `segment` is a fold, not an edge: two chains joined only by the
        // weak phase attribute [segment, cwd_time], ladder order.
        let mut x1 = ws("smoke", "x-p01", 1000, 1100);
        x1.segment_of = Some("x".to_string());
        let mut x2 = ws("smoke", "x-p02", 1120, 1200);
        x2.segment_of = Some("x".to_string());
        let mut y1 = ws("smoke", "y-p01", 1500, 1600);
        y1.segment_of = Some("y".to_string());
        let mut y2 = ws("smoke", "y-p02", 1620, 1700);
        y2.segment_of = Some("y".to_string());
        let out = group_work(&[x1, x2, y1, y2], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].terms, vec!["segment", "cwd_time"], "{out:?}");
        assert_eq!(out.groups[0].term, "segment");
    }

    #[test]
    fn lone_orphan_child_is_alone_but_keeps_child_role() {
        let mut lone = ws("smoke", "only-child", 100, 200);
        lone.root_session_id = Some("root-x".to_string());
        lone.parent_session_id = Some("root-x".to_string());
        let out = group_work(&[lone], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!(g.term, "alone");
        assert_eq!(g.terms, Vec::<&str>::new());
        // The parent stamp is the role source even when no edge landed:
        // role=child, via=alone.
        assert_eq!(g.members[0].role, "child");
        assert_eq!(g.members[0].via, "alone");
        // The lineage stamp still counts as a subagent.
        assert_eq!(g.counts.subagents, 1);
    }

    #[test]
    fn lone_stamped_node_joins_cwd_time() {
        // Brief step 3: candidacy is "single node with no strong edge"
        // only. A lone stamped child whose root is outside the window
        // contributed no strong edge, so it joins the weak chain.
        let mut lone = ws("smoke", "lone", 1000, 1100);
        lone.root_session_id = Some("root-x".to_string());
        lone.parent_session_id = Some("root-x".to_string());
        let near = ws("smoke", "near", 1200, 1300);
        let out = group_work(&[lone, near], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!(g.term, "cwd_time");
        assert_eq!(g.members_total, 2);
    }

    #[test]
    fn unique_ulid_node_joins_cwd_time() {
        // A unique ulid adds no edge (the job phase unions only when
        // more than one node carries it), so the node is a singleton
        // with no strong edge and joins the weak chain.
        let mut one = ws("smoke", "one", 1000, 1100);
        one.job_ulids = vec!["ulid-unique".to_string()];
        let near = ws("smoke", "near", 1200, 1300);
        let out = group_work(&[one, near], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "cwd_time", "{out:?}");
    }

    #[test]
    fn members_sort_by_rep_session_id_not_logical_id() {
        // Chain `b` (rep `b-p01`) vs peer `b-p00` at equal
        // started_at/kb: the member list orders by the displayed
        // (rep) session id, so `b-p00` precedes `b-p01`. Group them
        // with a shared job ulid so ordering (not the weak chain)
        // decides.
        let mut b1 = ws("smoke", "b-p01", 1000, 1100);
        b1.segment_of = Some("b".to_string());
        b1.job_ulids = vec!["ulid-share".to_string()];
        let mut b2 = ws("smoke", "b-p02", 1050, 1150);
        b2.segment_of = Some("b".to_string());
        b2.job_ulids = vec!["ulid-share".to_string()];
        let mut peer = ws("smoke", "b-p00", 1000, 1100);
        peer.job_ulids = vec!["ulid-share".to_string()];
        // Input order is deliberately shuffled.
        let out = group_work(&[b1, b2, peer], &[], &[]);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let ids: Vec<&str> = out.groups[0]
            .members
            .iter()
            .map(|m| m.session_id.as_str())
            .collect();
        // The `b` chain is ONE logical member surfaced as its earliest
        // row (`b-p01`); `b-p02` is a later part of that same node.
        assert_eq!(ids, ["b-p00", "b-p01"], "{out:?}");
    }

    fn link(session: &str, conversation: &str) -> WorkLink {
        WorkLink {
            session: session.to_string(),
            conversation: conversation.to_string(),
            member: true,
        }
    }

    #[test]
    fn a_handover_and_a_way_are_one_piece_of_work_in_any_order() {
        let first = ws("smoke", "first", 1_000, 2_000);
        let way = ws("smoke", "way", 1_000, 9_000);
        let mut handed = ws("smoke", "handed", 20_000, 30_000);
        handed.cwd = Some("/w/other".to_string());
        let alone = ws("smoke", "alone", 90_000, 90_100);
        let links = [
            link("first", "first"),
            link("way", "first"),
            link("handed", "first"),
        ];
        let base = [first, way, handed, alone];
        let expected = group_work(&base, &[], &links);
        assert_eq!(expected.groups.len(), 2, "{expected:?}");
        let g = &expected.groups[1];
        assert_eq!((g.term, g.members_total), ("link", 3));
        assert_eq!(g.terms, ["link"]);
        assert!(g.members.iter().all(|m| m.via == "link"));
        for shift in 0..base.len() {
            let mut turned = base.to_vec();
            turned.rotate_left(shift);
            assert_eq!(group_work(&turned, &[], &links), expected, "{shift}");
            turned.reverse();
            assert_eq!(group_work(&turned, &[], &links), expected, "{shift}");
        }
        // Without the links they are three pieces.
        assert_eq!(group_work(&base, &[], &[]).groups.len(), 4);
    }

    #[test]
    fn ways_stay_together_when_the_first_one_is_not_there() {
        let mut b = ws("smoke", "b", 1_000, 2_000);
        b.segment_of = Some("long".to_string());
        let c = ws("other-kb", "c", 1_500, 9_000);
        let links = [link("long", "gone"), link("c", "gone")];
        let out = group_work(&[b, c], &[], &links);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        assert_eq!(out.groups[0].term, "link");
    }

    #[test]
    fn a_side_question_and_an_empty_way_are_no_members() {
        let first = ws("smoke", "first", 1_000, 2_000);
        let aside = ws("smoke", "aside", 1_000, 1_900);
        let mut no_member = link("aside", "first");
        no_member.member = false;
        let links = [link("first", "first"), no_member];
        let out = group_work(&[aside.clone(), first], &[], &links);
        assert_eq!(out.groups.len(), 1, "{out:?}");
        let g = &out.groups[0];
        assert_eq!((g.term, g.members_total), ("alone", 1));
        assert_eq!(g.counts.logical_sessions, 1);
        assert_eq!(g.counts.active_secs, 1_000);
        // With nothing of its conversation there it stays, or it would be gone.
        let out = group_work(&[aside], &[], &links);
        assert_eq!(out.groups.len(), 1);
    }

    // invariant:11 work grouping is surfaced, never scored
    #[test]
    fn no_ranking_module_reads_session_work() {
        const RANKERS: &[(&str, &str)] = &[
            ("memory.rs", include_str!("../memory.rs")),
            ("fusion.rs", include_str!("../fusion.rs")),
            ("resurface.rs", include_str!("../resurface.rs")),
            ("triage.rs", include_str!("../triage.rs")),
            ("query.rs", include_str!("../query.rs")),
            ("sessions/projects.rs", include_str!("projects.rs")),
        ];
        for (name, src) in RANKERS {
            for needle in ["work::", "WorkGroup", "group_work", "kb-session-work"] {
                assert!(
                    !src.contains(needle),
                    "{name} names `{needle}` -- session work grouping is SURFACED, NEVER SCORED \
                     (the kb-session-work/1 #11 amendment): it may be rendered beside a row, never folded \
                     into a rank, a sort key or a filter"
                );
            }
        }
    }
}

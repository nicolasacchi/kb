//! What a rotation keeps on the board.
//!
//! A rotation archives the whole ledger and starts a new one. What is still
//! in play goes into the new ledger too, under the number, id, time and
//! author it had: `#n` still names the same post after the rotation. The
//! archive keeps every original line, so a carried line is a COPY and says so
//! ([`Post::carried`]); a reader that spans generations skips those lines.
//!
//! Pure like the rest of the engine: the files are the daemon's business.

use super::*;
use std::cmp::Reverse;

/// Half the caps, so a rotation always leaves real room for new posts.
pub const CARRY_MAX_POSTS: usize = LEDGER_MAX_POSTS / 2;
pub const CARRY_MAX_BYTES: usize = LEDGER_MAX_BYTES / 2;

/// Older version numbers one carried post remembers, the newest ones.
const CARRIED_VERSIONS_MAX: usize = 64;

/// The mark on a carried copy, and the facts about it that only the archived
/// posts could tell. A binary that predates the field ignores it and reads an
/// ordinary post, so the ledger needs no new schema stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    /// The generation whose archive holds the original line.
    pub from: u32,
    /// First version of an edited post: its number and its time (the age the
    /// board shows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_at: Option<i64>,
    /// Numbers of the older versions, ascending: they still name this post.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<u64>,
    /// The author session's last post at the rotation, when later than this
    /// one: a take stays live although the posts that showed it are archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_at: Option<i64>,
}

/// The first lines of a new generation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CarryOver {
    /// In `seq` order.
    pub posts: Vec<Post>,
    /// Posts still in play that did not fit and are in the archive only.
    pub left_out: usize,
}

/// How many of `posts` were carried over from an earlier generation.
pub fn carried_count(posts: &[Post]) -> usize {
    posts.iter().filter(|p| p.carried.is_some()).count()
}

/// The post `seq` names now: itself while it is on the ledger, else the
/// carried post it is an older version of, else `seq` unchanged.
pub fn current_seq(posts: &[Post], seq: u64) -> u64 {
    if find_post(posts, seq).is_some() {
        return seq;
    }
    posts
        .iter()
        .rev()
        .find(|p| {
            p.supersedes == Some(seq)
                || p.carried
                    .as_ref()
                    .is_some_and(|c| c.root == Some(seq) || c.versions.contains(&seq))
        })
        .map_or(seq, |p| p.seq)
}

/// Aim a new post at the carried version when it names an older number of it.
pub fn retarget_carried(body: &mut PostBody, posts: &[Post]) {
    let targets = [&mut body.re, &mut body.supersedes, &mut body.over];
    for n in targets.into_iter().flatten() {
        *n = current_seq(posts, *n);
    }
}

/// Fills the new ledger, newest first, up to the two limits.
struct Picker<'d, 'a> {
    d: &'d Derived<'a>,
    /// Last post of each session, beats left out.
    last_post: SessionActivity,
    generation: u32,
    chosen: BTreeMap<u64, Post>,
    bytes: usize,
    left_out: BTreeSet<u64>,
}

impl Picker<'_, '_> {
    /// Add groups of posts, newest first; a group goes in whole or not at all.
    fn add(&mut self, mut groups: Vec<Vec<u64>>) {
        groups.sort_by_key(|g| Reverse(g.first().copied()));
        for group in groups {
            let mut copies: BTreeMap<u64, Post> = BTreeMap::new();
            for seq in group {
                if self.chosen.contains_key(&seq) {
                    continue;
                }
                if let Some(p) = self.d.by_seq.get(&seq).copied() {
                    copies.insert(seq, self.copy_of(p));
                }
            }
            let bytes: usize = copies
                .values()
                .map(|p| to_ledger_line(p).map_or(0, |l| l.len() + 1))
                .sum();
            if self.chosen.len() + copies.len() > CARRY_MAX_POSTS
                || self.bytes + bytes > CARRY_MAX_BYTES
            {
                self.left_out.extend(copies.into_keys());
                continue;
            }
            self.bytes += bytes;
            self.chosen.extend(copies);
        }
    }

    fn copy_of(&self, p: &Post) -> Post {
        let mut versions: BTreeSet<u64> = BTreeSet::new();
        let from = p.carried.as_ref().map_or(self.generation, |c| c.from);
        let (mut root_at, mut cur) = (p.at, p);
        loop {
            if let Some(c) = &cur.carried {
                versions.extend(c.versions.iter().copied().chain(c.root));
                root_at = c.root_at.map_or(root_at, |at| at.min(root_at));
            }
            let Some(older) = cur.supersedes.filter(|n| *n < cur.seq) else {
                break;
            };
            versions.insert(older);
            match self.d.by_seq.get(&older).copied() {
                Some(prev) => {
                    root_at = root_at.min(prev.at);
                    cur = prev;
                }
                None => break,
            }
        }
        let root = versions.first().copied();
        let skip = versions.len().saturating_sub(CARRIED_VERSIONS_MAX);
        let mut copy = p.clone();
        // A take that names a hand has its subject from it, and the hand may
        // stay behind.
        if copy.kind == Kind::Take && copy.subject.is_none() {
            copy.subject = copy
                .re
                .and_then(|n| self.d.by_seq.get(&n))
                .and_then(|hand| hand.subject.clone());
        }
        copy.carried = Some(Carried {
            from,
            root,
            root_at: root.map(|_| root_at),
            versions: versions.into_iter().skip(skip).collect(),
            author_at: self
                .last_post
                .last_activity(p.prov.session_id.as_ref())
                .map(|(at, _)| at)
                .filter(|at| *at > p.at),
        });
        copy
    }
}

/// Everything still in play, as the first lines of the new ledger: the
/// current `now` of each topic, open warns, unacknowledged hands, open asks
/// with their answers, live takes, whatever the operator pinned, and the
/// `found`/`idea` posts the digest still lists. A post that was dropped, done
/// or replaced is not on the board, so it is never carried.
///
/// `keep` names posts the incoming post acts on: they go along when they are
/// still on the board, even if they would have stayed behind (`done` on an old
/// `tried`).
///
/// When it does not all fit, coordination goes first, then the answers, then
/// the findings, then the marks; the newest of each. The rest is counted.
pub fn carry_over(
    posts: &[Post],
    now_unix: i64,
    policy: &LivePolicy,
    presence: &[Presence],
    keep: &[u64],
    generation: u32,
) -> CarryOver {
    // `fold_aged` stays off: what the digest folds is decided here.
    let opts = ProjectOpts {
        all: true,
        ..ProjectOpts::default()
    };
    let board = project(posts, now_unix, policy, presence, &opts);
    let d = Derived::build(posts, now_unix, policy, presence);
    let mut pick = Picker {
        d: &d,
        last_post: SessionActivity::build(posts, &[]),
        generation,
        chosen: BTreeMap::new(),
        bytes: 0,
        left_out: BTreeSet::new(),
    };

    // The post that `seq` acts on, when `seq` is the only thing hiding it:
    // undoing `seq` later must find it, and must not wake anything else.
    let acted_on = |seq: u64| -> Option<u64> {
        let p = d.by_seq.get(&seq)?;
        if !matches!(p.kind, Kind::Take | Kind::Done) {
            return None;
        }
        let target = p.re?;
        let held_elsewhere = board.hidden.get(&target).is_some_and(|h| h.by != seq);
        (d.by_seq.contains_key(&target) && !held_elsewhere).then_some(target)
    };
    let pin_mark = |p: &Projected| -> Option<u64> {
        let is_pin = |m: &&Post| {
            m.kind == Kind::Mark
                && m.re == Some(p.seq)
                && m.pin == Some(true)
                && m.prov.origin == Origin::Human
                && !d.dropped.contains(&m.seq)
        };
        let found = posts.iter().rev().find(is_pin);
        found.filter(|_| p.pinned).map(|m| m.seq)
    };

    let s = &board.sections;
    let mut first: Vec<Vec<u64>> = Vec::new();
    for p in s.iter() {
        if p.pinned || !matches!(p.kind, Kind::Found | Kind::Idea | Kind::Tried) {
            let mut group = vec![p.seq];
            group.extend(pin_mark(p));
            group.extend(acted_on(p.seq));
            first.push(group);
        }
    }
    for &seq in keep {
        if d.by_seq.contains_key(&seq) && !board.hidden.contains_key(&seq) {
            let mut group = vec![seq];
            group.extend(acted_on(seq));
            first.push(group);
        }
    }
    pick.add(first);

    let answers = s
        .ask
        .iter()
        .filter(|a| pick.chosen.contains_key(&a.seq))
        .filter_map(|a| resolve_ask(&d, a.seq))
        .flat_map(|r| r.answers.into_iter().map(|a| vec![a.seq]))
        .collect();
    pick.add(answers);

    let findings = s
        .found_idea
        .iter()
        .filter(|p| !p.folds_as_aged())
        .map(|p| vec![p.seq])
        .collect();
    pick.add(findings);

    // Plus-ones, and a `done --abandoned`: that one leaves its post open.
    let marks = posts
        .iter()
        .filter(|p| p.kind == Kind::Mark || (p.kind == Kind::Done && p.abandoned.is_some()))
        .filter(|p| !d.dropped.contains(&p.seq))
        .filter(|p| p.re.is_some_and(|t| pick.chosen.contains_key(&t)))
        .map(|p| vec![p.seq])
        .collect();
    pick.add(marks);

    let left_out = pick.left_out.iter();
    let left_out = left_out.filter(|n| !pick.chosen.contains_key(n)).count();
    CarryOver {
        posts: pick.chosen.into_values().collect(),
        left_out,
    }
}

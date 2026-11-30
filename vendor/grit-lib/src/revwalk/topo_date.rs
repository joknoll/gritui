//! Resumable topological history with a date-priority frontier.

use crate::error::{Error, ObjectError, Result};
use crate::objects::{oid_hash_map, oid_hash_set, CommitRef, ObjectId, ObjectKind, OidHashMap};
use crate::odb::Odb;
use crate::repo::Repository;
use crate::shallow::EffectiveCommitParents;

use super::RevWalk;

/// One result from [`RevWalk::topo_date`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TopoDateCommit {
    /// Commit object ID.
    pub oid: ObjectId,
    /// Parents in commit order, respecting shallow boundaries and grafts.
    pub parents: Vec<ObjectId>,
}

#[derive(Default)]
struct Node {
    children: usize,
    // None only during setup, until this commit's parents have been discovered.
    parents: Option<Vec<ObjectId>>,
    time: i64,
}

/// A cursor over the commits reachable from explicit tips, with no repository borrow.
///
/// See [`RevWalk::topo_date`] for ordering and setup costs.
#[must_use = "history is walked by consuming the iterator"]
pub struct TopoDateWalk {
    nodes: OidHashMap<Node>,
    ready: DateQueue,
}

impl RevWalk<'_> {
    /// Open a cursor over explicit commit IDs (no implicit HEAD; peel tags beforehand).
    ///
    /// A commit becomes eligible after all its reachable children have been emitted. Each
    /// step picks the eligible commit with the newest committer time. Tips are seeded in
    /// reverse input order (the last occurrence of a duplicate wins); newly eligible
    /// parents are queued in commit parent order. Equal times use the heap's layout as
    /// a tie-break, matching libgit2's `TOPOLOGICAL | TIME`: insertion does not pass an
    /// equal parent, and removal promotes the last element and prefers the left child on
    /// a tie without displacing an equal parent. Equal times are thus not FIFO.
    ///
    /// Unlike the default-order commit stream, this walk cannot emit a commit while an
    /// undiscovered child may still reach it. Setup counts reachable children in one pass,
    /// reading parents and dates from the commit-graph when available and uncovered commits
    /// from the ODB. The first row requires visiting the full reachable graph and storing its
    /// parent links and child counts. Advancing the cursor only processes a commit's immediate
    /// parents and never replays earlier pages. Indexed dates are limited to the graph format's
    /// 34 bits. The walk honors shallow boundaries and grafts, but does not apply `refs/replace`.
    ///
    /// # Errors
    ///
    /// Propagates object read and parse failures during setup. A malformed cycle (for example
    /// from a graft) is returned as an iterator error if no more commits are eligible.
    pub fn topo_date(&self, tips: &[ObjectId]) -> Result<TopoDateWalk> {
        TopoDateWalk::new(self.repository(), tips)
    }
}

impl TopoDateWalk {
    fn new(repo: &Repository, tips: &[ObjectId]) -> Result<Self> {
        let mut nodes = oid_hash_map::<Node>();
        let mut pending = tips.to_vec();
        if !pending.is_empty() {
            let odb = repo.odb();
            let _pack = odb.pack_read_context_guard();
            let graph = odb.commit_graph_chain();
            let effective_parents = EffectiveCommitParents::load(repo);
            let mut buf = Vec::new();
            while let Some(oid) = pending.pop() {
                if nodes.entry(oid).or_default().parents.is_some() {
                    continue;
                }
                let (parents, time) = match graph.as_ref().and_then(|g| g.graph_commit(&oid)) {
                    Some((parents, time)) => (effective_parents.for_commit(oid, &parents), time),
                    None => {
                        let commit = read_commit_ref(odb, &oid, &mut buf)?;
                        // Only the date must be ASCII, not the name or email. Preserve
                        // pre-epoch dates in histories that have no commit-graph entry.
                        let time = commit
                            .committer_raw()
                            .rsplit(|&b| b == b'>')
                            .next()
                            .and_then(|tail| {
                                tail.split(u8::is_ascii_whitespace).find(|s| !s.is_empty())
                            })
                            .and_then(|time| std::str::from_utf8(time).ok()?.parse().ok())
                            .unwrap_or_default();
                        (effective_parents.for_commit(oid, commit.parents()), time)
                    }
                };
                for &parent in &parents {
                    let node = nodes.entry(parent).or_default();
                    if node.children == 0 && node.parents.is_none() {
                        pending.push(parent);
                    }
                    node.children += 1;
                }
                let node = nodes.entry(oid).or_default();
                node.parents = Some(parents);
                node.time = time;
            }
        }
        let mut ready = DateQueue::default();
        let mut seen = oid_hash_set();
        for &tip in tips.iter().rev() {
            let node = &nodes[&tip];
            if node.children == 0 && seen.insert(tip) {
                ready.push(tip, node.time);
            }
        }
        Ok(Self { nodes, ready })
    }

    fn fail(&mut self, detail: String) -> Error {
        self.nodes = oid_hash_map();
        self.ready = DateQueue::default();
        ObjectError::Corrupt { detail }.into()
    }
}

impl Iterator for TopoDateWalk {
    type Item = Result<TopoDateCommit>;

    fn next(&mut self) -> Option<Self::Item> {
        let Some(oid) = self.ready.pop() else {
            if !self.nodes.is_empty() {
                return Some(Err(
                    self.fail("cycle in reachable commit parents".to_owned())
                ));
            }
            self.nodes = oid_hash_map();
            self.ready = DateQueue::default();
            return None;
        };
        let Some(Node {
            parents: Some(parents),
            ..
        }) = self.nodes.remove(&oid)
        else {
            return Some(Err(self.fail(format!("missing eligible commit {oid}"))));
        };
        for parent in &parents {
            let Some(node) = self.nodes.get_mut(parent) else {
                return Some(Err(
                    self.fail(format!("parent {parent} preceded child {oid}"))
                ));
            };
            node.children -= 1;
            if node.children == 0 {
                self.ready.push(*parent, node.time);
            }
        }
        Some(Ok(TopoDateCommit { oid, parents }))
    }
}

impl std::iter::FusedIterator for TopoDateWalk {}

fn read_commit_ref<'a>(odb: &Odb, oid: &ObjectId, buf: &'a mut Vec<u8>) -> Result<CommitRef<'a>> {
    let kind = odb.read_into(oid, buf)?;
    if kind != ObjectKind::Commit {
        return Err(ObjectError::UnexpectedKind {
            oid: *oid,
            expected: ObjectKind::Commit,
            actual: kind,
        }
        .into());
    }
    CommitRef::parse(buf)
}

/// A date-only max heap with the equal-key behavior documented on `topo_date`.
/// `BinaryHeap`'s sift operations do not promise this tie order.
#[derive(Default)]
struct DateQueue(Vec<(ObjectId, i64)>);

impl DateQueue {
    fn push(&mut self, oid: ObjectId, time: i64) {
        let mut slot = self.0.len();
        self.0.push((oid, time));
        while slot != 0 {
            let parent = (slot - 1) / 2;
            if self.0[parent].1 >= time {
                break;
            }
            self.0.swap(parent, slot);
            slot = parent;
        }
    }

    fn pop(&mut self) -> Option<ObjectId> {
        if self.0.is_empty() {
            return None;
        }
        let (oid, _) = self.0.swap_remove(0);
        let mut slot = 0;
        while let Some(left) = self.0.get(slot * 2 + 1) {
            let mut child = slot * 2 + 1;
            if self.0.get(child + 1).is_some_and(|right| right.1 > left.1) {
                child += 1;
            }
            if self.0[slot].1 >= self.0[child].1 {
                break;
            }
            self.0.swap(slot, child);
            slot = child;
        }
        Some(oid)
    }
}

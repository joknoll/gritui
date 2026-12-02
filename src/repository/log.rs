use std::{
    collections::{HashMap, HashSet},
    path::Path,
    str,
};

use grit_lib::{
    objects::{CommitData, ObjectId},
    progress::{CancelToken, NullProgress},
    refs::store::RefStorageFormat,
    repo::Repository,
    revwalk::RevWalkListOptions,
};
use rootcause::{Report, prelude::ResultExt};

use super::{commit_diff, discovery::discover};
use crate::repository::{
    Completion, RepositoryError, RepositoryResult,
    error::{HISTORY_CURSOR_EXPIRED, fail},
};

#[derive(Clone, Debug)]
pub(crate) struct HistoryFile {
    pub(crate) path: Vec<u8>,
    pub(crate) status: char,
}

#[derive(Clone, Debug)]
pub(crate) struct HistoryEntry {
    pub(crate) id: String,
    pub(crate) parents: Vec<String>,
    pub(crate) subject: String,
    pub(crate) message: String,
    pub(crate) author: String,
    pub(crate) email: String,
    pub(crate) time: i64,
    pub(crate) time_offset_minutes: i32,
    pub(crate) decorations: Vec<String>,
    pub(crate) files: Vec<HistoryFile>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HistoryCursor {
    pub(super) session: u64,
    pub(super) offset: usize,
}

pub(crate) struct HistoryPage {
    pub(crate) entries: Vec<HistoryEntry>,
    pub(crate) next: Option<HistoryCursor>,
}

pub(super) const HISTORY_PAGE_SIZE: usize = 200;

type Decorations = HashMap<ObjectId, Vec<String>>;

/// Fold the first paragraph for branch and Files display, preserving leading and internal spaces.
// TODO(grit): Remove once the pinned library exposes its pretty subject formatter publicly.
pub(crate) fn commit_subject_pretty(message: &str) -> String {
    let mut parts = Vec::new();
    for line in message.trim_start_matches('\n').lines() {
        if line.trim().is_empty() {
            break;
        }
        parts.push(line.trim_end());
    }
    parts.join(" ")
}

pub(in crate::repository) struct HistoryTraversal {
    repo: Repository,
    walk: std::vec::IntoIter<ObjectId>,
    shallow: HashSet<ObjectId>,
    decorations: Decorations,
    generation: u64,
    session: u64,
    pub(in crate::repository) offset: usize,
    pub(in crate::repository) pending: Vec<ObjectId>,
    exhausted: bool,
    finished: bool,
}

impl HistoryTraversal {
    pub(in crate::repository) fn new(
        root: &Path,
        generation: u64,
        session: u64,
    ) -> RepositoryResult<Self> {
        let repo =
            discover(root).context(RepositoryError::Operation("opening history repository"))?;
        let (mut tips, decorations) = history_refs(&repo)?;
        if let Ok(head) = repo.references().head()
            && let Some(&oid) = head.oid()
            && let Ok(Some(commit)) = repo.odb().peel_to_commit(oid)
        {
            tips.push(commit);
        }
        tips.sort_unstable();
        tips.dedup();
        // Freeze the ordered ids for this cursor. Later ref moves cannot change page boundaries.
        let walk = walk(&repo, &tips)
            .context(RepositoryError::Operation("starting history traversal"))?
            .into_iter();
        let shallow = repo.revwalk().shallow_boundary_oids();
        Ok(Self {
            repo,
            walk,
            shallow,
            decorations,
            generation,
            session,
            offset: 0,
            pending: Vec::with_capacity(HISTORY_PAGE_SIZE + 1),
            exhausted: false,
            finished: false,
        })
    }

    pub(in crate::repository) fn page(
        &mut self,
        generation: u64,
        cursor: Option<HistoryCursor>,
    ) -> RepositoryResult<HistoryPage> {
        let expected = (self.offset > 0).then_some(HistoryCursor {
            session: self.session,
            offset: self.offset,
        });
        if generation != self.generation || cursor != expected || self.finished {
            return Err(fail(HISTORY_CURSOR_EXPIRED));
        }
        // Retain the page until hydration succeeds, so retrying never skips a row.
        while self.pending.len() <= HISTORY_PAGE_SIZE && !self.exhausted {
            match self.walk.next() {
                Some(oid) => self.pending.push(oid),
                None => self.exhausted = true,
            }
        }
        let entries = self
            .pending
            .iter()
            .take(HISTORY_PAGE_SIZE)
            .map(|oid| self.entry(oid).attach_with(|| oid.to_string()))
            .collect::<RepositoryResult<Vec<_>>>()?;
        self.offset += entries.len();
        drop(self.pending.drain(..entries.len()));
        self.finished = self.exhausted && self.pending.is_empty();
        Ok(HistoryPage {
            entries,
            next: (!self.finished).then_some(HistoryCursor {
                session: self.session,
                offset: self.offset,
            }),
        })
    }

    fn entry(&self, oid: &ObjectId) -> RepositoryResult<HistoryEntry> {
        let commit = self
            .repo
            .objects()
            .read_commit(oid)
            .context(RepositoryError::Operation("reading history commit"))?;
        let parents = if self.shallow.contains(oid) {
            &[][..]
        } else {
            &commit.parents
        };
        let parent = parents
            .first()
            .and_then(|id| self.repo.objects().commit_tree(id).ok());
        let files = commit_diff::changed_files(
            &self.repo,
            parent.as_ref().map(ObjectId::as_bytes),
            commit.tree.as_bytes(),
        )?;
        let message = commit_message(&commit);
        let (author, email) = author_contact(&commit.author_raw);
        let (time, time_offset_minutes) = commit_date(&commit.committer_raw);
        Ok(HistoryEntry {
            id: oid.to_string(),
            parents: parents.iter().map(ToString::to_string).collect(),
            subject: subject(message).unwrap_or_else(|| "<no subject>".to_owned()),
            message: str::from_utf8(message)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            author: author.unwrap_or("<unknown>").to_owned(),
            email: email.unwrap_or("<unknown>").to_owned(),
            time,
            time_offset_minutes,
            decorations: self.decorations.get(oid).cloned().unwrap_or_default(),
            files,
        })
    }
}

pub(in crate::repository) fn search_history(
    root: &Path,
    generation: u64,
    query: String,
) -> Completion {
    Completion::HistorySearch {
        generation,
        ids: search(root, &query),
        query,
    }
}

fn search(root: &Path, query: &str) -> RepositoryResult<Vec<String>> {
    const OPERATION: &str = "searching history";
    let repo = discover(root).context(RepositoryError::Operation(OPERATION))?;
    // The legacy search starts from named refs only, in ref iteration order. In particular,
    // an otherwise unreachable detached HEAD may be displayed but is not searched.
    let (tips, decorations) = history_refs(&repo)?;
    let walk = walk(&repo, &tips).context(RepositoryError::Operation(OPERATION))?;
    let needle = query.to_lowercase();
    // Every row needs its commit object, even when the walk itself used a commit-graph.
    repo.odb().with_pack_read_context(|| {
        let mut ids = Vec::new();
        for id in walk {
            let commit = repo
                .objects()
                .read_commit(&id)
                .context(RepositoryError::Operation(OPERATION))?;
            let name = id.to_string();
            let (author, email) = author_contact(&commit.author_raw);
            let haystack = format!(
                "{}\n{}\n{}\n{}\n{}\n{}",
                name,
                &name[..8],
                subject(commit_message(&commit)).unwrap_or_default(),
                author.unwrap_or_default(),
                email.unwrap_or_default(),
                decorations
                    .get(&id)
                    .map_or_default(|labels| labels.join(" ")),
            );
            if haystack.to_lowercase().contains(&needle) {
                ids.push(name);
            }
        }
        Ok(ids)
    })
}

fn walk(
    repo: &Repository,
    tips: &[ObjectId],
) -> Result<Vec<ObjectId>, Report<grit_lib::error::Error>> {
    if tips.is_empty() {
        return Ok(Vec::new());
    }
    let ids = tips.iter().map(ToString::to_string).collect::<Vec<_>>();
    let tokens = ids.iter().map(String::as_str).collect::<Vec<_>>();
    repo.revwalk()
        .commits(
            &tokens,
            &RevWalkListOptions::default(),
            &mut NullProgress,
            &CancelToken::never(),
        )
        .map_err(Report::new)
}

fn history_refs(repo: &Repository) -> RepositoryResult<(Vec<ObjectId>, Decorations)> {
    let mut refs = repo
        .references()
        .list("refs/")
        .context(RepositoryError::Operation("listing history references"))?
        .into_iter()
        .filter_map(|(name, oid)| {
            let prefix = ["refs/heads/", "refs/remotes/", "refs/tags/"]
                .into_iter()
                .find(|prefix| name.as_str().starts_with(prefix))?;
            Some((prefix, name, oid))
        })
        .collect::<Vec<_>>();
    if repo.ref_store().format() == RefStorageFormat::Files {
        // Grit's listing is name-ordered. The legacy files iterator yielded loose refs
        // before non-shadowed packed refs and applied core.ignoreCase only to loose order.
        let ignore_case = repo
            .config()
            .get_bool("core.ignoreCase")
            .ok()
            .flatten()
            .unwrap_or(false);
        refs.sort_by_cached_key(|(_, name, _)| {
            let packed = !repo.common_git_dir().join(name.as_str()).is_file();
            let folded = (!packed && ignore_case).then(|| name.as_str().to_ascii_lowercase());
            (packed, folded)
        });
    }
    let mut tips = Vec::new();
    let mut decorations = Decorations::new();
    for (prefix, name, oid) in refs {
        let Some(label) = name.as_str().strip_prefix(prefix) else {
            continue;
        };
        if let Ok(Some(commit)) = repo.odb().peel_to_commit(oid) {
            tips.push(commit);
            decorations
                .entry(commit)
                .or_default()
                .push(label.to_owned());
        }
    }
    Ok((tips, decorations))
}

fn commit_message(commit: &CommitData) -> &[u8] {
    let raw = commit
        .raw_message
        .as_deref()
        .unwrap_or(commit.message.as_bytes());
    let raw = raw.split(|&b| b == 0).next().unwrap_or_default();
    let first = raw.iter().position(|&b| b != b'\n').unwrap_or(raw.len());
    &raw[first..]
}

// Display and search used the raw UTF-8 first paragraph rather than recoding the object.
// Collapse only whitespace that crosses a line boundary.
fn subject(message: &[u8]) -> Option<String> {
    let space = |b: u8| b.is_ascii_whitespace() || b == b'\x0b';
    let mut lines = message.split(|&b| b == b'\n');
    let mut folded = Vec::new();
    if let Some(first) = lines.next() {
        let end = first.iter().rposition(|&b| !space(b)).map_or(0, |i| i + 1);
        folded.extend_from_slice(&first[..end]);
    }
    for line in lines {
        let Some(start) = line.iter().position(|&b| !space(b)) else {
            break;
        };
        let end = line
            .iter()
            .rposition(|&b| !space(b))
            .map_or(start, |i| i + 1);
        folded.push(b' ');
        folded.extend_from_slice(&line[start..end]);
    }
    String::from_utf8(folded).ok()
}

fn author_contact(raw: &[u8]) -> (Option<&str>, Option<&str>) {
    fn display_value(raw: &[u8]) -> Option<&str> {
        let markup =
            |b| b <= b' ' || matches!(b, b',' | b':' | b';' | b'<' | b'>' | b'"' | b'\\' | b'\'');
        let start = raw.iter().position(|&b| !markup(b)).unwrap_or(raw.len());
        let end = raw
            .iter()
            .rposition(|&b| !markup(b))
            .map_or(start, |i| i + 1);
        str::from_utf8(&raw[start..end]).ok()
    }
    let Some(lt) = raw.iter().rposition(|&b| b == b'<') else {
        return (None, None);
    };
    let Some(gt) = raw.iter().rposition(|&b| b == b'>') else {
        return (None, None);
    };
    let Some(email) = raw.get(lt + 1..gt) else {
        return (None, None);
    };
    (display_value(&raw[..lt]), display_value(email))
}

// Display the object's date, not the graph's packed timestamp (which has only 34 bits).
fn commit_date(raw: &[u8]) -> (i64, i32) {
    let tail = raw.rsplit(|&b| b == b'>').next().unwrap_or_default();
    let mut fields = tail
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty());
    let time = fields
        .next()
        .and_then(|s| str::from_utf8(s).ok()?.parse().ok())
        .unwrap_or_default();
    let offset = fields.next().map_or(0, offset_minutes);
    (time, offset)
}

fn offset_minutes(tz: &[u8]) -> i32 {
    let Some((&sign, value)) = tz.split_first() else {
        return 0;
    };
    if !matches!(sign, b'+' | b'-') {
        return 0;
    }
    let Some(hhmm) = str::from_utf8(value)
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
    else {
        return 0;
    };
    let (hours, minutes) = (hhmm / 100, hhmm % 100);
    if hours > 14 || minutes > 59 {
        return 0;
    }
    i32::from(hours * 60 + minutes) * if sign == b'-' { -1 } else { 1 }
}

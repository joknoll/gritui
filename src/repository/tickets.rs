//! Read `TicGit` project keys from the local database or a serialized `git-meta` snapshot, and
//! change tickets through the `ti` CLI.
mod local;
mod write;

pub(crate) use write::{TicketChange, TicketWrite, TicketWritten, write};

use grit_lib::{
    objects::{ObjectId, ObjectKind, TreeEntry, parse_tree_for_algo},
    repo::Repository,
};
use rootcause::prelude::ResultExt;
use serde::Deserialize;

use super::{RepositoryError, RepositoryResult, SessionTarget, error::fail};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TicketSnapshot {
    Uninitialized,
    Loaded {
        source: String,
        /// The local `TicGit` store is initialized, so `ti` can change these tickets. Serialized
        /// snapshots are read-only.
        writable: bool,
        tickets: Vec<Ticket>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    pub(crate) state: TicketState,
    pub(crate) assigned: Option<String>,
    pub(crate) priority: Option<i64>,
    pub(crate) tags: Vec<String>,
    pub(crate) comments: Vec<TicketComment>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct TicketComment {
    pub(crate) author: String,
    pub(crate) body: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TicketState {
    #[default]
    New,
    Assigned,
    InProgress,
    Blocked,
    Review,
    Resolved,
    Wontfix,
    Duplicate,
    Invalid,
}

impl TicketState {
    pub(crate) const ALL: [Self; 9] = [
        Self::New,
        Self::Assigned,
        Self::InProgress,
        Self::Blocked,
        Self::Review,
        Self::Resolved,
        Self::Wontfix,
        Self::Duplicate,
        Self::Invalid,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Assigned => "assigned",
            Self::InProgress => "in-progress",
            Self::Blocked => "blocked",
            Self::Review => "review",
            Self::Resolved => "resolved",
            Self::Wontfix => "wontfix",
            Self::Duplicate => "duplicate",
            Self::Invalid => "invalid",
        }
    }

    fn parse(value: &str) -> Self {
        match value
            .trim()
            .to_ascii_lowercase()
            .replace(['_', ' '], "-")
            .as_str()
        {
            "assigned" => Self::Assigned,
            "in-progress" | "inprogress" => Self::InProgress,
            "blocked" | "hold" => Self::Blocked,
            "review" => Self::Review,
            "resolved" => Self::Resolved,
            "wontfix" | "wont-fix" => Self::Wontfix,
            "duplicate" => Self::Duplicate,
            "invalid" => Self::Invalid,
            _ => Self::New,
        }
    }
}

pub(crate) fn load(target: &SessionTarget) -> RepositoryResult<TicketSnapshot> {
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening ticket repository"))?;
    repo.odb().with_pack_read_context(|| {
        if let Some(snapshot) = local::load(&repo)? {
            return Ok(snapshot);
        }
        load_snapshot(&repo)
    })
}

fn load_snapshot(repo: &Repository) -> RepositoryResult<TicketSnapshot> {
    let namespace = repo
        .config()
        .get("meta.namespace")
        .context(RepositoryError::Operation("reading git-meta namespace"))?
        .unwrap_or_else(|| "meta".to_owned());
    let prefix = format!("refs/{namespace}/");
    let refs = repo
        .references()
        .list(&prefix)
        .context(RepositoryError::Operation("listing git-meta references"))?;
    if refs.is_empty() {
        return Ok(TicketSnapshot::Uninitialized);
    }

    // The local snapshot contains the changes last serialized or materialized by git-meta.
    let mut candidates = vec![
        "local/main".to_owned(),
        "remotes/main".to_owned(),
        "main".to_owned(),
    ];
    for (name, _) in &refs {
        if let Some(remote) = name
            .as_str()
            .strip_prefix(&prefix)
            .and_then(|name| name.strip_prefix("remotes/"))
            .and_then(|name| name.strip_suffix("/main"))
            && repo
                .config()
                .get_bool(&format!("remote.{remote}.metaside"))
                .context(RepositoryError::Operation("reading git-meta remote config"))?
                == Some(true)
        {
            candidates.push(format!("remotes/{remote}/main"));
        }
    }

    for candidate in candidates {
        let source = format!("{prefix}{candidate}");
        if let Some((_, oid)) = refs.iter().find(|(name, _)| name.as_str() == source)
            && let Some(tickets) = read_snapshot(repo, oid).attach_with(|| source.clone())?
        {
            return Ok(TicketSnapshot::Loaded {
                source,
                writable: false,
                tickets,
            });
        }
    }
    Ok(TicketSnapshot::Uninitialized)
}

fn read_snapshot(repo: &Repository, oid: &ObjectId) -> RepositoryResult<Option<Vec<Ticket>>> {
    let commit = repo
        .objects()
        .read_commit(oid)
        .context(RepositoryError::Operation("reading git-meta commit"))?;
    let root = Tree::read(repo, &commit.tree)?;
    let Some(project) = root.child(b"project")? else {
        return Ok(None);
    };
    let Some(ticgit) = project.child(b"ticgit")? else {
        return Ok(None);
    };
    match ticgit.value(b"schema-version")?.as_deref() {
        None => return Ok(None),
        Some("1") => {}
        Some(version) => {
            return Err(fail("unsupported TicGit schema version").attach(version.to_owned()));
        }
    }
    let mut tickets = Vec::new();
    if let Some(directory) = ticgit.child(b"tickets")? {
        for entry in &directory.entries {
            if entry.mode.is_tree()
                && let Some(id) = ticket_id(&entry.name)
                && let Some(ticket) = read_ticket(id.to_owned(), &Tree::read(repo, &entry.oid)?)?
            {
                tickets.push(ticket);
            }
        }
    }
    Ok(Some(tickets))
}

fn ticket_id(name: &[u8]) -> Option<&str> {
    let id = str::from_utf8(name).ok()?;
    let valid = id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_hexdigit());
    valid.then_some(id)
}

fn read_ticket(id: String, tree: &Tree<'_>) -> RepositoryResult<Option<Ticket>> {
    let Some(title) = tree.value(b"title")? else {
        return Ok(None);
    };
    let state = tree
        .value(b"state")?
        .as_deref()
        .map_or_else(TicketState::default, TicketState::parse);
    Ok(Some(Ticket {
        id,
        title,
        description: tree.value(b"description")?,
        state,
        assigned: tree.value(b"assigned")?,
        priority: tree
            .value(b"priority")?
            .and_then(|priority| priority.parse().ok()),
        tags: read_tags(tree)?,
        comments: read_comments(tree)?,
    }))
}

fn read_tags(tree: &Tree<'_>) -> RepositoryResult<Vec<String>> {
    let Some(field) = tree.child(b"tags")? else {
        return Ok(Vec::new());
    };
    let Some(set) = field.child(b"__set")? else {
        return Ok(Vec::new());
    };
    let tombstones = field.child(b"__tombstones")?;
    let mut tags = set
        .entries
        .iter()
        .filter(|entry| {
            entry.mode.is_regular()
                && tombstones
                    .as_ref()
                    .is_none_or(|tree| tree.blob_entry(&entry.name).is_none())
        })
        .map(|entry| set.blob(entry))
        .collect::<RepositoryResult<Vec<_>>>()?;
    tags.sort_unstable();
    tags.dedup();
    Ok(tags)
}

fn read_comments(tree: &Tree<'_>) -> RepositoryResult<Vec<TicketComment>> {
    let Some(field) = tree.child(b"comments")? else {
        return Ok(Vec::new());
    };
    let Some(list) = field.child(b"__list")? else {
        return Ok(Vec::new());
    };
    let tombstones = list.child(b"__tombstones")?;
    let mut comments = Vec::new();
    for entry in &list.entries {
        let Some(timestamp) = comment_timestamp(entry) else {
            continue;
        };
        if let Some(tree) = &tombstones
            && let Some(tombstone) = tree.blob_entry(&entry.name)
            && serde_json::from_str::<ListTombstone>(&tree.blob(tombstone)?).is_ok()
        {
            continue;
        }
        let body = list.blob(entry)?;
        // Older TicGit versions also accepted plain text comment entries.
        let comment = serde_json::from_str(&body).unwrap_or_else(|_| TicketComment {
            author: "unknown".to_owned(),
            body,
        });
        comments.push((timestamp, comment));
    }
    comments.sort_by_key(|(timestamp, _)| *timestamp);
    Ok(comments.into_iter().map(|(_, comment)| comment).collect())
}

#[derive(Deserialize)]
struct ListTombstone {
    #[serde(rename = "timestamp")]
    _timestamp: i64,
    #[serde(rename = "email")]
    _email: String,
}

fn comment_timestamp(entry: &TreeEntry) -> Option<i64> {
    if !entry.mode.is_regular() {
        return None;
    }
    let (timestamp, hash) = str::from_utf8(&entry.name).ok()?.split_once('-')?;
    if hash.len() != 5 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    timestamp.parse().ok()
}

struct Tree<'repo> {
    repo: &'repo Repository,
    entries: Vec<TreeEntry>,
}

impl<'repo> Tree<'repo> {
    fn read(repo: &'repo Repository, oid: &ObjectId) -> RepositoryResult<Self> {
        let object = repo
            .objects()
            .read(oid)
            .context(RepositoryError::Operation("reading git-meta tree"))?;
        if object.kind != ObjectKind::Tree {
            return Err(fail("expected a git-meta tree object").attach(oid.to_string()));
        }
        let entries = parse_tree_for_algo(&object.data, repo.odb().hash_algo())
            .context(RepositoryError::Operation("parsing git-meta tree"))?;
        Ok(Self { repo, entries })
    }

    fn child(&self, name: &[u8]) -> RepositoryResult<Option<Self>> {
        self.entries
            .iter()
            .find(|entry| entry.name == name && entry.mode.is_tree())
            .map(|entry| Self::read(self.repo, &entry.oid))
            .transpose()
    }

    fn value(&self, name: &[u8]) -> RepositoryResult<Option<String>> {
        let Some(field) = self.child(name)? else {
            return Ok(None);
        };
        field
            .blob_entry(b"__value")
            .map(|entry| field.blob(entry))
            .transpose()
    }

    fn blob_entry(&self, name: &[u8]) -> Option<&TreeEntry> {
        self.entries
            .iter()
            .find(|entry| entry.name == name && entry.mode.is_regular())
    }

    fn blob(&self, entry: &TreeEntry) -> RepositoryResult<String> {
        let object = self
            .repo
            .objects()
            .read(&entry.oid)
            .context(RepositoryError::Operation("reading git-meta value"))?;
        if object.kind != ObjectKind::Blob {
            return Err(fail("expected a git-meta blob object").attach(entry.oid.to_string()));
        }
        Ok(String::from_utf8_lossy(&object.data).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::fixture::{git, history_commit, init_repo};

    const TICKET_ID: &str = "34c62a60-e199-4033-bc42-af68e8ef6923";

    fn write_key(repo: &Path, key: &str, value: &str) {
        let path = repo.join("project/ticgit").join(key);
        fs::create_dir_all(path.parent().expect("metadata path parent"))
            .expect("create key directory");
        fs::write(path, value).expect("write metadata value");
    }

    fn snapshot_commit(repo: &Path) -> String {
        git(repo, &["add", "--", "project"]);
        let tree = git(repo, &["write-tree"]);
        history_commit(repo, tree.trim(), 1_000_000_000, &[])
    }

    #[test]
    fn reads_serialized_tickets_from_a_packed_metadata_ref() {
        let dir = tempfile::tempdir().expect("repository directory");
        let path = dir.path();
        init_repo(path);
        let target = SessionTarget::discover(path).expect("discover repository");
        assert_eq!(
            load(&target).expect("load empty repository"),
            TicketSnapshot::Uninitialized
        );

        git(path, &["config", "meta.namespace", "metadata"]);
        git(path, &["config", "remote.side.metaside", "true"]);
        write_key(path, "schema-version/__value", "1");
        for (field, value) in [
            ("title/__value", "Keyboard navigation"),
            ("description/__value", "Move between columns."),
            ("state/__value", "hold"),
            ("assigned/__value", "test@example.com"),
            ("priority/__value", "2"),
            (
                "tags/__set/863f825ab61f11cc3453bb2e71cf949e732c5c38",
                "navigation",
            ),
            ("tags/__set/a35fb26012fa19cb6fa5cb94564dfd4b0e085dae", "ui"),
            (
                "tags/__set/63dc788de4046e66e7514818d5d330ce021e413a",
                "deleted-tag",
            ),
            (
                "tags/__tombstones/63dc788de4046e66e7514818d5d330ce021e413a",
                "deleted-tag",
            ),
            ("comments/__list/9-fd18b", "Old plain-text comment"),
            (
                "comments/__list/10-36a2a",
                r#"{"author":"me@example.com","body":"It works"}"#,
            ),
            ("comments/__list/11-a54bc", "Deleted comment"),
            (
                "comments/__list/__tombstones/11-a54bc",
                r#"{"timestamp":12,"email":"me@example.com"}"#,
            ),
        ] {
            write_key(path, &format!("tickets/{TICKET_ID}/{field}"), value);
        }
        let commit = snapshot_commit(path);
        let source = "refs/metadata/remotes/side/main";
        git(path, &["update-ref", source, &commit]);
        git(path, &["pack-refs", "--all", "--prune"]);
        assert_eq!(
            load(&target).expect("load packed snapshot"),
            TicketSnapshot::Loaded {
                source: source.to_owned(),
                writable: false,
                tickets: vec![Ticket {
                    id: TICKET_ID.to_owned(),
                    title: "Keyboard navigation".to_owned(),
                    description: Some("Move between columns.".to_owned()),
                    state: TicketState::Blocked,
                    assigned: Some("test@example.com".to_owned()),
                    priority: Some(2),
                    tags: vec!["navigation".to_owned(), "ui".to_owned()],
                    comments: vec![
                        TicketComment {
                            author: "unknown".to_owned(),
                            body: "Old plain-text comment".to_owned(),
                        },
                        TicketComment {
                            author: "me@example.com".to_owned(),
                            body: "It works".to_owned(),
                        }
                    ],
                }],
            }
        );
    }

    #[test]
    fn prefers_an_initialized_empty_local_snapshot_over_shared_tickets() {
        let dir = tempfile::tempdir().expect("repository directory");
        let path = dir.path();
        init_repo(path);
        write_key(path, "schema-version/__value", "1");
        let local = snapshot_commit(path);
        write_key(
            path,
            &format!("tickets/{TICKET_ID}/title/__value"),
            "Shared ticket",
        );
        let shared = snapshot_commit(path);
        git(path, &["update-ref", "refs/meta/local/main", &local]);
        git(path, &["update-ref", "refs/meta/main", &shared]);

        let target = SessionTarget::discover(path).expect("discover repository");
        assert_eq!(
            load(&target).expect("load local snapshot"),
            TicketSnapshot::Loaded {
                source: "refs/meta/local/main".to_owned(),
                writable: false,
                tickets: Vec::new(),
            }
        );
    }
}

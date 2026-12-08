//! Read `TicGit` project keys from the local database or a serialized `git-meta` snapshot, and
//! change tickets through the `ti` CLI.
mod local;
mod write;

pub(crate) use write::{TicketChange, TicketWrite, TicketWritten, write};

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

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
        users: Users,
        /// The ticket `ti checkout` made current in this repository, if it is on the board.
        current: Option<String>,
    },
}

/// Names for the emails tickets record, for display only: `TicGit`'s shared nicks (`ti users`),
/// then the repository's `user.name` for its own `user.email`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Users {
    /// Email to name.
    names: BTreeMap<String, String>,
    /// Nick to the email `ti assign` resolves it to: the first of its emails in sorted order.
    nicks: BTreeMap<String, String>,
    /// The repository's effective `user.email`, which `ti` records on every change.
    me: Option<String>,
}

impl Users {
    /// `nicks` holds `(nick, email)` pairs, completed by the repository's identity.
    fn new(
        repo: &Repository,
        nicks: impl IntoIterator<Item = (String, String)>,
    ) -> RepositoryResult<Self> {
        let config = repo.config();
        let read = |key: &'static str| -> RepositoryResult<Option<String>> {
            Ok(config
                .get(key)
                .context(RepositoryError::Operation("reading the user identity"))?
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()))
        };
        Ok(Self::from_parts(
            nicks,
            read("user.email")?,
            read("user.name")?,
        ))
    }

    /// Like `ti`, an email listed under several nicks takes the first nick in sorted order, and
    /// a nick resolves to the first of its emails. A nick wins over `user.name`.
    fn from_parts(
        nicks: impl IntoIterator<Item = (String, String)>,
        me: Option<String>,
        my_name: Option<String>,
    ) -> Self {
        let mut nicks = nicks.into_iter().collect::<Vec<_>>();
        nicks.sort_unstable();
        let mut names = BTreeMap::new();
        let mut by_nick = BTreeMap::new();
        for (nick, email) in nicks {
            by_nick.entry(nick.clone()).or_insert_with(|| email.clone());
            names.entry(email).or_insert(nick);
        }
        if let (Some(email), Some(name)) = (&me, my_name) {
            names.entry(email.clone()).or_insert(name);
        }
        Self {
            names,
            nicks: by_nick,
            me,
        }
    }

    /// Users for app tests: `(nick, email)` pairs and the repository's `user.email`.
    #[cfg(test)]
    pub(crate) fn for_test(nicks: &[(&str, &str)], me: Option<&str>) -> Self {
        let nicks = nicks
            .iter()
            .map(|&(nick, email)| (nick.to_owned(), email.to_owned()));
        Self::from_parts(nicks, me.map(str::to_owned), None)
    }

    /// The email `ti assign` would use for `nick`.
    pub(crate) fn email_for_nick(&self, nick: &str) -> Option<&str> {
        self.nicks.get(nick).map(String::as_str)
    }

    /// Every email with a name: the `ti users` emails and the repository's own.
    pub(crate) fn emails(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    /// The repository's effective `user.email`, if set.
    pub(crate) fn me(&self) -> Option<&str> {
        self.me.as_deref()
    }

    /// The name for `email`, or the part before `@` when it has none, as `ti` lists owners.
    pub(crate) fn short<'a>(&'a self, email: &'a str) -> &'a str {
        self.names.get(email).map_or_else(
            || email.split_once('@').map_or(email, |(local, _)| local),
            String::as_str,
        )
    }

    /// The name for `email`, or the whole email when it has none.
    pub(crate) fn name<'a>(&'a self, email: &'a str) -> &'a str {
        self.names.get(email).map_or(email, String::as_str)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    pub(crate) state: TicketState,
    pub(crate) assigned: Option<String>,
    pub(crate) priority: Option<i64>,
    pub(crate) points: Option<i64>,
    pub(crate) milestone: Option<String>,
    pub(crate) tags: Vec<String>,
    /// The email `TicGit` recorded when the ticket was created.
    pub(crate) created_by: Option<String>,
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
    let mut snapshot = repo.odb().with_pack_read_context(|| {
        if let Some(snapshot) = local::load(&repo)? {
            return Ok(snapshot);
        }
        load_snapshot(&repo)
    })?;
    if let TicketSnapshot::Loaded {
        tickets, current, ..
    } = &mut snapshot
    {
        *current = current_ticket(&repo, state_file().as_deref())
            .filter(|id| tickets.iter().any(|ticket| ticket.id == *id));
    }
    Ok(snapshot)
}

/// `ti`'s per-user state file: `$TICGIT_STATE_FILE`, or `ticgit/state.json` in the state
/// directory.
fn state_file() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TICGIT_STATE_FILE") {
        return Some(PathBuf::from(path));
    }
    let base = dirs::state_dir()
        .or_else(dirs::cache_dir)
        .or_else(dirs::home_dir)?;
    Some(base.join("ticgit").join("state.json"))
}

/// The ticket `ti checkout` recorded for this repository's git directory. A missing or
/// unreadable state file means none, as it does for `ti`.
fn current_ticket(repo: &Repository, state_file: Option<&Path>) -> Option<String> {
    #[derive(Deserialize)]
    struct State {
        current: HashMap<String, String>,
    }
    let state: State = serde_json::from_slice(&fs::read(state_file?).ok()?).ok()?;
    let git_dir = repo.git_dir();
    let key = git_dir
        .canonicalize()
        .unwrap_or_else(|_| git_dir.to_path_buf());
    state.current.get(key.to_string_lossy().as_ref()).cloned()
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
            && let Some((tickets, nicks)) =
                read_snapshot(repo, oid).attach_with(|| source.clone())?
        {
            return Ok(TicketSnapshot::Loaded {
                source,
                writable: false,
                tickets,
                users: Users::new(repo, nicks)?,
                current: None,
            });
        }
    }
    Ok(TicketSnapshot::Uninitialized)
}

/// The tickets and the `(nick, email)` pairs of a serialized snapshot.
type Snapshot = (Vec<Ticket>, Vec<(String, String)>);

fn read_snapshot(repo: &Repository, oid: &ObjectId) -> RepositoryResult<Option<Snapshot>> {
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
    let mut nicks = Vec::new();
    if let Some(directory) = ticgit.child(b"users")? {
        for entry in &directory.entries {
            if entry.mode.is_tree()
                && let Ok(nick) = str::from_utf8(&entry.name)
            {
                let emails = read_set(&Tree::read(repo, &entry.oid)?)?;
                nicks.extend(emails.into_iter().map(|email| (nick.to_owned(), email)));
            }
        }
    }
    Ok(Some((tickets, nicks)))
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
        points: tree
            .value(b"points")?
            .and_then(|points| points.parse().ok()),
        milestone: tree.value(b"milestone")?,
        tags: read_tags(tree)?,
        created_by: tree.value(b"created-by")?,
        comments: read_comments(tree)?,
    }))
}

fn read_tags(tree: &Tree<'_>) -> RepositoryResult<Vec<String>> {
    tree.child(b"tags")?
        .map_or_else(|| Ok(Vec::new()), |field| read_set(&field))
}

/// The members of a set field, without removed ones, sorted.
fn read_set(field: &Tree<'_>) -> RepositoryResult<Vec<String>> {
    let Some(set) = field.child(b"__set")? else {
        return Ok(Vec::new());
    };
    let tombstones = field.child(b"__tombstones")?;
    let mut members = set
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
    members.sort_unstable();
    members.dedup();
    Ok(members)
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
        git(path, &["config", "user.email", "me@example.com"]);
        git(path, &["config", "user.name", "Me Example"]);
        write_key(path, "schema-version/__value", "1");
        write_key(path, "users/tester/__set/0a1b", "test@example.com");
        for (field, value) in [
            ("title/__value", "Keyboard navigation"),
            ("description/__value", "Move between columns."),
            ("state/__value", "hold"),
            ("assigned/__value", "test@example.com"),
            ("priority/__value", "2"),
            ("points/__value", "3"),
            ("milestone/__value", "v1"),
            ("created-by/__value", "test@example.com"),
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
        let snapshot = load(&target).expect("load packed snapshot");
        let TicketSnapshot::Loaded { users, .. } = &snapshot else {
            panic!("the snapshot should load");
        };
        assert_eq!(users.short("test@example.com"), "tester");
        assert_eq!(users.name("me@example.com"), "Me Example");
        assert_eq!(users.short("someone@example.com"), "someone");
        assert_eq!(users.name("someone@example.com"), "someone@example.com");
        assert_eq!(
            snapshot,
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
                    points: Some(3),
                    milestone: Some("v1".to_owned()),
                    tags: vec!["navigation".to_owned(), "ui".to_owned()],
                    created_by: Some("test@example.com".to_owned()),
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
                users: users.clone(),
                current: None,
            }
        );
    }

    #[test]
    fn the_current_ticket_is_read_from_ti_state_for_this_git_directory() {
        let dir = tempfile::tempdir().expect("repository directory");
        let path = dir.path().join("repo");
        fs::create_dir(&path).expect("create repository");
        init_repo(&path);
        let repo = SessionTarget::discover(&path)
            .expect("discover repository")
            .open()
            .expect("open repository");
        let state = dir.path().join("state.json");
        assert_eq!(current_ticket(&repo, Some(&state)), None, "no state file");

        fs::write(&state, "{not json").expect("write corrupt state");
        assert_eq!(current_ticket(&repo, Some(&state)), None, "corrupt state");

        let git_dir = fs::canonicalize(path.join(".git")).expect("canonical git dir");
        let json = serde_json::json!({
            "current": {
                git_dir.to_string_lossy(): TICKET_ID,
                "/elsewhere/.git": "00000000-0000-0000-0000-000000000000",
            },
            "last_filters": {},
        });
        fs::write(&state, json.to_string()).expect("write state");
        assert_eq!(
            current_ticket(&repo, Some(&state)).as_deref(),
            Some(TICKET_ID)
        );
        assert_eq!(current_ticket(&repo, None), None);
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
        let repo = target.open().expect("open repository");
        assert_eq!(
            load(&target).expect("load local snapshot"),
            TicketSnapshot::Loaded {
                source: "refs/meta/local/main".to_owned(),
                writable: false,
                tickets: Vec::new(),
                users: Users::new(&repo, []).expect("read the identity"),
                current: None,
            }
        );
    }
}

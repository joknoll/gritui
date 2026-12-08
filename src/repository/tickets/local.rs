//! Read pending and materialized ticket data from the local `git-meta` database.
use std::{collections::BTreeMap, fs, io};

use grit_lib::{
    objects::{ObjectId, ObjectKind},
    repo::Repository,
};
use rootcause::prelude::ResultExt;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

use super::{
    RepositoryError, RepositoryResult, Ticket, TicketComment, TicketSnapshot, TicketState, Users,
    fail,
};

/// The local store `ti` writes, one per git directory.
pub(in crate::repository) const DATABASE: &str = "git-meta.sqlite";
const READ_DATABASE: RepositoryError = RepositoryError::Operation("reading local TicGit metadata");

pub(super) fn load(repo: &Repository) -> RepositoryResult<Option<TicketSnapshot>> {
    let Some(mut connection) = open(repo)? else {
        return Ok(None);
    };
    // A read transaction gives all fields the same snapshot, including committed WAL data.
    let transaction = connection.transaction().context(READ_DATABASE)?;
    if !check_schema(repo, &transaction)? {
        return Ok(None);
    }
    let tickets = read_tickets(repo, &transaction)?;
    let users = Users::new(repo, read_nicks(&transaction)?)?;
    Ok(Some(TicketSnapshot::Loaded {
        source: DATABASE.to_owned(),
        writable: true,
        tickets,
        users,
    }))
}

/// `TicGit` has initialized the local store that `ti` writes to.
pub(super) fn initialized(repo: &Repository) -> RepositoryResult<bool> {
    let Some(connection) = open(repo)? else {
        return Ok(false);
    };
    check_schema(repo, &connection)
}

fn open(repo: &Repository) -> RepositoryResult<Option<Connection>> {
    // TicGit opens a separate local database for each linked worktree.
    let path = repo.git_dir().join(DATABASE);
    match fs::metadata(&path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(
                fail("expected a local TicGit database file").attach(path.display().to_string())
            );
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .context(READ_DATABASE)
                .attach(path.display().to_string());
        }
    }
    Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map(Some)
        .context(READ_DATABASE)
        .attach_with(|| path.display().to_string())
}

/// Whether the database holds a `TicGit` project; fails for a schema this reader does not know.
fn check_schema(repo: &Repository, connection: &Connection) -> RepositoryResult<bool> {
    let has_metadata: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'metadata' AND type = 'table')",
            [],
            |row| row.get(0),
        )
        .context(READ_DATABASE)?;
    if !has_metadata {
        return Ok(false);
    }
    let schema = connection
        .query_row(
            "SELECT value, is_git_ref FROM metadata
             WHERE target_type = 'project' AND target_value = ''
             AND key = 'ticgit:schema-version' AND value_type = 'string'",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
        )
        .optional()
        .context(READ_DATABASE)?;
    let Some((value, is_git_ref)) = schema else {
        return Ok(false);
    };
    let version = read_string(repo, value, is_git_ref)?;
    if version != "1" {
        return Err(fail("unsupported TicGit schema version").attach(version));
    }
    Ok(true)
}

fn read_tickets(repo: &Repository, connection: &Connection) -> RepositoryResult<Vec<Ticket>> {
    let mut query = connection
        .prepare(
            "WITH fields AS (
                SELECT rowid AS id, key, value, value_type, is_git_ref FROM metadata
                WHERE target_type = 'project' AND target_value = ''
                AND key GLOB 'ticgit:tickets:*'
            )
            SELECT key, value, is_git_ref, value_type, 0 AS timestamp, id AS row_id
                FROM fields WHERE value_type = 'string'
            UNION ALL
            SELECT f.key, s.value, 0, 'set', 0, s.rowid FROM fields AS f
                JOIN set_values AS s ON s.metadata_id = f.id
                WHERE f.value_type = 'set' AND f.key GLOB '*:tags'
            UNION ALL
            SELECT f.key, l.value, l.is_git_ref, 'list', l.timestamp, l.rowid FROM fields AS f
                JOIN list_values AS l ON l.metadata_id = f.id
                WHERE f.value_type = 'list' AND f.key GLOB '*:comments'
            ORDER BY key, timestamp, row_id",
        )
        .context(READ_DATABASE)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .context(READ_DATABASE)?;
    let mut tickets: BTreeMap<String, TicketFields> = BTreeMap::new();
    for row in rows {
        let (key, value, is_git_ref, value_type) = row.context(READ_DATABASE)?;
        let Some((id, field)) = key
            .strip_prefix("ticgit:tickets:")
            .and_then(|key| key.split_once(':'))
        else {
            continue;
        };
        let Some(id) = super::ticket_id(id.as_bytes()) else {
            continue;
        };
        let ticket = tickets.entry(id.to_owned()).or_default();
        match (field, value_type.as_str()) {
            ("title", "string") => ticket.title = Some(read_string(repo, value, is_git_ref)?),
            ("description", "string") => {
                ticket.description = Some(read_string(repo, value, is_git_ref)?);
            }
            ("state", "string") => {
                ticket.state = TicketState::parse(&read_string(repo, value, is_git_ref)?);
            }
            ("assigned", "string") => ticket.assigned = Some(read_string(repo, value, is_git_ref)?),
            ("priority", "string") => {
                ticket.priority = read_string(repo, value, is_git_ref)?.parse().ok();
            }
            ("points", "string") => {
                ticket.points = read_string(repo, value, is_git_ref)?.parse().ok();
            }
            ("milestone", "string") => {
                ticket.milestone = Some(read_string(repo, value, is_git_ref)?);
            }
            ("created-by", "string") => {
                ticket.created_by = Some(read_string(repo, value, is_git_ref)?);
            }
            ("tags", "set") => ticket.tags.push(value),
            ("comments", "list") => {
                let body = resolve_value(repo, value, is_git_ref)?;
                ticket
                    .comments
                    .push(
                        serde_json::from_str(&body).unwrap_or_else(|_| TicketComment {
                            author: "unknown".to_owned(),
                            body,
                        }),
                    );
            }
            _ => {}
        }
    }
    Ok(tickets
        .into_iter()
        .filter_map(|(id, fields)| fields.into_ticket(id))
        .collect())
}

/// The `(nick, email)` pairs of `ti users`. Removing an email deletes its set row.
fn read_nicks(connection: &Connection) -> RepositoryResult<Vec<(String, String)>> {
    let mut query = connection
        .prepare(
            "SELECT m.key, s.value FROM metadata AS m
             JOIN set_values AS s ON s.metadata_id = m.rowid
             WHERE m.target_type = 'project' AND m.target_value = ''
             AND m.value_type = 'set' AND m.key GLOB 'ticgit:users:*'",
        )
        .context(READ_DATABASE)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .context(READ_DATABASE)?;
    let mut nicks = Vec::new();
    for row in rows {
        let (key, email) = row.context(READ_DATABASE)?;
        if let Some(nick) = key.strip_prefix("ticgit:users:") {
            nicks.push((nick.to_owned(), email));
        }
    }
    Ok(nicks)
}

fn read_string(repo: &Repository, value: String, is_git_ref: bool) -> RepositoryResult<String> {
    let content = resolve_value(repo, value, is_git_ref)?;
    Ok(serde_json::from_str(&content).unwrap_or(content))
}

fn resolve_value(repo: &Repository, value: String, is_git_ref: bool) -> RepositoryResult<String> {
    if !is_git_ref {
        return Ok(value);
    }
    let id = value.parse::<ObjectId>().context(READ_DATABASE)?;
    let object = repo.objects().read(&id).context(READ_DATABASE)?;
    if object.kind != ObjectKind::Blob {
        return Err(fail("expected a git-meta blob object").attach(value));
    }
    Ok(String::from_utf8_lossy(&object.data).into_owned())
}

#[derive(Default)]
struct TicketFields {
    title: Option<String>,
    description: Option<String>,
    state: TicketState,
    assigned: Option<String>,
    priority: Option<i64>,
    points: Option<i64>,
    milestone: Option<String>,
    tags: Vec<String>,
    created_by: Option<String>,
    comments: Vec<TicketComment>,
}

impl TicketFields {
    fn into_ticket(mut self, id: String) -> Option<Ticket> {
        let title = self.title?;
        self.tags.sort_unstable();
        self.tags.dedup();
        Some(Ticket {
            id,
            title,
            description: self.description,
            state: self.state,
            assigned: self.assigned,
            priority: self.priority,
            points: self.points,
            milestone: self.milestone,
            tags: self.tags,
            created_by: self.created_by,
            comments: self.comments,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixture::init_repo, repository::SessionTarget};

    #[test]
    fn reads_pending_rows_in_wal_with_git_blob_values() {
        let directory = tempfile::tempdir().expect("repository directory");
        init_repo(directory.path());
        let target = SessionTarget::discover(directory.path()).expect("discover repository");
        let repo = target.open().expect("open repository");
        assert_eq!(load(&repo).expect("load before initialization"), None);
        assert!(!initialized(&repo).expect("check before initialization"));

        let writer = Connection::open(repo.git_dir().join(DATABASE)).expect("open test database");
        writer.execute_batch(
            r#"PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE metadata (
                 target_type TEXT, target_value TEXT, key TEXT, value TEXT, value_type TEXT, is_git_ref INTEGER
             );
             CREATE TABLE set_values (metadata_id INTEGER, value TEXT);
             CREATE TABLE list_values (metadata_id INTEGER, value TEXT, timestamp INTEGER, is_git_ref INTEGER);
             INSERT INTO metadata VALUES
                 ('project', '', 'ticgit:schema-version', '"1"', 'string', 0),
                 ('project', '', 'ticgit:tickets:34c62a60-e199-4033-bc42-af68e8ef6923:title', '"ping"', 'string', 0),
                 ('project', '', 'ticgit:tickets:34c62a60-e199-4033-bc42-af68e8ef6923:tags', '[]', 'set', 0),
                 ('project', '', 'ticgit:tickets:34c62a60-e199-4033-bc42-af68e8ef6923:comments', '[]', 'list', 0),
                 ('project', '', 'ticgit:users:tester', '[]', 'set', 0);
             INSERT INTO set_values VALUES (3, 'bug'), (5, 'test@example.com');"#,
        ).expect("create test schema and commit visible rows into WAL");
        let comment = repo
            .objects()
            .write(ObjectKind::Blob, br#"{"author":"fixture","body":"First"}"#)
            .expect("write fixture comment blob");
        writer
            .execute(
                "INSERT INTO list_values VALUES (4, 'Second', 2, 0), (4, ?1, 1, 1)",
                [comment.to_string()],
            )
            .expect("insert fixture comments");

        assert!(initialized(&repo).expect("check initialized database"));
        let Some(TicketSnapshot::Loaded {
            tickets,
            writable,
            users,
            ..
        }) = load(&repo).expect("read database while writer is open")
        else {
            panic!("local tickets should load");
        };
        assert!(writable, "the local store accepts ti writes");
        assert_eq!(users.short("test@example.com"), "tester");
        let [ticket] = tickets.as_slice() else {
            panic!("only the fixture ticket should load");
        };
        assert_eq!(ticket.title, "ping");
        assert_eq!(ticket.state, TicketState::New);
        assert_eq!(ticket.tags, ["bug"]);
        assert!(
            ticket
                .comments
                .iter()
                .map(|comment| comment.body.as_str())
                .eq(["First", "Second"])
        );
    }
}

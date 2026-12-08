//! Change tickets by running the installed `ti` CLI in the worktree. `ti` stays the only writer
//! of git-meta's SQLite database, so changes are visible to `ti` and tiui at once.
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write as _},
    path::Path,
    process::{Command, Stdio},
};

use grit_lib::repo::Repository;
use rootcause::prelude::ResultExt;
use serde::Deserialize;

use super::{
    RepositoryError, RepositoryResult, SessionTarget, TicketSnapshot, TicketState, fail, load,
    local, ticket_id,
};

const TI: &str = "ti";
const READ_ONLY: &str = "tickets are read-only without a local TicGit store; run ti init";
const NO_EMAIL: &str = "user.email is not set; run git config user.email you@example.com";

/// A ticket to create, one change to an existing ticket named by its full UUID, or setting up
/// the local store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TicketWrite {
    /// `ti init`: the local store, `meta.namespace` and the git-meta remote config.
    Init,
    /// A new ticket in `TicGit`'s `new` state, unassigned.
    Create {
        title: String,
    },
    Change {
        id: String,
        change: TicketChange,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TicketChange {
    /// The exact lifecycle state; `TicGit` sets the matching open or closed status.
    Lifecycle(TicketState),
    /// Assign the repository's effective `user.email`, leaving the lifecycle unchanged.
    AssignToMe,
    Edit {
        title: String,
        description: String,
    },
    Comment(String),
}

/// The tickets after a write, and the UUID of the ticket it created or changed, if any.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TicketWritten {
    pub(crate) id: Option<String>,
    pub(crate) snapshot: TicketSnapshot,
}

/// Applies `write` with `ti`, then reloads the tickets through the usual read path.
pub(crate) fn write(
    target: &SessionTarget,
    write: &TicketWrite,
) -> RepositoryResult<TicketWritten> {
    let id = apply(target, write, OsStr::new(TI))?;
    let snapshot = load(target).context(RepositoryError::Operation(
        "reloading tickets after the change",
    ))?;
    Ok(TicketWritten { id, snapshot })
}

/// Runs `ti` for `write` and returns the UUID of the ticket it wrote.
fn apply(
    target: &SessionTarget,
    write: &TicketWrite,
    ti: &OsStr,
) -> RepositoryResult<Option<String>> {
    let id = match write {
        TicketWrite::Init | TicketWrite::Create { .. } => None,
        TicketWrite::Change { id, .. } => Some(
            ticket_id(id.as_bytes()).ok_or_else(|| fail("invalid ticket id").attach(id.clone()))?,
        ),
    };
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening ticket repository"))?;
    let email = effective_email(&repo)?;
    if *write == TicketWrite::Init {
        run(ti, target.worktree(), &args(["init"]))?;
        if !local::initialized(&repo)? {
            return Err(fail("ti init did not create the local TicGit store"));
        }
        return Ok(None);
    }
    if !local::initialized(&repo)? {
        return Err(fail(READ_ONLY));
    }

    // Keep the edit buffer alive until `ti` has read it.
    let mut buffer = None;
    let mut expected_assignee = None;
    let mut expected_state = None;
    let args: Vec<OsString> = match (write, id) {
        (TicketWrite::Create { title }, _) => {
            let title = one_line_title(title)?;
            expected_state = Some(TicketState::New);
            // `--title=` keeps a title that starts with `-` from reading as an option.
            args(["new", &format!("--title={title}"), "--json"])
        }
        // `Init` returned above.
        (TicketWrite::Init, _) | (TicketWrite::Change { .. }, None) => {
            return Err(fail("invalid ticket id"));
        }
        (TicketWrite::Change { change, .. }, Some(id)) => match change {
            TicketChange::Lifecycle(state) => {
                expected_state = Some(*state);
                args(["state", state.as_str(), "--ticket", id, "--json"])
            }
            TicketChange::AssignToMe => {
                let args = args(["assign", "--ticket", id, "--json", "--", &email]);
                expected_assignee = Some(email);
                args
            }
            TicketChange::Edit { title, description } => {
                let file = edit_buffer(one_line_title(title)?, description)?;
                let mut args = args(["edit", "--json", "--file"]);
                args.push(file.path().into());
                args.extend(["--".into(), id.into()]);
                buffer = Some(file);
                args
            }
            TicketChange::Comment(body) => {
                if body.trim().is_empty() {
                    return Err(fail("comment cannot be empty"));
                }
                args(["comment", "--ticket", id, "--json", "--", body])
            }
        },
    };
    let output = run(ti, target.worktree(), &args)?;
    drop(buffer);

    let ticket: Written =
        serde_json::from_slice(&output).context(RepositoryError::Operation("reading ti output"))?;
    match id {
        Some(id) if ticket.id != id => {
            return Err(fail("ti changed a different ticket").attach(ticket.id));
        }
        None if ticket_id(ticket.id.as_bytes()).is_none() => {
            return Err(fail("ti returned an invalid ticket id").attach(ticket.id));
        }
        Some(_) | None => {}
    }
    if let Some(state) = expected_state
        && ticket.state != state.as_str()
    {
        return Err(fail("ti did not apply the state").attach(ticket.state));
    }
    if let Some(email) = expected_assignee
        && ticket.assigned.as_deref() != Some(email.as_str())
    {
        return Err(fail("ti did not apply the assignee").attach(email));
    }
    Ok(Some(ticket.id))
}

/// The repository's effective `user.email`. `ti` records it on every change, and writes
/// `unknown` when it is missing, so no write runs without one.
fn effective_email(repo: &Repository) -> RepositoryResult<String> {
    repo.config()
        .get("user.email")
        .context(RepositoryError::Operation("reading user.email"))?
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty())
        .ok_or_else(|| fail(NO_EMAIL))
}

fn one_line_title(title: &str) -> RepositoryResult<&str> {
    let title = title.trim();
    if title.is_empty() || title.contains('\n') {
        return Err(fail("ticket title must be one non-empty line"));
    }
    Ok(title)
}

/// The fields of `ti … --json` output that confirm a change.
#[derive(Deserialize)]
struct Written {
    id: String,
    state: String,
    assigned: Option<String>,
}

fn args<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.into_iter().map(OsString::from).collect()
}

/// `ti edit --file` reads the title from the first line and the description from the rest.
fn edit_buffer(title: &str, description: &str) -> RepositoryResult<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("gritui-ticket-")
        .suffix(".md")
        .tempfile()
        .context(RepositoryError::Operation("creating ticket edit buffer"))?;
    let description = description.trim_end().trim_start_matches('\n');
    let contents = if description.is_empty() {
        format!("{title}\n")
    } else {
        format!("{title}\n\n{description}\n")
    };
    file.write_all(contents.as_bytes())
        .and_then(|()| file.flush())
        .context(RepositoryError::Operation("writing ticket edit buffer"))?;
    Ok(file)
}

fn run(ti: &OsStr, worktree: &Path, args: &[OsString]) -> RepositoryResult<Vec<u8>> {
    let output = Command::new(ti)
        .args(args)
        .current_dir(worktree)
        .stdin(Stdio::null())
        .env("NO_COLOR", "1")
        // Every change passes its content explicitly. If `ti` still wanted an editor, it would
        // take over the terminal GritUI is drawing on, so make that attempt fail instead.
        .env("EDITOR", "false")
        .env("VISUAL", "false")
        .output();
    let output = match output {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(fail("ti is not installed or not on PATH"));
        }
        Err(error) => {
            return Err(error).context(RepositoryError::Operation("running ti"));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.trim();
        let message = message.strip_prefix("Error: ").unwrap_or(message);
        let message = if message.is_empty() {
            output.status.to_string()
        } else {
            message.to_owned()
        };
        return Err(fail("ti failed").attach(message));
    }
    Ok(output.stdout)
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

    use rusqlite::Connection;

    use super::*;
    use crate::{
        fixture::{git, init_repo},
        report::error_summary,
    };

    const ID: &str = "34c62a60-e199-4033-bc42-af68e8ef6923";

    /// A repository with an initialized local store and a stand-in `ti` that records how it ran
    /// and answers with the JSON the test puts next to it.
    struct Fixture {
        _dir: tempfile::TempDir,
        target: SessionTarget,
        ti: PathBuf,
    }

    impl Fixture {
        fn new(initialized: bool) -> Self {
            let dir = tempfile::tempdir().expect("repository directory");
            let repo = dir.path().join("repo");
            fs::create_dir(&repo).expect("create repository");
            init_repo(&repo);
            git(&repo, &["config", "user.email", "me@example.com"]);
            if initialized {
                create_store(&repo.join(".git/git-meta.sqlite"));
            }
            let ti = dir.path().join("ti");
            fs::write(
                &ti,
                "#!/bin/sh\n\
                 { pwd; echo \"$EDITOR\"; printf '%s\\n' \"$@\"; } > \"$0.args\"\n\
                 [ \"$1\" = init ] && { [ -f \"$0.db\" ] && cp \"$0.db\" .git/git-meta.sqlite; exit 0; }\n\
                 [ \"$1\" = edit ] && cat \"$4\" > \"$0.buffer\"\n\
                 [ -f \"$0.fail\" ] && { echo 'Error: database is locked' >&2; exit 1; }\n\
                 cat \"$0.json\"\n",
            )
            .expect("write stand-in ti");
            fs::set_permissions(&ti, fs::Permissions::from_mode(0o755))
                .expect("make ti executable");
            let target = SessionTarget::discover(&repo).expect("discover repository");
            Self {
                _dir: dir,
                target,
                ti,
            }
        }

        fn apply(
            &self,
            change: TicketChange,
            state: &str,
            assigned: &str,
        ) -> RepositoryResult<Option<String>> {
            fs::write(
                self.ti.with_extension("json"),
                format!(r#"{{"id":"{ID}","state":"{state}","assigned":{assigned},"title":"x"}}"#),
            )
            .expect("write ti answer");
            let write = TicketWrite::Change {
                id: ID.to_owned(),
                change,
            };
            apply(&self.target, &write, self.ti.as_os_str())
        }

        /// The working directory, `$EDITOR`, then each argument `ti` received.
        fn invocation(&self) -> Vec<String> {
            fs::read_to_string(self.ti.with_extension("args")).map_or_else(
                |_| Vec::new(),
                |text| text.lines().map(str::to_owned).collect(),
            )
        }

        fn expect_args(&self, args: &[&str]) {
            let worktree = fs::canonicalize(self.target.worktree()).expect("worktree path");
            let mut expected = vec![worktree.display().to_string(), "false".to_owned()];
            expected.extend(args.iter().map(|&arg| arg.to_owned()));
            assert_eq!(self.invocation(), expected);
        }
    }

    #[test]
    fn changes_run_ti_with_explicit_arguments_in_the_worktree() {
        let fixture = Fixture::new(true);
        let id = fixture
            .apply(
                TicketChange::Lifecycle(TicketState::Assigned),
                "assigned",
                "null",
            )
            .expect("promote to Todo");
        assert_eq!(id.as_deref(), Some(ID));
        fixture.expect_args(&["state", "assigned", "--ticket", ID, "--json"]);

        fixture
            .apply(TicketChange::AssignToMe, "new", r#""me@example.com""#)
            .expect("assign to me");
        fixture.expect_args(&["assign", "--ticket", ID, "--json", "--", "me@example.com"]);

        fixture
            .apply(TicketChange::Comment("-x works".into()), "new", "null")
            .expect("comment");
        fixture.expect_args(&["comment", "--ticket", ID, "--json", "--", "-x works"]);

        let edit = TicketChange::Edit {
            title: " Title ".into(),
            description: "\nFirst\n  indented\n\n".into(),
        };
        fixture.apply(edit, "new", "null").expect("edit");
        let args = fixture.invocation();
        assert_eq!(
            args.get(2..5),
            Some(&["edit", "--json", "--file"].map(str::to_owned)[..])
        );
        assert_eq!(args.get(6..), Some(&["--", ID].map(str::to_owned)[..]));
        assert_eq!(
            fs::read_to_string(fixture.ti.with_extension("buffer")).expect("edit buffer"),
            "Title\n\nFirst\n  indented\n"
        );
    }

    #[test]
    fn create_passes_the_title_as_one_argument_and_returns_the_new_id() {
        let fixture = Fixture::new(true);
        fs::write(
            fixture.ti.with_extension("json"),
            format!(r#"{{"id":"{ID}","state":"new","assigned":null}}"#),
        )
        .expect("write ti answer");
        let create = TicketWrite::Create {
            title: " --help me ".into(),
        };
        let id = apply(&fixture.target, &create, fixture.ti.as_os_str()).expect("create");
        assert_eq!(id.as_deref(), Some(ID));
        fixture.expect_args(&["new", "--title=--help me", "--json"]);

        let blank = TicketWrite::Create { title: " ".into() };
        let error = apply(&fixture.target, &blank, fixture.ti.as_os_str()).expect_err("blank");
        assert_eq!(
            error_summary(&error),
            "ticket title must be one non-empty line"
        );
    }

    #[test]
    fn ti_answers_and_failures_are_checked() {
        let fixture = Fixture::new(true);
        let error = fixture
            .apply(
                TicketChange::Lifecycle(TicketState::Assigned),
                "new",
                "null",
            )
            .expect_err("a state ti did not apply");
        assert_eq!(error_summary(&error), "ti did not apply the state (new)");
        let error = fixture
            .apply(TicketChange::AssignToMe, "new", r#""other@example.com""#)
            .expect_err("an assignee ti did not apply");
        assert_eq!(
            error_summary(&error),
            "ti did not apply the assignee (me@example.com)"
        );
        let error = fixture
            .apply(TicketChange::Comment(" \n".into()), "new", "null")
            .expect_err("a blank comment");
        assert_eq!(error_summary(&error), "comment cannot be empty");

        fs::write(fixture.ti.with_extension("fail"), "").expect("make ti fail");
        let error = fixture
            .apply(
                TicketChange::Lifecycle(TicketState::Resolved),
                "resolved",
                "null",
            )
            .expect_err("ti failure");
        assert_eq!(error_summary(&error), "ti failed (database is locked)");
    }

    /// A local store with only `TicGit`'s schema version, as `ti init` leaves it.
    fn create_store(path: &Path) {
        Connection::open(path)
            .expect("create local store")
            .execute_batch(
                r#"CREATE TABLE metadata (
                    target_type TEXT, target_value TEXT, key TEXT, value TEXT,
                    value_type TEXT, is_git_ref INTEGER
                );
                INSERT INTO metadata VALUES
                    ('project', '', 'ticgit:schema-version', '"1"', 'string', 0);"#,
            )
            .expect("initialize local store");
    }

    #[test]
    fn init_runs_ti_init_and_checks_the_store_it_left() {
        let fixture = Fixture::new(false);
        let error = apply(&fixture.target, &TicketWrite::Init, fixture.ti.as_os_str())
            .expect_err("ti succeeded without a store");
        assert_eq!(
            error_summary(&error),
            "ti init did not create the local TicGit store"
        );
        fixture.expect_args(&["init"]);

        create_store(&fixture.ti.with_extension("db"));
        let id = apply(&fixture.target, &TicketWrite::Init, fixture.ti.as_os_str()).expect("init");
        assert_eq!(id, None);
        let repo = fixture.target.open().expect("open repository");
        assert!(local::initialized(&repo).expect("check the new store"));
    }

    #[test]
    fn no_write_runs_without_a_user_email() {
        let fixture = Fixture::new(true);
        // An empty value in the repository also hides any global identity.
        git(fixture.target.worktree(), &["config", "user.email", ""]);
        let create = TicketWrite::Create {
            title: "ticket".into(),
        };
        for write in [TicketWrite::Init, create] {
            let error =
                apply(&fixture.target, &write, fixture.ti.as_os_str()).expect_err("no user.email");
            assert_eq!(error_summary(&error), NO_EMAIL);
        }
        assert!(fixture.invocation().is_empty(), "ti never ran");
    }

    #[test]
    fn without_a_local_store_tickets_stay_read_only() {
        let fixture = Fixture::new(false);
        let error = fixture
            .apply(
                TicketChange::Lifecycle(TicketState::Assigned),
                "assigned",
                "null",
            )
            .expect_err("no local store");
        assert_eq!(error_summary(&error), READ_ONLY);
        assert!(fixture.invocation().is_empty(), "ti never ran");
    }
}

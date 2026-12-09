//! Change tickets by running installed `ti` CLI in worktree. `ti` stays only writer of
//! git-meta's SQLite database, so changes are visible to `ti` and tiui at once.
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write as _},
    path::Path,
    process::{Command, ExitStatus, Stdio},
};

use grit_lib::repo::Repository;
use rootcause::{Report, prelude::ResultExt};
use serde::Deserialize;

use super::{
    RepositoryError, RepositoryResult, SessionTarget, TicketSnapshot, TicketState, fail, load,
    local, ticket_id,
};

pub(super) const TI: &str = "ti";
pub(super) const READ_ONLY: &str =
    "tickets are read-only without a local TicGit store; run ti init";
const NO_EMAIL: &str = "user.email is not set; run git config user.email you@example.com";

/// Ticket to create, one change to existing ticket named by its full UUID,
/// or setting up local store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TicketWrite {
    /// `ti init`: local store, `meta.namespace` and git-meta remote config.
    Init,
    /// New ticket in `TicGit`'s `new` state, unassigned.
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
    /// Exact lifecycle state; `TicGit` sets matching open or closed status.
    Lifecycle(TicketState),
    /// Assign repository's effective `user.email`, leaving lifecycle unchanged.
    AssignToMe,
    /// Assign this email, or clear assignee.
    Assign(Option<String>),
    /// Set or clear priority; lower is more important.
    Priority(Option<i64>),
    Milestone(Option<String>),
    /// Add and remove tags, each one word without commas.
    Tags {
        add: Vec<String>,
        remove: Vec<String>,
    },
    Edit {
        title: String,
        description: String,
    },
    Comment(String),
}

/// Tickets after write, and UUID of ticket it created or changed, if any.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TicketWritten {
    pub(crate) id: Option<String>,
    pub(crate) snapshot: TicketSnapshot,
}

/// Applies `write` with `ti`, then reloads tickets through usual read path.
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

/// Runs `ti` for `write` and returns UUID of ticket it wrote.
fn apply(
    target: &SessionTarget,
    write: &TicketWrite,
    ti: &OsStr,
) -> RepositoryResult<Option<String>> {
    let repo = target
        .open()
        .context(RepositoryError::Operation("opening ticket repository"))?;
    if *write != TicketWrite::Init && !local::initialized(&repo)? {
        return Err(fail(READ_ONLY));
    }

    // Keep edit buffer alive until `ti` has read it.
    let mut buffer = None;
    let mut changed = None;
    let calls: Vec<Vec<OsString>> = match write {
        TicketWrite::Init => {
            run(ti, target.worktree(), &args(["init"]))?;
            return Ok(None);
        }
        TicketWrite::Create { title } => {
            let title = one_line_title(title)?;
            // `--title=` keeps title that starts with `-` from reading as option.
            vec![args(["new", &format!("--title={title}"), "--json"])]
        }
        TicketWrite::Change { id, change } => {
            let id = ticket_id(id.as_bytes())
                .ok_or_else(|| fail("invalid ticket id").attach(id.clone()))?;
            changed = Some(id);
            match change {
                TicketChange::Lifecycle(state) => {
                    vec![args(["state", state.as_str(), "--ticket", id, "--json"])]
                }
                TicketChange::AssignToMe => {
                    // `ti assign` needs user; there is no one to assign without `user.email`.
                    let email = effective_email(&repo)?.ok_or_else(|| fail(NO_EMAIL))?;
                    vec![args(["assign", "--ticket", id, "--json", "--", &email])]
                }
                TicketChange::Assign(assignee) => {
                    vec![set_or_clear("assign", id, assignee.as_deref())]
                }
                TicketChange::Priority(priority) => {
                    let value = priority.map(|priority| priority.to_string());
                    vec![set_or_clear("priority", id, value.as_deref())]
                }
                TicketChange::Milestone(milestone) => {
                    let milestone = milestone.as_deref().map(one_line_milestone).transpose()?;
                    vec![set_or_clear("milestone", id, milestone)]
                }
                TicketChange::Tags { add, remove } => {
                    if add.is_empty() && remove.is_empty() {
                        return Err(fail("no tag changes"));
                    }
                    if let Some(tag) = add.iter().chain(remove).find(|tag| !valid_tag(tag)) {
                        return Err(
                            fail("a tag must be one word without commas").attach(tag.clone())
                        );
                    }
                    // `ti tag` adds or removes in one run, not both.
                    let mut calls = Vec::new();
                    if !remove.is_empty() {
                        let remove = format!("--remove={}", remove.join(","));
                        calls.push(args(["tag", "--ticket", id, "--json", &remove]));
                    }
                    if !add.is_empty() {
                        let mut call = args(["tag", "--ticket", id, "--json", "--"]);
                        call.extend(add.iter().map(OsString::from));
                        calls.push(call);
                    }
                    calls
                }
                TicketChange::Edit { title, description } => {
                    let file = edit_buffer(one_line_title(title)?, description)?;
                    let mut call = args(["edit", "--json", "--file"]);
                    call.push(file.path().into());
                    call.extend(["--".into(), id.into()]);
                    buffer = Some(file);
                    vec![call]
                }
                TicketChange::Comment(body) => {
                    if body.trim().is_empty() {
                        return Err(fail("comment cannot be empty"));
                    }
                    vec![args(["comment", "--ticket", id, "--json", "--", body])]
                }
            }
        }
    };

    let mut ticket = None;
    for call in &calls {
        let output = run(ti, target.worktree(), call)?;
        let written: Written = serde_json::from_slice(&output)
            .context(RepositoryError::Operation("reading ti output"))?;
        match changed {
            Some(id) if written.id != id => {
                return Err(fail("ti changed a different ticket").attach(written.id));
            }
            None if ticket_id(written.id.as_bytes()).is_none() => {
                return Err(fail("ti returned an invalid ticket id").attach(written.id));
            }
            Some(_) | None => {}
        }
        ticket = Some(written.id);
    }
    drop(buffer);
    ticket.ok_or_else(|| fail("ti did not run")).map(Some)
}

/// `ti <command> --ticket ID --json -- VALUE`, or `--clear` without value. `--` keeps value
/// such as negative priority from reading as option.
fn set_or_clear(command: &str, id: &str, value: Option<&str>) -> Vec<OsString> {
    value.map_or_else(
        || args([command, "--clear", "--ticket", id, "--json"]),
        |value| args([command, "--ticket", id, "--json", "--", value]),
    )
}

fn one_line_milestone(milestone: &str) -> RepositoryResult<&str> {
    let milestone = milestone.trim();
    if milestone.is_empty() || milestone.contains('\n') {
        return Err(fail("milestone must be one non-empty line"));
    }
    Ok(milestone)
}

/// `ti tag` splits its arguments at commas and whitespace.
fn valid_tag(tag: &str) -> bool {
    !tag.is_empty() && !tag.contains(|ch: char| ch == ',' || ch.is_whitespace())
}

/// Repository's effective `user.email`; empty value counts as unset.
fn effective_email(repo: &Repository) -> RepositoryResult<Option<String>> {
    Ok(repo
        .config()
        .get("user.email")
        .context(RepositoryError::Operation("reading user.email"))?
        .map(|email| email.trim().to_owned())
        .filter(|email| !email.is_empty()))
}

fn one_line_title(title: &str) -> RepositoryResult<&str> {
    let title = title.trim();
    if title.is_empty() || title.contains('\n') {
        return Err(fail("ticket title must be one non-empty line"));
    }
    Ok(title)
}

/// Ticket `ti … --json` wrote.
#[derive(Deserialize)]
struct Written {
    id: String,
}

fn args<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.into_iter().map(OsString::from).collect()
}

/// `ti edit --file` reads title from first line and description from rest.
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
    let output = ti_command(ti, worktree)
        .args(args)
        .output()
        .map_err(not_started)?;
    if !output.status.success() {
        return Err(failed(output.status, &output.stderr));
    }
    Ok(output.stdout)
}

/// `ti` in worktree, without input.
pub(super) fn ti_command(ti: &OsStr, worktree: &Path) -> Command {
    let mut command = Command::new(ti);
    command
        .current_dir(worktree)
        .stdin(Stdio::null())
        .env("NO_COLOR", "1")
        // Every change passes its content explicitly.
        // Editor `ti` still opened would take over GritUI's terminal, so make it fail instead.
        .env("EDITOR", "false")
        .env("VISUAL", "false");
    command
}

pub(super) fn not_started(error: io::Error) -> Report<RepositoryError> {
    if error.kind() == io::ErrorKind::NotFound {
        return fail("ti is not installed or not on PATH");
    }
    Report::<io::Error>::new(error).context(RepositoryError::Operation("running ti"))
}

/// `ti`'s error message, or its exit status when it printed none.
pub(super) fn failed(status: ExitStatus, stderr: &[u8]) -> Report<RepositoryError> {
    let stderr = String::from_utf8_lossy(stderr);
    let message = stderr.trim();
    let message = message.strip_prefix("Error: ").unwrap_or(message);
    let message = if message.is_empty() {
        status.to_string()
    } else {
        message.to_owned()
    };
    fail("ti failed").attach(message)
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

    use rusqlite::Connection;

    use super::*;
    use crate::{
        fixture::{git, init_repo},
        report::error_summary,
    };

    const ID: &str = "34c62a60-e199-4033-bc42-af68e8ef6923";

    /// Repository with `user.email`, optionally local store, and stand-in `ti` that records
    /// each run and answers with ticket `ID`.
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
                format!(
                    "#!/bin/sh\n\
                     {{ pwd; echo \"$EDITOR\"; printf '%s\\n' \"$@\"; echo; }} >> \"$0.log\"\n\
                     [ \"$1\" = init ] && exit 0\n\
                     [ \"$1\" = edit ] && cat \"$4\" > \"$0.buffer\"\n\
                     [ -f \"$0.fail\" ] && {{ echo 'Error: database is locked' >&2; exit 1; }}\n\
                     echo '{{\"id\":\"{ID}\"}}'\n"
                ),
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

        fn apply(&self, write: &TicketWrite) -> RepositoryResult<Option<String>> {
            apply(&self.target, write, self.ti.as_os_str())
        }

        fn change(&self, change: TicketChange) -> RepositoryResult<Option<String>> {
            let id = ID.to_owned();
            self.apply(&TicketWrite::Change { id, change })
        }

        /// Each run so far: working directory, `$EDITOR`, then each argument.
        fn runs(&self) -> Vec<Vec<String>> {
            let log = fs::read_to_string(self.ti.with_extension("log")).unwrap_or_default();
            log.split_terminator("\n\n")
                .map(|run| run.lines().map(str::to_owned).collect())
                .collect()
        }

        /// Run with `args` in worktree, with editor that fails.
        fn run(&self, args: &[&str]) -> Vec<String> {
            let worktree = fs::canonicalize(self.target.worktree()).expect("worktree path");
            [worktree.display().to_string(), "false".to_owned()]
                .into_iter()
                .chain(args.iter().map(|&arg| arg.to_owned()))
                .collect()
        }

        fn last_run(&self) -> Vec<String> {
            self.runs().pop().unwrap_or_default()
        }
    }

    #[test]
    fn changes_run_ti_with_explicit_arguments() {
        let fixture = Fixture::new(true);
        let cases = [
            (
                TicketChange::Lifecycle(TicketState::Assigned),
                &["state", "assigned", "--ticket", ID, "--json"][..],
            ),
            (
                TicketChange::AssignToMe,
                &["assign", "--ticket", ID, "--json", "--", "me@example.com"],
            ),
            (
                TicketChange::Assign(Some("ann@example.com".into())),
                &["assign", "--ticket", ID, "--json", "--", "ann@example.com"],
            ),
            (
                TicketChange::Assign(None),
                &["assign", "--clear", "--ticket", ID, "--json"],
            ),
            (
                TicketChange::Priority(Some(-1)),
                &["priority", "--ticket", ID, "--json", "--", "-1"],
            ),
            (
                TicketChange::Priority(None),
                &["priority", "--clear", "--ticket", ID, "--json"],
            ),
            (
                TicketChange::Milestone(Some(" v1 ".into())),
                &["milestone", "--ticket", ID, "--json", "--", "v1"],
            ),
            (
                TicketChange::Milestone(None),
                &["milestone", "--clear", "--ticket", ID, "--json"],
            ),
            (
                TicketChange::Comment("-x works".into()),
                &["comment", "--ticket", ID, "--json", "--", "-x works"],
            ),
        ];
        for (change, args) in cases {
            let id = fixture.change(change).expect("change applies");
            assert_eq!(id.as_deref(), Some(ID));
            assert_eq!(fixture.last_run(), fixture.run(args));
        }
    }

    #[test]
    fn edit_passes_title_and_description_in_a_file() {
        let fixture = Fixture::new(true);
        let edit = TicketChange::Edit {
            title: " Title ".into(),
            description: "\nFirst\n  indented\n\n".into(),
        };
        fixture.change(edit).expect("edit");
        let run = fixture.last_run();
        assert_eq!(
            run.get(2..5),
            Some(&["edit", "--json", "--file"].map(str::to_owned)[..])
        );
        assert_eq!(run.get(6..), Some(&["--", ID].map(str::to_owned)[..]));
        assert_eq!(
            fs::read_to_string(fixture.ti.with_extension("buffer")).expect("edit buffer"),
            "Title\n\nFirst\n  indented\n"
        );
    }

    #[test]
    fn create_passes_the_title_as_one_argument_and_returns_the_new_id() {
        let fixture = Fixture::new(true);
        let create = TicketWrite::Create {
            title: " --help me ".into(),
        };
        let id = fixture.apply(&create).expect("create");
        assert_eq!(id.as_deref(), Some(ID));
        assert_eq!(
            fixture.last_run(),
            fixture.run(&["new", "--title=--help me", "--json"])
        );

        let blank = TicketWrite::Create { title: " ".into() };
        let error = fixture.apply(&blank).expect_err("blank");
        assert_eq!(
            error_summary(&error),
            "ticket title must be one non-empty line"
        );
    }

    #[test]
    fn ti_stderr_becomes_the_error() {
        let fixture = Fixture::new(true);
        fs::write(fixture.ti.with_extension("fail"), "").expect("make ti fail");
        let resolve = TicketChange::Lifecycle(TicketState::Resolved);
        let error = fixture.change(resolve).expect_err("ti failure");
        assert_eq!(error_summary(&error), "ti failed (database is locked)");
    }

    #[test]
    fn tags_are_removed_then_added_in_two_runs() {
        let fixture = Fixture::new(true);
        let tags = |add: &[&str], remove: &[&str]| TicketChange::Tags {
            add: add.iter().map(|&tag| tag.to_owned()).collect(),
            remove: remove.iter().map(|&tag| tag.to_owned()).collect(),
        };
        fixture
            .change(tags(&["perf"], &["bug", "old"]))
            .expect("tags apply");
        assert_eq!(
            fixture.runs(),
            [
                fixture.run(&["tag", "--ticket", ID, "--json", "--remove=bug,old"]),
                fixture.run(&["tag", "--ticket", ID, "--json", "--", "perf"]),
            ]
        );

        let error = fixture
            .change(tags(&["two words"], &[]))
            .expect_err("a tag ti would split");
        assert_eq!(
            error_summary(&error),
            "a tag must be one word without commas (two words)"
        );
    }

    /// Local store with only `TicGit`'s schema version, as `ti init` leaves it.
    pub(in crate::repository::tickets) fn create_store(path: &Path) {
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
    fn init_runs_ti_init() {
        let fixture = Fixture::new(false);
        let id = fixture.apply(&TicketWrite::Init).expect("init");
        assert_eq!(id, None);
        assert_eq!(fixture.runs(), [fixture.run(&["init"])]);
    }

    #[test]
    fn writes_run_without_a_user_email_except_assign_to_me() {
        let fixture = Fixture::new(true);
        // Empty value in repository also hides any global identity.
        git(fixture.target.worktree(), &["config", "user.email", ""]);
        let create = TicketWrite::Create {
            title: "ticket".into(),
        };
        fixture.apply(&create).expect("create without email");

        let error = fixture
            .change(TicketChange::AssignToMe)
            .expect_err("no one to assign");
        assert_eq!(error_summary(&error), NO_EMAIL);
        assert_eq!(fixture.runs().len(), 1, "assign to me never ran");
    }

    #[test]
    fn without_a_local_store_tickets_stay_read_only() {
        let fixture = Fixture::new(false);
        let assign = TicketChange::Lifecycle(TicketState::Assigned);
        let error = fixture.change(assign).expect_err("no local store");
        assert_eq!(error_summary(&error), READ_ONLY);
        assert!(fixture.runs().is_empty(), "ti never ran");
    }
}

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
use crate::repository::branches;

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
    /// Create `branch` at HEAD and check it out, then make ticket `id` current, in progress
    /// and assigned to `user.email`.
    Start {
        id: String,
        branch: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TicketChange {
    /// The exact lifecycle state; `TicGit` sets the matching open or closed status.
    Lifecycle(TicketState),
    /// Assign the repository's effective `user.email`, leaving the lifecycle unchanged.
    AssignToMe,
    /// Assign this email, or clear the assignee.
    Assign(Option<String>),
    /// Set or clear the priority; lower is more important.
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
        TicketWrite::Change { id, .. } | TicketWrite::Start { id, .. } => Some(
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
    if let (TicketWrite::Start { branch, .. }, Some(id)) = (write, id) {
        return start_work(target, &repo, ti, id, branch, &email).map(Some);
    }

    // Keep the edit buffer alive until `ti` has read it.
    let mut buffer = None;
    let mut expect = Expect::Nothing;
    let calls: Vec<Vec<OsString>> = match (write, id) {
        (TicketWrite::Create { title }, _) => {
            let title = one_line_title(title)?;
            expect = Expect::State(TicketState::New);
            // `--title=` keeps a title that starts with `-` from reading as an option.
            vec![args(["new", &format!("--title={title}"), "--json"])]
        }
        // `Init` and `Start` returned above.
        (TicketWrite::Init | TicketWrite::Start { .. }, _) | (TicketWrite::Change { .. }, None) => {
            return Err(fail("invalid ticket id"));
        }
        (TicketWrite::Change { change, .. }, Some(id)) => match change {
            TicketChange::Lifecycle(state) => {
                expect = Expect::State(*state);
                vec![args(["state", state.as_str(), "--ticket", id, "--json"])]
            }
            TicketChange::AssignToMe => {
                let call = args(["assign", "--ticket", id, "--json", "--", &email]);
                expect = Expect::Assigned(Some(email));
                vec![call]
            }
            TicketChange::Assign(assignee) => {
                expect = Expect::Assigned(assignee.clone());
                vec![set_or_clear("assign", id, assignee.as_deref())]
            }
            TicketChange::Priority(priority) => {
                expect = Expect::Priority(*priority);
                let value = priority.map(|priority| priority.to_string());
                vec![set_or_clear("priority", id, value.as_deref())]
            }
            TicketChange::Milestone(milestone) => {
                let milestone = milestone.as_deref().map(one_line_milestone).transpose()?;
                expect = Expect::Milestone(milestone.map(str::to_owned));
                vec![set_or_clear("milestone", id, milestone)]
            }
            TicketChange::Tags { add, remove } => {
                if add.is_empty() && remove.is_empty() {
                    return Err(fail("no tag changes"));
                }
                if let Some(tag) = add.iter().chain(remove).find(|tag| !valid_tag(tag)) {
                    return Err(fail("a tag must be one word without commas").attach(tag.clone()));
                }
                expect = Expect::Tags {
                    add: add.clone(),
                    remove: remove.clone(),
                };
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
        },
    };

    let mut ticket = None;
    for call in &calls {
        ticket = Some(run_for(ti, target.worktree(), call, id)?);
    }
    drop(buffer);
    let ticket = ticket.ok_or_else(|| fail("ti did not run"))?;
    expect.check(&ticket)?;
    Ok(Some(ticket.id))
}

/// Runs `ti` and reads the ticket it printed: ticket `id`, or a new one when `id` is `None`.
fn run_for(
    ti: &OsStr,
    worktree: &Path,
    args: &[OsString],
    id: Option<&str>,
) -> RepositoryResult<Written> {
    let output = run(ti, worktree, args)?;
    let written: Written =
        serde_json::from_slice(&output).context(RepositoryError::Operation("reading ti output"))?;
    match id {
        Some(id) if written.id != id => {
            Err(fail("ti changed a different ticket").attach(written.id))
        }
        None if ticket_id(written.id.as_bytes()).is_none() => {
            Err(fail("ti returned an invalid ticket id").attach(written.id))
        }
        Some(_) | None => Ok(written),
    }
}

/// Creates `branch` at HEAD and checks it out, then runs `ti checkout` for ticket `id` and
/// moves it to in-progress and to `email` where it is not already. The branch stays when a
/// later step fails, and the error says so.
fn start_work(
    target: &SessionTarget,
    repo: &Repository,
    ti: &OsStr,
    id: &str,
    branch: &str,
    email: &str,
) -> RepositoryResult<String> {
    let head = repo
        .references()
        .head()
        .context(RepositoryError::Operation("reading HEAD"))?;
    let head = head
        .oid()
        .ok_or_else(|| fail("commit something before starting work on a ticket"))?
        .to_string();
    branches::create(target, branch, &head, None, true)?;

    let ticket = take_ticket(ti, target.worktree(), id, email)
        .attach_with(|| format!("branch {branch} was created and checked out"))?;
    Ok(ticket.id)
}

/// Makes ticket `id` current with `ti checkout`, then moves it to in-progress and assigns it to
/// `email` where it is not already.
fn take_ticket(ti: &OsStr, worktree: &Path, id: &str, email: &str) -> RepositoryResult<Written> {
    let mut ticket = run_for(ti, worktree, &args(["checkout", id, "--json"]), Some(id))?;
    if ticket.state != TicketState::InProgress.as_str() {
        let state = args([
            "state",
            TicketState::InProgress.as_str(),
            "--ticket",
            id,
            "--json",
        ]);
        ticket = run_for(ti, worktree, &state, Some(id))?;
        Expect::State(TicketState::InProgress).check(&ticket)?;
    }
    if ticket.assigned.as_deref() != Some(email) {
        let assign = args(["assign", "--ticket", id, "--json", "--", email]);
        ticket = run_for(ti, worktree, &assign, Some(id))?;
        Expect::Assigned(Some(email.to_owned())).check(&ticket)?;
    }
    Ok(ticket)
}

/// `ti <command> --ticket ID --json -- VALUE`, or `--clear` without a value. `--` keeps a value
/// such as a negative priority from reading as an option.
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

/// What the ticket `ti` printed last must show for a write to count as applied.
enum Expect {
    Nothing,
    State(TicketState),
    Assigned(Option<String>),
    Priority(Option<i64>),
    Milestone(Option<String>),
    /// Tags that must be present, and tags that must be gone.
    Tags {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

impl Expect {
    fn check(self, ticket: &Written) -> RepositoryResult<()> {
        let unset = |value: Option<String>| value.unwrap_or_else(|| "none".to_owned());
        match self {
            Self::State(state) if ticket.state != state.as_str() => {
                Err(fail("ti did not apply the state").attach(ticket.state.clone()))
            }
            Self::Assigned(assigned) if ticket.assigned != assigned => {
                Err(fail("ti did not apply the assignee").attach(unset(assigned)))
            }
            Self::Priority(priority) if ticket.priority != priority => {
                let priority = priority.map(|priority| priority.to_string());
                Err(fail("ti did not apply the priority").attach(unset(priority)))
            }
            Self::Milestone(milestone) if ticket.milestone != milestone => {
                Err(fail("ti did not apply the milestone").attach(unset(milestone)))
            }
            Self::Tags { add, remove } => {
                let wrong = add
                    .iter()
                    .find(|tag| !ticket.tags.contains(tag))
                    .or_else(|| remove.iter().find(|tag| ticket.tags.contains(tag)));
                wrong.map_or(Ok(()), |tag| {
                    Err(fail("ti did not apply the tags").attach(tag.clone()))
                })
            }
            Self::Nothing
            | Self::State(_)
            | Self::Assigned(_)
            | Self::Priority(_)
            | Self::Milestone(_) => Ok(()),
        }
    }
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
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default)]
    milestone: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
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
                 echo \"$*\" >> \"$0.log\"\n\
                 [ \"$1\" = init ] && { [ -f \"$0.db\" ] && cp \"$0.db\" .git/git-meta.sqlite; exit 0; }\n\
                 [ \"$1\" = edit ] && cat \"$4\" > \"$0.buffer\"\n\
                 [ -f \"$0.fail\" ] && { echo 'Error: database is locked' >&2; exit 1; }\n\
                 if [ -f \"$0.json.$1\" ]; then cat \"$0.json.$1\"; else cat \"$0.json\"; fi\n",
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

        /// Answers every run with this ticket: `fields` follow its id and `new` state.
        fn answer(&self, fields: &str) {
            fs::write(
                self.ti.with_extension("json"),
                format!(r#"{{"id":"{ID}","state":"new",{fields}}}"#),
            )
            .expect("write ti answer");
        }

        fn change(&self, change: TicketChange) -> RepositoryResult<Option<String>> {
            let write = TicketWrite::Change {
                id: ID.to_owned(),
                change,
            };
            apply(&self.target, &write, self.ti.as_os_str())
        }

        /// Every run so far, its arguments joined by spaces.
        fn runs(&self) -> Vec<String> {
            fs::read_to_string(self.ti.with_extension("log")).map_or_else(
                |_| Vec::new(),
                |text| text.lines().map(str::to_owned).collect(),
            )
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

    #[test]
    fn fields_are_set_or_cleared_with_explicit_arguments() {
        let fixture = Fixture::new(true);
        let cases = [
            (
                TicketChange::Assign(Some("ann@example.com".into())),
                r#""assigned":"ann@example.com""#,
                &["assign", "--ticket", ID, "--json", "--", "ann@example.com"][..],
            ),
            (
                TicketChange::Assign(None),
                r#""assigned":null"#,
                &["assign", "--clear", "--ticket", ID, "--json"],
            ),
            (
                TicketChange::Priority(Some(-1)),
                r#""priority":-1"#,
                &["priority", "--ticket", ID, "--json", "--", "-1"],
            ),
            (
                TicketChange::Priority(None),
                r#""priority":null"#,
                &["priority", "--clear", "--ticket", ID, "--json"],
            ),
            (
                TicketChange::Milestone(Some(" v1 ".into())),
                r#""milestone":"v1""#,
                &["milestone", "--ticket", ID, "--json", "--", "v1"],
            ),
            (
                TicketChange::Milestone(None),
                r#""milestone":null"#,
                &["milestone", "--clear", "--ticket", ID, "--json"],
            ),
        ];
        for (change, answer, args) in cases {
            fixture.answer(answer);
            let id = fixture.change(change).expect("change applies");
            assert_eq!(id.as_deref(), Some(ID));
            fixture.expect_args(args);
        }

        fixture.answer(r#""priority":2"#);
        let error = fixture
            .change(TicketChange::Priority(Some(1)))
            .expect_err("a priority ti did not apply");
        assert_eq!(error_summary(&error), "ti did not apply the priority (1)");
        fixture.answer(r#""assigned":"ann@example.com""#);
        let error = fixture
            .change(TicketChange::Assign(None))
            .expect_err("an assignee ti did not clear");
        assert_eq!(
            error_summary(&error),
            "ti did not apply the assignee (none)"
        );
    }

    #[test]
    fn tags_are_removed_then_added_in_two_runs_and_checked() {
        let fixture = Fixture::new(true);
        fixture.answer(r#""tags":["perf","ui"]"#);
        let tags = TicketChange::Tags {
            add: vec!["perf".into()],
            remove: vec!["bug".into(), "old".into()],
        };
        fixture.change(tags).expect("tags apply");
        assert_eq!(
            fixture.runs(),
            [
                format!("tag --ticket {ID} --json --remove=bug,old"),
                format!("tag --ticket {ID} --json -- perf"),
            ]
        );

        let error = fixture
            .change(TicketChange::Tags {
                add: vec!["ux".into()],
                remove: Vec::new(),
            })
            .expect_err("a tag ti did not add");
        assert_eq!(error_summary(&error), "ti did not apply the tags (ux)");
        let error = fixture
            .change(TicketChange::Tags {
                add: vec!["two words".into()],
                remove: Vec::new(),
            })
            .expect_err("a tag ti would split");
        assert_eq!(
            error_summary(&error),
            "a tag must be one word without commas (two words)"
        );
        assert_eq!(fixture.runs().len(), 3, "only valid changes ran");
    }

    /// Answers `ti <command>` with ticket `ID` in `state`, assigned to `assigned` (JSON).
    fn answer_command(fixture: &Fixture, command: &str, state: &str, assigned: &str) {
        fs::write(
            fixture.ti.with_extension(format!("json.{command}")),
            format!(r#"{{"id":"{ID}","state":"{state}","assigned":{assigned}}}"#),
        )
        .expect("write ti answer");
    }

    /// A fixture whose repository has a commit with `file` in it, then `file` changed in the
    /// worktree.
    fn committed_fixture() -> Fixture {
        let fixture = Fixture::new(true);
        let worktree = fixture.target.worktree();
        fs::write(worktree.join("file"), "committed\n").expect("write file");
        crate::fixture::stage_and_commit(worktree, "file", "initial");
        fs::write(worktree.join("file"), "changed\n").expect("change file");
        fixture
    }

    fn start(fixture: &Fixture, branch: &str) -> RepositoryResult<Option<String>> {
        let write = TicketWrite::Start {
            id: ID.to_owned(),
            branch: branch.to_owned(),
        };
        apply(&fixture.target, &write, fixture.ti.as_os_str())
    }

    fn head(fixture: &Fixture) -> String {
        git(fixture.target.worktree(), &["symbolic-ref", "HEAD"])
            .trim()
            .to_owned()
    }

    #[test]
    fn start_branches_from_head_keeps_changes_and_moves_the_ticket_to_me() {
        let fixture = committed_fixture();
        answer_command(&fixture, "checkout", "new", "null");
        answer_command(&fixture, "state", "in-progress", "null");
        answer_command(&fixture, "assign", "in-progress", r#""me@example.com""#);
        let id = start(&fixture, "t/34c62a-plan").expect("start work");
        assert_eq!(id.as_deref(), Some(ID));
        assert_eq!(head(&fixture), "refs/heads/t/34c62a-plan");
        assert_eq!(
            fs::read_to_string(fixture.target.worktree().join("file")).expect("read file"),
            "changed\n",
            "the worktree change came along"
        );
        assert_eq!(
            fixture.runs(),
            [
                format!("checkout {ID} --json"),
                format!("state in-progress --ticket {ID} --json"),
                format!("assign --ticket {ID} --json -- me@example.com"),
            ]
        );
    }

    #[test]
    fn start_skips_what_the_ticket_already_has_and_never_reuses_a_branch() {
        let fixture = committed_fixture();
        answer_command(&fixture, "checkout", "in-progress", r#""me@example.com""#);
        start(&fixture, "t/34c62a").expect("start work");
        assert_eq!(fixture.runs(), [format!("checkout {ID} --json")]);

        git(fixture.target.worktree(), &["checkout", "-q", "main"]);
        let error = start(&fixture, "t/34c62a").expect_err("the branch exists");
        assert!(
            error_summary(&error).starts_with("creating branch"),
            "{}",
            error_summary(&error)
        );
        assert_eq!(fixture.runs().len(), 1, "ti did not run again");
        assert_eq!(head(&fixture), "refs/heads/main");
    }

    #[test]
    fn a_failed_ti_after_the_branch_says_the_branch_exists() {
        let fixture = committed_fixture();
        fs::write(fixture.ti.with_extension("fail"), "").expect("make ti fail");
        let error = start(&fixture, "t/34c62a").expect_err("ti failed");
        let summary = error_summary(&error);
        assert!(summary.starts_with("ti failed"), "{summary}");
        assert!(
            summary.contains("branch t/34c62a was created and checked out"),
            "{summary}"
        );
        assert_eq!(head(&fixture), "refs/heads/t/34c62a");
    }

    #[test]
    fn start_needs_a_commit_to_branch_from() {
        let fixture = Fixture::new(true);
        let error = start(&fixture, "t/34c62a").expect_err("unborn HEAD");
        assert_eq!(
            error_summary(&error),
            "commit something before starting work on a ticket"
        );
        assert!(fixture.runs().is_empty(), "ti never ran");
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

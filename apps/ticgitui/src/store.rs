use std::{
    io::Write,
    path::Path,
    process::{Command, ExitStatus},
};

use rootcause::{Report, prelude::ResultExt};
use thiserror::Error;
use ticgit_lib::{NewTicketOpts, Ticket, TicketState, TicketStore};
use uuid::Uuid;

use crate::{
    board::{AuthorNames, Lane},
    ticket::CreateMode,
};

#[derive(Debug, Error)]
pub(crate) enum TicketError {
    #[error("TicGit is not initialized in this repository; run `ti init` first")]
    NotInitialized,
    #[error("title is required")]
    MissingTitle,
    #[error("comment cannot be empty")]
    EmptyComment,
    #[error("editor exited with {0}")]
    EditorExit(ExitStatus),
    #[error("{0}")]
    Operation(&'static str),
}

type TicketResult<T> = Result<T, Report<TicketError>>;

pub(crate) enum Job {
    List,
    Create { title: String, mode: CreateMode },
    Move { id: Uuid, lane: Lane },
    Archive(Uuid),
    Comment { id: Uuid, body: String },
    Edit { id: Uuid, contents: String },
}

pub(crate) struct Snapshot {
    pub(crate) tickets: TicketResult<Vec<Ticket>>,
    pub(crate) followup: Followup,
}

pub(crate) enum Followup {
    None,
    Close,
    Created { id: Uuid, mode: CreateMode },
    Moved { id: Uuid, lane: Lane },
}

pub(crate) struct Repository {
    store: TicketStore,
    default_author: Option<String>,
}

impl Repository {
    pub(crate) fn open(path: &Path) -> TicketResult<(Self, AuthorNames)> {
        let git =
            gix::discover(path).context(TicketError::Operation("discovering Git repository"))?;
        let session = ticgit_lib::Session::open(git.path())
            .context(TicketError::Operation("opening Git metadata"))?;
        let project = session.target(&ticgit_lib::Target::project());
        if project
            .get_value(ticgit_lib::keys::SCHEMA_VERSION_KEY)
            .context(TicketError::Operation("checking TicGit metadata"))?
            .is_none()
        {
            return Err(Report::new(TicketError::NotInitialized));
        }
        let store = TicketStore::from_session(session)
            .context(TicketError::Operation("opening TicGit metadata"))?;
        let default_author = git_output(path, &["config", "--get", "user.email"])
            .as_deref()
            .and_then(first_line);
        let mut author_names = AuthorNames::new();
        if let (Some(email), Some(name)) = (
            &default_author,
            git_output(path, &["config", "--get", "user.name"])
                .as_deref()
                .and_then(first_line),
        ) {
            author_names.insert(email.clone(), name);
        }
        if let Some(output) = git_output(path, &["log", "--format=%an%x00%ae"]) {
            for line in output.lines() {
                if let Some((name, email)) = line.split_once('\0') {
                    author_names
                        .entry(email.to_owned())
                        .or_insert_with(|| name.to_owned());
                }
            }
        }
        Ok((
            Self {
                store,
                default_author,
            },
            author_names,
        ))
    }

    pub(crate) fn run(&self, job: Job, path: &Path) -> TicketResult<Snapshot> {
        let followup = match job {
            Job::List => Followup::None,
            Job::Create { title, mode } => {
                let id = self.create(&title)?;
                Followup::Created { id, mode }
            }
            Job::Move { id, lane } => {
                self.move_to(id, lane.canonical_state())?;
                Followup::Moved { id, lane }
            }
            Job::Archive(id) => {
                self.move_to(id, TicketState::Invalid)?;
                Followup::Close
            }
            Job::Comment { id, body } => {
                self.comment(id, &body)?;
                Followup::Close
            }
            Job::Edit { id, contents } => {
                self.edit(id, &contents)?;
                Followup::None
            }
        };
        let tickets = self
            .store
            .list()
            .context(TicketError::Operation("loading TicGit tickets"))
            .attach_with(|| format!("repository: {}", path.display()));
        Ok(Snapshot { tickets, followup })
    }

    fn create(&self, title: &str) -> TicketResult<Uuid> {
        let title = valid_title(title)?;
        let assigned = self
            .default_author
            .as_deref()
            .and_then(nonempty)
            .map(str::to_owned);
        let ticket = self
            .store
            .create(
                title,
                NewTicketOpts {
                    assigned,
                    ..Default::default()
                },
            )
            .context(TicketError::Operation("creating ticket"))
            .attach_with(|| format!("title: {title}"))?;
        Ok(ticket.id)
    }

    fn move_to(&self, id: Uuid, state: TicketState) -> TicketResult<()> {
        self.store
            .set_lifecycle(&id, state.status(), state)
            .context(TicketError::Operation("moving ticket"))
            .attach_with(|| format!("ticket: {id}; destination: {state}"))
    }

    fn comment(&self, id: Uuid, body: &str) -> TicketResult<()> {
        let Some(body) = nonempty(body) else {
            return Err(Report::<TicketError>::new(TicketError::EmptyComment).attach(id));
        };
        self.store
            .add_comment(&id, body)
            .context(TicketError::Operation("adding comment"))
            .attach_with(|| format!("ticket: {id}"))
    }

    fn edit(&self, id: Uuid, contents: &str) -> TicketResult<()> {
        let edited = edit_text(contents).attach_with(|| format!("ticket: {id}"))?;
        let mut lines = edited.lines();
        let title = valid_title(lines.next().unwrap_or_default())
            .attach_with(|| format!("ticket: {id}"))?;
        let description = lines.collect::<Vec<_>>().join("\n");
        self.store
            .set_title(&id, title)
            .context(TicketError::Operation("saving title"))
            .attach_with(|| format!("ticket: {id}"))?;
        self.store
            .set_description(&id, nonempty(&description))
            .context(TicketError::Operation("saving description"))
            .attach_with(|| format!("ticket: {id}"))
    }
}

fn git_output(path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8_lossy(&output.stdout);
    nonempty(&output).map(str::to_owned)
}

fn edit_text(contents: &str) -> TicketResult<String> {
    let mut file =
        tempfile::NamedTempFile::new().context(TicketError::Operation("creating editor buffer"))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.flush())
        .context(TicketError::Operation("writing editor buffer"))
        .attach_with(|| file.path().display().to_string())?;
    let editor = std::env::var_os("VISUAL")
        .or_else(|| std::env::var_os("EDITOR"))
        .unwrap_or_else(|| "hx".into());
    let status = Command::new(&editor)
        .arg(file.path())
        .status()
        .context(TicketError::Operation("launching editor"))
        .attach_with(|| editor.to_string_lossy().into_owned())?;
    if !status.success() {
        return Err(Report::new(TicketError::EditorExit(status)));
    }
    std::fs::read_to_string(file.path())
        .context(TicketError::Operation("reading editor buffer"))
        .attach_with(|| file.path().display().to_string())
}

fn valid_title(title: &str) -> TicketResult<&str> {
    nonempty(title).ok_or_else(|| Report::new(TicketError::MissingTitle))
}

fn nonempty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn first_line(output: &str) -> Option<String> {
    output.lines().next().map(str::to_owned)
}

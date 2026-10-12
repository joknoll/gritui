use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use ticgit_lib::{NewTicketOpts, Ticket, TicketState, TicketStore};
use uuid::Uuid;

pub struct TicketDraft {
    pub title: String,
    pub description: String,
    pub assigned: String,
    pub priority: String,
    pub tags: String,
}

impl TicketDraft {
    pub fn from_ticket(ticket: &Ticket) -> Self {
        Self {
            title: ticket.title.clone(),
            description: ticket.description.clone().unwrap_or_default(),
            assigned: ticket.assigned.clone().unwrap_or_default(),
            priority: ticket.priority.map(|value| value.to_string()).unwrap_or_default(),
            tags: ticket.tags.iter().cloned().collect::<Vec<_>>().join(","),
        }
    }

    fn tags(&self) -> BTreeSet<String> {
        self.tags
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn priority(&self) -> Result<Option<i64>> {
        if self.priority.trim().is_empty() {
            Ok(None)
        } else {
            self.priority
                .trim()
                .parse()
                .map(Some)
                .context("priority must be an integer")
        }
    }
}

pub struct Repository {
    store: TicketStore,
    author_names: BTreeMap<String, String>,
    default_author: Option<String>,
}

impl Repository {
    pub fn open(path: &Path) -> Result<Self> {
        let git = gix::discover(path).context("no Git repository found from the requested path")?;
        let session = ticgit_lib::Session::open(git.path()).context("opening Git metadata")?;
        let project = session.target(&ticgit_lib::Target::project());
        if project
            .get_value(ticgit_lib::keys::SCHEMA_VERSION_KEY)
            .context("checking TicGit metadata")?
            .is_none()
        {
            anyhow::bail!("TicGit is not initialized in this repository; run `ti init` first");
        }
        let store = TicketStore::from_session(session).context("opening TicGit metadata")?;
        let default_author = git_output(path, &["config", "--get", "user.email"])
            .and_then(|output| output.lines().next().map(str::to_owned));
        let default_name = git_output(path, &["config", "--get", "user.name"])
            .and_then(|output| output.lines().next().map(str::to_owned));
        let mut author_names = BTreeMap::new();
        if let (Some(email), Some(name)) = (&default_author, default_name) {
            author_names.insert(email.clone(), name);
        }
        if let Some(output) = git_output(path, &["log", "--format=%an%x00%ae"]) {
            for line in output.lines() {
                if let Some((name, email)) = line.split_once('\0') {
                    author_names.entry(email.to_owned()).or_insert_with(|| name.to_owned());
                }
            }
        }
        Ok(Self { store, author_names, default_author })
    }

    pub fn author_names(&self) -> BTreeMap<String, String> {
        self.author_names.clone()
    }

    pub fn default_author(&self) -> Option<&str> {
        self.default_author.as_deref()
    }

    pub fn list(&self) -> Result<Vec<Ticket>> {
        self.store.list().context("loading TicGit tickets")
    }

    pub fn create(&self, draft: &TicketDraft) -> Result<Uuid> {
        if draft.title.trim().is_empty() {
            anyhow::bail!("title is required");
        }
        let tags = draft.tags().into_iter().collect();
        let assigned = nonempty(&draft.assigned).map(str::to_owned);
        let ticket = self
            .store
            .create(
                draft.title.trim(),
                NewTicketOpts {
                    tags,
                    assigned,
                    ..Default::default()
                },
            )
            .context("creating ticket")?;
        self.store
            .set_description(&ticket.id, nonempty(&draft.description))?;
        self.store.set_priority(&ticket.id, draft.priority()?)?;
        Ok(ticket.id)
    }

    pub fn update(&self, id: Uuid, before: &Ticket, draft: &TicketDraft) -> Result<()> {
        if draft.title.trim().is_empty() {
            anyhow::bail!("title is required");
        }
        self.store.set_title(&id, draft.title.trim())?;
        self.store
            .set_description(&id, nonempty(&draft.description))?;
        self.store.set_assigned(&id, nonempty(&draft.assigned))?;
        self.store.set_priority(&id, draft.priority()?)?;

        let desired = draft.tags();
        for tag in before.tags.difference(&desired) {
            self.store.remove_tag(&id, tag)?;
        }
        for tag in desired.difference(&before.tags) {
            self.store.add_tag(&id, tag)?;
        }
        Ok(())
    }

    pub fn move_to(&self, id: Uuid, state: TicketState) -> Result<()> {
        self.store
            .set_lifecycle(&id, state.status(), state)
            .context("moving ticket")
    }

    pub fn comment(&self, id: Uuid, body: &str) -> Result<()> {
        if body.trim().is_empty() {
            anyhow::bail!("comment cannot be empty");
        }
        self.store.add_comment(&id, body.trim()).context("adding comment")
    }
}

fn git_output(path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn nonempty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

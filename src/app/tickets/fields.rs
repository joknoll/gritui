//! Ticket fields with a value to choose or type: the assignee and milestone through the picker,
//! the priority and tags through the one-line prompt.
use std::collections::BTreeSet;

use super::{Board, TicketPrompt};
use crate::app::{
    overlay::Foreground,
    picker::{Candidate, Pick, Picker},
    update::Reducer,
};
use crate::repository::TicketChange;

/// What a picker chooses for ticket `id`, titled `title`, whose value is now `current`.
pub(in crate::app) enum TicketPick {
    Assignee {
        id: String,
        title: String,
        current: Option<String>,
    },
    Milestone {
        id: String,
        title: String,
        current: Option<String>,
    },
}

impl TicketPick {
    pub(in crate::app) fn heading(&self) -> String {
        match self {
            Self::Assignee { title, .. } => format!("Assign {title}"),
            Self::Milestone { title, .. } => format!("Milestone for {title}"),
        }
    }
}

impl Reducer<'_> {
    pub(in crate::app::tickets) fn open_assignee_picker(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let current = ticket.assigned.clone();
        let candidates = assignee_candidates(&self.app.tickets, current.as_deref());
        let purpose = TicketPick::Assignee {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            current,
        };
        if self.can_write_tickets() {
            let picker = Picker::new(purpose, candidates);
            self.app.open_overlay(Foreground::Picker(picker));
        }
        true
    }

    pub(in crate::app::tickets) fn open_milestone_picker(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let current = ticket.milestone.clone();
        let candidates = milestone_candidates(&self.app.tickets, current.as_deref());
        let purpose = TicketPick::Milestone {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            current,
        };
        if self.can_write_tickets() {
            let picker = Picker::new(purpose, candidates);
            self.app.open_overlay(Foreground::Picker(picker));
        }
        true
    }

    pub(in crate::app::tickets) fn open_priority_prompt(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let text = ticket
            .priority
            .map_or_else(String::new, |priority| priority.to_string());
        let purpose = TicketPrompt::Priority {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            current: ticket.priority,
        };
        if self.can_write_tickets() {
            self.app.open_prompt(purpose, &text);
        }
        true
    }

    pub(in crate::app::tickets) fn open_tags_prompt(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let text = ticket.tags.join(" ");
        let purpose = TicketPrompt::Tags {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            current: ticket.tags.clone(),
        };
        if self.can_write_tickets() {
            self.app.open_prompt(purpose, &text);
        }
        true
    }

    /// Uses a picker's choice; reports whether the picker can close. Typed assignees must be an
    /// email or a `ti users` nick.
    pub(in crate::app) fn submit_ticket_pick(&mut self, purpose: &TicketPick, pick: Pick) -> bool {
        match purpose {
            TicketPick::Assignee { id, current, .. } => {
                let assignee = match pick {
                    Pick::Value(value) => value.map(str::to_owned),
                    Pick::Typed(text) => {
                        let Some(email) = self.typed_assignee(text) else {
                            self.app
                                .chrome
                                .notify("Unknown user; type an email or a ti users nick");
                            return false;
                        };
                        Some(email)
                    }
                };
                assignee == *current
                    || self.write_ticket(id.clone(), TicketChange::Assign(assignee), None)
            }
            TicketPick::Milestone { id, current, .. } => {
                let milestone = match pick {
                    Pick::Value(value) => value.map(str::to_owned),
                    Pick::Typed(text) => Some(text.to_owned()),
                };
                milestone == *current
                    || self.write_ticket(id.clone(), TicketChange::Milestone(milestone), None)
            }
        }
    }

    /// The email for a typed assignee: an email as `ti` accepts it, or a known nick.
    fn typed_assignee(&self, text: &str) -> Option<String> {
        if text.contains('@') {
            return valid_email(text).then(|| text.to_owned());
        }
        self.app
            .tickets
            .users()
            .email_for_nick(text)
            .map(str::to_owned)
    }

    /// An empty priority clears it; anything else must be a whole number.
    pub(in crate::app::tickets) fn submit_ticket_priority(
        &mut self,
        id: &str,
        current: Option<i64>,
        text: &str,
    ) -> bool {
        let priority = if text.is_empty() {
            None
        } else if let Ok(priority) = text.parse() {
            Some(priority)
        } else {
            self.app.chrome.notify("Priority must be a whole number");
            return false;
        };
        priority == current
            || self.write_ticket(id.to_owned(), TicketChange::Priority(priority), None)
    }

    /// Sends the tags added to and removed from `current`; the text lists the tags to keep,
    /// separated by spaces or commas.
    pub(in crate::app::tickets) fn submit_ticket_tags(
        &mut self,
        id: &str,
        current: &[String],
        text: &str,
    ) -> bool {
        let mut tags = Vec::new();
        for tag in text.split(|ch: char| ch == ',' || ch.is_whitespace()) {
            if !tag.is_empty() && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        let add: Vec<String> = tags
            .iter()
            .filter(|tag| !current.iter().any(|current| current == *tag))
            .map(|&tag| tag.to_owned())
            .collect();
        let remove: Vec<String> = current
            .iter()
            .filter(|current| !tags.contains(&current.as_str()))
            .cloned()
            .collect();
        if add.is_empty() && remove.is_empty() {
            return true;
        }
        self.write_ticket(id.to_owned(), TicketChange::Tags { add, remove }, None)
    }
}

/// "Unassigned" when someone is, then you, the `ti users` emails, and everyone else the board
/// mentions, each once.
fn assignee_candidates(board: &Board, current: Option<&str>) -> Vec<Candidate> {
    let users = board.users();
    let mut candidates = Vec::new();
    if current.is_some() {
        candidates.push(Candidate {
            value: None,
            label: "Unassigned".to_owned(),
            detail: String::new(),
        });
    }
    let mentioned = board.tickets().iter().flat_map(|ticket| {
        ticket
            .assigned
            .iter()
            .chain(&ticket.created_by)
            .chain(ticket.comments.iter().map(|comment| &comment.author))
            .map(String::as_str)
    });
    let mut seen = BTreeSet::new();
    for email in users
        .me()
        .into_iter()
        .chain(users.emails())
        .chain(mentioned)
    {
        if !valid_email(email) || !seen.insert(email) {
            continue;
        }
        let name = users.name(email);
        let mut detail = if name == email { "" } else { email }.to_owned();
        if users.me() == Some(email) {
            detail.push_str(if detail.is_empty() { "you" } else { " · you" });
        }
        candidates.push(Candidate {
            value: Some(email.to_owned()),
            label: name.to_owned(),
            detail,
        });
    }
    candidates
}

/// "No milestone" when one is set, then every milestone on the board.
fn milestone_candidates(board: &Board, current: Option<&str>) -> Vec<Candidate> {
    let clear = current.map(|_| Candidate {
        value: None,
        label: "No milestone".to_owned(),
        detail: String::new(),
    });
    let milestones: BTreeSet<&str> = board
        .tickets()
        .iter()
        .filter_map(|ticket| ticket.milestone.as_deref())
        .collect();
    clear
        .into_iter()
        .chain(milestones.into_iter().map(|milestone| Candidate {
            value: Some(milestone.to_owned()),
            label: milestone.to_owned(),
            detail: String::new(),
        }))
        .collect()
}

/// `user@domain.tld`, as `ti assign` accepts it.
fn valid_email(email: &str) -> bool {
    let mut parts = email.split('@');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(local), Some(domain), None) => {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        }
        _ => false,
    }
}

//! Starting work on a ticket: a branch at HEAD named after it, checked out, with the ticket
//! current, in progress and assigned to you.
use crate::app::update::Reducer;
use crate::repository::{Ticket, TicketWrite};

use super::TicketPrompt;

/// Longest slug in a suggested branch name, cut at a word boundary.
const SLUG_LIMIT: usize = 40;

impl Reducer<'_> {
    /// Asks for the branch name, suggesting one from the ticket.
    pub(in crate::app::tickets) fn open_start_work(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let name = branch_name(ticket);
        let purpose = TicketPrompt::StartWork {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
        };
        if !self.operation_running() && self.can_write_tickets() {
            self.app.open_prompt(purpose, &name);
        }
        true
    }

    pub(in crate::app::tickets) fn start_work(&mut self, id: &str, branch: &str) -> bool {
        if self.operation_running() {
            return false;
        }
        let write = TicketWrite::Start {
            id: id.to_owned(),
            branch: branch.to_owned(),
        };
        self.send_ticket_write(write, Some("Started work on the ticket"), false)
    }

    /// Branch changes wait for a running operation, such as a push, as other git writes do.
    fn operation_running(&mut self) -> bool {
        let running = self.app.operations.running();
        if running {
            self.app
                .chrome
                .notify("Wait for the current operation before changing the repository");
        }
        running
    }
}

/// `t/<short id>-<slug>`: the first six characters of the UUID, as `ti` shows it, then the
/// title in lowercase ASCII letters and digits joined by dashes.
fn branch_name(ticket: &Ticket) -> String {
    let short = ticket.id.get(..6).unwrap_or(&ticket.id);
    let mut slug = String::new();
    for word in ticket
        .title
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        if slug.len() + word.len() + 1 > SLUG_LIMIT {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word.to_ascii_lowercase());
    }
    if slug.is_empty() {
        format!("t/{short}")
    } else {
        format!("t/{short}-{slug}")
    }
}

#[cfg(test)]
mod tests {
    use super::branch_name;
    use crate::repository::Ticket;

    fn named(title: &str) -> String {
        branch_name(&Ticket {
            id: "34c62a60-e199-4033-bc42-af68e8ef6923".to_owned(),
            title: title.to_owned(),
            ..Ticket::default()
        })
    }

    #[test]
    fn branch_names_use_the_short_id_and_an_ascii_slug_of_the_title() {
        assert_eq!(
            named("Fix the parser's -- edge case!"),
            "t/34c62a-fix-the-parser-s-edge-case"
        );
        assert_eq!(named("Größe ändern"), "t/34c62a-gr-e-ndern");
        assert_eq!(named("✨ 🚀"), "t/34c62a");
        assert_eq!(
            named("A very long title that keeps going well past the limit for slugs"),
            "t/34c62a-a-very-long-title-that-keeps-going-well"
        );
    }
}

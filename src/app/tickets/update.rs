//! Ticket board input and writes it sends: `ti` changes ticket on repository worker,
//! which reloads board; board then follows ticket by its UUID.
use crate::app::chrome::Notice;
use crossterm::event::KeyEvent;

use super::{Direction, Load, PendingWrite};
use crate::app::{
    View,
    keymap::{self, Nav, TicketsKey},
    operations::{ConfirmAction, Confirmation},
    overlay::MenuPurpose,
    update::{EditTarget, Effect, ExternalResult, Reducer},
};
use crate::report::error_summary;
use crate::repository::{
    Command, RemoteOperation, RepositoryResult, TicketChange, TicketSnapshot, TicketState,
    TicketWrite, TicketWritten, WriteReceipt,
};

const READ_ONLY: &str = "Tickets from a serialized snapshot are read-only; run ti init to edit";

pub(in crate::app) enum TicketPrompt {
    /// Show only tickets that match.
    Filter,
    /// Comment on ticket `id`, titled `title`.
    Comment { id: String, title: String },
    /// Title of ticket to create in Backlog.
    New,
    /// Priority of ticket `id`: whole number, or empty to clear it.
    Priority {
        id: String,
        title: String,
        current: Option<i64>,
    },
    /// Tags ticket `id` keeps, replacing `current`.
    Tags {
        id: String,
        title: String,
        current: Vec<String>,
    },
}

impl Reducer<'_> {
    /// Loads board. While load is on its way, asks for one more after it instead.
    pub(in crate::app) fn request_tickets(&mut self) {
        if self.app.tickets.loading {
            self.app.tickets.stale = true;
        } else if self.queue_repository(Command::Tickets).is_ok() {
            self.app.tickets.stale = false;
            self.app.tickets.start_load();
        }
    }

    /// Store changed, for example through `ti` in another terminal. Shown board reloads
    /// in place; another view loads board when it switches to Tickets.
    pub(in crate::app) fn tickets_changed(&mut self) {
        if self.app.view != View::Tickets {
            return;
        }
        if self.has_repository_capacity() {
            self.request_tickets();
        } else {
            // Without free slot, next tick sends it.
            self.app.tickets.stale = true;
        }
    }

    /// Reloads board that went stale while no load could be sent.
    pub(in crate::app) fn retry_stale_tickets(&mut self) {
        let board = &self.app.tickets;
        if board.stale
            && !board.loading
            && self.app.view == View::Tickets
            && self.has_repository_capacity()
        {
            self.request_tickets();
        }
    }

    pub(in crate::app) fn complete_tickets(
        &mut self,
        result: RepositoryResult<TicketSnapshot>,
    ) -> bool {
        self.app.tickets.loading = false;
        match result {
            Ok(snapshot) => self.app.tickets.replace(snapshot),
            Err(error) => self.app.tickets.load = Load::Error(error_summary(&error)),
        }
        if self.app.tickets.stale && self.app.view == View::Tickets {
            self.request_tickets();
        }
        self.app.view == View::Tickets
    }

    pub(in crate::app) fn handle_tickets_key(&mut self, key: KeyEvent) -> bool {
        let Some(action) = keymap::tickets(key) else {
            return false;
        };
        // Keys that need no loaded board.
        match action {
            TicketsKey::Refresh => {
                self.request_tickets();
                return true;
            }
            TicketsKey::Init => return self.confirm_ticket_init(),
            TicketsKey::Fetch => return self.start_operation(RemoteOperation::Fetch),
            TicketsKey::Push => return self.start_operation(RemoteOperation::Push),
            TicketsKey::Sync => {
                if self.can_write_tickets() {
                    self.start_operation(RemoteOperation::TicketSync);
                }
                return true;
            }
            _ => {}
        }
        if !matches!(self.app.tickets.load, Load::Ready) {
            return false;
        }
        // Ticket actions work on board and in details of selected ticket.
        match action {
            TicketsKey::Lifecycle => return self.open_lifecycle_picker(),
            TicketsKey::AssignToMe => return self.assign_ticket_to_me(),
            TicketsKey::Edit => return self.edit_ticket(),
            TicketsKey::Comment => return self.open_ticket_comment(),
            TicketsKey::New => return self.open_new_ticket(),
            TicketsKey::Assign | TicketsKey::Milestone => {
                return self.open_field_picker(matches!(action, TicketsKey::Milestone));
            }
            TicketsKey::Priority => return self.open_priority_prompt(),
            TicketsKey::Tags => return self.open_tags_prompt(),
            TicketsKey::Move(_)
            | TicketsKey::MoveCard(_)
            | TicketsKey::Detail
            | TicketsKey::Back
            | TicketsKey::Backlog
            | TicketsKey::Filter
            | TicketsKey::Refresh
            | TicketsKey::Init
            | TicketsKey::Sync
            | TicketsKey::Fetch
            | TicketsKey::Push => {}
        }
        if self.app.tickets.detail_scroll.is_some() {
            return self.handle_ticket_detail_key(&action);
        }
        let board = &mut self.app.tickets;
        match action {
            TicketsKey::Move(Nav::Left) => board.navigate_column(Direction::Previous),
            TicketsKey::Move(Nav::Right) => board.navigate_column(Direction::Next),
            TicketsKey::Move(Nav::Up) => board.navigate_row(Direction::Previous),
            TicketsKey::Move(Nav::Down) => board.navigate_row(Direction::Next),
            TicketsKey::MoveCard(direction) => self.move_ticket(direction),
            TicketsKey::Detail => board.toggle_detail(),
            TicketsKey::Backlog => board.toggle_backlog(),
            TicketsKey::Back if !board.filter().is_empty() => board.set_filter(String::new()),
            TicketsKey::Filter => {
                let filter = board.filter().to_owned();
                self.app.open_prompt(TicketPrompt::Filter, &filter);
                true
            }
            TicketsKey::Move(_)
            | TicketsKey::Back
            | TicketsKey::Refresh
            | TicketsKey::Init
            | TicketsKey::Sync
            | TicketsKey::Fetch
            | TicketsKey::Push
            | TicketsKey::Lifecycle
            | TicketsKey::AssignToMe
            | TicketsKey::Edit
            | TicketsKey::Comment
            | TicketsKey::New
            | TicketsKey::Assign
            | TicketsKey::Priority
            | TicketsKey::Tags
            | TicketsKey::Milestone => false,
        }
    }

    fn handle_ticket_detail_key(&mut self, action: &TicketsKey) -> bool {
        let board = &mut self.app.tickets;
        let max_scroll = self.metrics.ticket_detail_max_scroll.unwrap_or_default();
        match action {
            TicketsKey::Back | TicketsKey::Detail => board.close_detail(),
            TicketsKey::Move(Nav::Up) => board.scroll_detail(Direction::Previous, max_scroll),
            TicketsKey::Move(Nav::Down) => board.scroll_detail(Direction::Next, max_scroll),
            TicketsKey::Move(_)
            | TicketsKey::MoveCard(_)
            | TicketsKey::Backlog
            | TicketsKey::Filter
            | TicketsKey::Refresh
            | TicketsKey::Init
            | TicketsKey::Sync
            | TicketsKey::Fetch
            | TicketsKey::Push
            | TicketsKey::Lifecycle
            | TicketsKey::AssignToMe
            | TicketsKey::Edit
            | TicketsKey::Comment
            | TicketsKey::New
            | TicketsKey::Assign
            | TicketsKey::Priority
            | TicketsKey::Tags
            | TicketsKey::Milestone => false,
        }
    }

    /// Uses submitted ticket prompt; reports whether prompt can close. `then_edit` opens
    /// created ticket in editor for its description.
    pub(in crate::app) fn submit_ticket_prompt(
        &mut self,
        purpose: &TicketPrompt,
        text: &str,
        then_edit: bool,
    ) -> bool {
        match purpose {
            TicketPrompt::Filter => {
                self.app.tickets.set_filter(text.to_owned());
                true
            }
            TicketPrompt::Comment { .. } if text.is_empty() => {
                self.app.chrome.notify("Comment cannot be blank");
                false
            }
            TicketPrompt::New if text.is_empty() => {
                self.app.chrome.notify("Ticket title cannot be empty");
                false
            }
            TicketPrompt::Comment { id, .. } => {
                let write = TicketWrite::Change {
                    id: id.clone(),
                    change: TicketChange::Comment(text.to_owned()),
                };
                self.send_ticket_write(write, Some("Comment added"), false)
            }
            TicketPrompt::New => {
                let write = TicketWrite::Create {
                    title: text.to_owned(),
                };
                self.send_ticket_write(write, Some("Ticket created"), then_edit)
            }
            TicketPrompt::Priority { id, current, .. } => {
                self.submit_ticket_priority(id, *current, text)
            }
            TicketPrompt::Tags { id, current, .. } => self.submit_ticket_tags(id, current, text),
        }
    }

    pub(in crate::app) fn set_ticket_state(
        &mut self,
        id: String,
        current: TicketState,
        state: TicketState,
    ) -> bool {
        state != current && self.write_ticket(id, TicketChange::Lifecycle(state), None)
    }

    /// Applies reply to ticket write: new board that follows ticket it created or
    /// changed, or error with selection left where it was.
    pub(in crate::app) fn complete_ticket_write(
        &mut self,
        receipt: WriteReceipt,
        result: RepositoryResult<TicketWritten>,
    ) -> bool {
        if !self.app.operations.finish_write(receipt) {
            return false;
        }
        let pending = self
            .app
            .tickets
            .pending
            .iter()
            .position(|pending| pending.receipt == receipt)
            .map(|index| self.app.tickets.pending.remove(index));
        let TicketWritten { id, snapshot } = match result {
            Ok(written) => written,
            Err(error) => {
                self.app.chrome.notify(Notice::report(&error));
                return true;
            }
        };
        match &id {
            Some(id) => self.app.tickets.replace_and_follow(snapshot, id),
            None => self.app.tickets.replace(snapshot),
        }
        self.app.chrome.clear_notice();
        if let Some(done) = pending.as_ref().and_then(|pending| pending.done) {
            self.app.chrome.notify(done);
        }
        if pending.is_some_and(|pending| pending.then_edit)
            && self
                .app
                .tickets
                .selected()
                .is_some_and(|ticket| id.as_ref() == Some(&ticket.id))
        {
            self.edit_ticket();
        }
        true
    }

    /// Saves title and description the editor returned, unless nothing changed.
    pub(in crate::app) fn complete_ticket_edit(
        &mut self,
        id: String,
        previous: &str,
        result: ExternalResult<String>,
    ) {
        let text = match result {
            Ok(text) => text.replace("\r\n", "\n"),
            Err(error) => {
                self.app.chrome.notify(Notice::report(&error));
                return;
            }
        };
        if text.trim_end() == previous.trim_end() {
            return;
        }
        let (title, description) = text.split_once('\n').unwrap_or((&text, ""));
        let title = title.trim();
        if title.is_empty() {
            self.app.chrome.notify("Ticket title cannot be empty");
            return;
        }
        let description = description.trim_end().trim_start_matches('\n').to_owned();
        self.write_ticket(
            id,
            TicketChange::Edit {
                title: title.to_owned(),
                description,
            },
            None,
        );
    }

    /// Assigns repository's `user.email`, leaving lifecycle state as it is.
    fn assign_ticket_to_me(&mut self) -> bool {
        let Some(id) = self.app.tickets.selected().map(|ticket| ticket.id.clone()) else {
            return false;
        };
        self.write_ticket(id, TicketChange::AssignToMe, Some("Assigned to you"))
    }

    fn move_ticket(&mut self, direction: Direction) -> bool {
        let Some((ticket, lane)) = self.app.tickets.move_target(direction) else {
            return false;
        };
        let id = ticket.id.clone();
        self.write_ticket(id, TicketChange::Lifecycle(lane.canonical_state()), None)
    }

    fn open_new_ticket(&mut self) -> bool {
        if self.can_write_tickets() {
            self.app.open_prompt(TicketPrompt::New, "");
        }
        true
    }

    fn open_lifecycle_picker(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let selected = TicketState::ALL
            .iter()
            .position(|&state| state == ticket.state)
            .unwrap_or_default();
        let purpose = MenuPurpose::TicketState {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
            current: ticket.state,
        };
        if self.can_write_tickets() {
            self.app.open_menu(purpose, selected);
        }
        true
    }

    fn open_ticket_comment(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let purpose = TicketPrompt::Comment {
            id: ticket.id.clone(),
            title: ticket.title.clone(),
        };
        if self.can_write_tickets() {
            self.app.open_prompt(purpose, "");
        }
        true
    }

    /// Opens title and description in external editor: first line is title.
    fn edit_ticket(&mut self) -> bool {
        let Some(ticket) = self.app.tickets.selected() else {
            return false;
        };
        let id = ticket.id.clone();
        let text = match ticket.description.as_deref().map(str::trim) {
            Some(description) if !description.is_empty() => {
                format!("{}\n\n{description}\n", ticket.title)
            }
            _ => format!("{}\n", ticket.title),
        };
        if !self.can_write_tickets() {
            return true;
        }
        let Some(command) = self.editor_command() else {
            return true;
        };
        self.effects.push(Effect::EditText {
            command,
            text: text.clone(),
            target: EditTarget::Ticket { id, previous: text },
        });
        true
    }

    /// Asks before `ti init`, which also changes repository's git config. Offered while
    /// no local store exists: on empty board and on board read from snapshot.
    fn confirm_ticket_init(&mut self) -> bool {
        let board = &self.app.tickets;
        let snapshot = match board.load {
            Load::Uninitialized => None,
            Load::Ready if !board.writable() => board.source().map(str::to_owned),
            Load::Loading | Load::Ready | Load::Error(_) => return false,
        };
        let warning = snapshot.map_or_else(String::new, |source| {
            format!(
                " The board then shows the new local store, which starts empty, until a sync \
                 brings in the tickets from {source}."
            )
        });
        let prompt = format!(
            "Run ti init? It creates the local TicGit store and sets meta.namespace. If the \
             repository has a remote, ti also makes it the git-meta remote and gives it a \
             blob:none partial-clone filter.{warning}"
        );
        self.app.show_confirmation(Confirmation {
            title: "Initialize TicGit",
            prompt,
            action: ConfirmAction::InitTickets,
        });
        true
    }

    /// Runs `ti init`; call it only once user confirmed.
    pub(in crate::app) fn init_tickets(&mut self) {
        self.send_ticket_write(TicketWrite::Init, Some("TicGit initialized"), false);
    }

    /// Whether `ti` may change this board; if not, tells user why.
    pub(in crate::app::tickets) fn can_write_tickets(&mut self) -> bool {
        if !self.app.tickets.writable() {
            self.app.chrome.notify(READ_ONLY);
            return false;
        }
        true
    }

    pub(in crate::app::tickets) fn write_ticket(
        &mut self,
        id: String,
        change: TicketChange,
        done: Option<&'static str>,
    ) -> bool {
        self.send_ticket_write(TicketWrite::Change { id, change }, done, false);
        true
    }

    /// Sends `write` through repository worker's write queue; reports whether it was sent.
    fn send_ticket_write(
        &mut self,
        write: TicketWrite,
        done: Option<&'static str>,
        then_edit: bool,
    ) -> bool {
        let init = write == TicketWrite::Init;
        if !init && !self.can_write_tickets() {
            return false;
        }
        let Some(receipt) = self.request_write(|receipt| Command::TicketWrite { receipt, write })
        else {
            return false;
        };
        self.app.tickets.pending.push(PendingWrite {
            receipt,
            done,
            then_edit,
        });
        self.app.chrome.notify(Notice::progress(if init {
            "Running ti init…"
        } else {
            "Saving ticket…"
        }));
        true
    }
}

use uuid::Uuid;

use crate::app::{Change, Effect, Screen};
use crate::board::Board;
use crate::store::Job;

use super::{CreateMode, Screen as TicketScreen};

pub(crate) enum Message {
    Detail(Uuid),
    New,
    Edit(Uuid),
    Comment(Uuid),
    ArchivePrompt(Uuid),
    Archive(Uuid),
    Create(CreateMode),
    SubmitComment,
}

pub(crate) fn update(board: &Board, screen: &mut Screen, message: Message) -> Change {
    let ticket_screen = match message {
        Message::Detail(id) => TicketScreen::Detail(id),
        Message::New => TicketScreen::New {
            title: String::new(),
        },
        Message::Edit(id) => {
            let Some(ticket) = board.ticket(id) else {
                return Change::Unchanged;
            };
            let contents = format!(
                "{}\n\n{}\n",
                ticket.title,
                ticket.description.as_deref().unwrap_or_default()
            );
            return Change::Perform(Effect::Store(Job::Edit { id, contents }));
        }
        Message::Comment(id) => TicketScreen::Comment {
            id,
            body: String::new(),
        },
        Message::ArchivePrompt(id) => TicketScreen::Archive(id),
        Message::Archive(id) => return Change::Perform(Effect::Store(Job::Archive(id))),
        Message::Create(mode) => {
            let Screen::Ticket(TicketScreen::New { title }) = screen else {
                return Change::Unchanged;
            };
            return Change::Perform(Effect::Store(Job::Create {
                title: title.clone(),
                mode,
            }));
        }
        Message::SubmitComment => {
            let Screen::Ticket(TicketScreen::Comment { id, body }) = screen else {
                return Change::Unchanged;
            };
            return Change::Perform(Effect::Store(Job::Comment {
                id: *id,
                body: body.clone(),
            }));
        }
    };
    *screen = Screen::Ticket(ticket_screen);
    Change::Redraw
}

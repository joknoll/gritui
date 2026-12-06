//! Presentation reads application state. Runtime owns the wrap cache and interaction metrics.
pub(super) mod chrome;
pub(super) mod diff;
pub(super) mod files;
pub(super) mod history;
pub(super) mod notes;
mod operations;
mod status;
pub(crate) mod style;
pub(super) mod widgets;

use std::time::Instant;

use crate::app::{App, RenderMetrics, View, input::Modal};

#[derive(Default)]
pub(crate) struct RenderState {
    pub(crate) metrics: RenderMetrics,
    pub(in crate::app) history_commit_layout: Option<history::commit::CommitLayout>,
    pub(crate) unix_seconds: u64,
    pub(crate) now: Option<Instant>,
}
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
};

impl App {
    pub(crate) fn draw(&self, frame: &mut Frame, render: &mut RenderState) {
        let [header, body, activity, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_header(frame, header);
        match self.view {
            View::Status => self.draw_status(frame, body, render),
            View::History => self.draw_history(frame, body, render),
            View::Files => self.draw_source_view(frame, body),
        }
        self.draw_activity(frame, activity, render.now.unwrap_or_else(Instant::now));
        self.draw_footer(frame, footer);
        // Only the layer that takes keys is drawn, so sheets never stack.
        match self.modal() {
            Some(Modal::OperationLog(scroll)) => self.draw_operation_log(frame, render, scroll),
            Some(Modal::Confirmation(confirmation)) => Self::draw_confirmation_prompt(
                frame,
                body,
                confirmation.title,
                &confirmation.prompt,
            ),
            Some(Modal::NoteChooser(chooser)) => self.draw_note_chooser(frame, body, chooser),
            Some(Modal::HistoryInput(input)) => Self::draw_history_input(frame, body, input),
            Some(Modal::HistoryActions(selected)) => {
                self.draw_history_actions(frame, body, selected);
            }
            Some(Modal::NoteEditor(editor)) => {
                if editor.discard_confirmation {
                    Self::draw_confirmation_prompt(
                        frame,
                        body,
                        "Discard comment changes",
                        "Discard unsaved comment changes?",
                    );
                }
            }
            Some(Modal::CommitEditor(editor)) => self.draw_editor(frame, body, editor),
            Some(Modal::Help(scroll)) => self.draw_help(frame, render, scroll),
            Some(Modal::QuitConfirmation) => Self::draw_confirmation_prompt(
                frame,
                body,
                "Quit without copying comments",
                "Comments changed since you last copied them with y. Quit and discard them?",
            ),
            None => {}
        }
    }
}

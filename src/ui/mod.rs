//! Presentation reads application state. Runtime owns the wrap cache and interaction metrics.
pub(super) mod chrome;
pub(super) mod diff;
pub(super) mod files;
pub(super) mod history;
mod metrics;
pub(super) mod notes;
mod operations;
mod status;
pub(crate) mod style;
pub(super) mod widgets;

use std::time::Instant;

use ratatui::{
    Frame,
    layout::{Constraint, Layout},
};

use crate::app::{App, RenderMetrics, View, input::Modal};
use metrics::FrameMeasurements;
use style::Palette;

#[derive(Default)]
pub(crate) struct RenderState {
    measurements: FrameMeasurements,
    history_commit_layout: Option<history::commit::CommitLayout>,
    connected_history_graph: bool,
}

impl RenderState {
    pub(crate) fn new(connected_history_graph: bool) -> Self {
        Self {
            connected_history_graph,
            ..Self::default()
        }
    }

    /// Called only after the terminal successfully presents the measured frame.
    pub(crate) fn take_metrics(&mut self, previous: RenderMetrics) -> RenderMetrics {
        std::mem::take(&mut self.measurements).merge(previous)
    }

    #[cfg(test)]
    pub(in crate::app) const fn history_commit_layout(
        &self,
    ) -> Option<&history::commit::CommitLayout> {
        self.history_commit_layout.as_ref()
    }
}

/// The session's monotonic and wall-clock readings for this frame.
#[derive(Clone, Copy)]
pub(crate) struct FrameTime {
    pub(crate) now: Instant,
    pub(crate) unix_seconds: u64,
}

impl App {
    #[cfg(test)]
    pub(in crate::app) fn draw_test(&self, frame: &mut Frame, render: &mut RenderState) {
        self.draw(
            frame,
            render,
            &Palette::for_test(),
            FrameTime {
                now: Instant::now(),
                unix_seconds: 0,
            },
        );
    }

    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        render: &mut RenderState,
        palette: &Palette,
        time: FrameTime,
    ) {
        render.measurements = FrameMeasurements::default();
        let [header, body, activity, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        self.draw_header(frame, header, palette);
        match self.view {
            View::Status => self.draw_status(frame, body, render, palette),
            View::History => self.draw_history(frame, body, render, time.unix_seconds, palette),
            View::Files => self.draw_source_view(frame, body, palette),
        }
        self.draw_activity(frame, activity, time.now, palette);
        self.draw_footer(frame, footer, palette);
        // Only the layer that takes keys is drawn, so sheets never stack.
        match self.modal() {
            Some(Modal::OperationLog(scroll)) => {
                self.draw_operation_log(frame, render, scroll, palette);
            }
            Some(Modal::Confirmation(confirmation)) => Self::draw_confirmation_prompt(
                frame,
                body,
                confirmation.title,
                &confirmation.prompt,
                palette,
            ),
            Some(Modal::NoteChooser(chooser)) => {
                self.draw_note_chooser(frame, body, chooser, palette);
            }
            Some(Modal::FileFinder(finder)) => Self::draw_file_finder(frame, body, finder, palette),
            Some(Modal::HistoryInput(input)) => {
                Self::draw_history_input(frame, body, input, palette);
            }
            Some(Modal::HistoryActions(selected)) => {
                self.draw_history_actions(frame, body, selected, palette);
            }
            Some(Modal::NoteEditor(editor)) => {
                if editor.discard_confirmation {
                    Self::draw_confirmation_prompt(
                        frame,
                        body,
                        "Discard comment changes",
                        "Discard unsaved comment changes?",
                        palette,
                    );
                }
            }
            Some(Modal::CommitEditor(editor)) => self.draw_editor(frame, body, editor, palette),
            Some(Modal::Help(scroll)) => self.draw_help(frame, render, scroll, palette),
            Some(Modal::QuitConfirmation) => Self::draw_confirmation_prompt(
                frame,
                body,
                "Quit without copying comments",
                "Comments changed since you last copied them with y. Quit and discard them?",
                palette,
            ),
            None => {}
        }
    }
}

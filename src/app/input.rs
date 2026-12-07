//! Root key routing: the modal layer on top takes the key, otherwise global keys, then the
//! active view's feature.
use crate::app::update::Reducer;
use crossterm::event::KeyEvent;

use crate::app::{
    App, View,
    chrome::{Pager, Prompt},
    history::{HistoryAction, HistoryInput, PageLoad},
    keymap::{self, ConfirmKey, GlobalKey},
    notes::{NoteChooser, NoteEditor},
    operations::{CommitEditor, Confirmation},
};

/// A commit draft belongs to Operations because it can become visible while
/// another surface, such as Help, owns input.
#[derive(Default)]
pub(in crate::app) enum Foreground {
    #[default]
    None,
    Pager(Pager),
    Prompt(Prompt),
    FileFinder(super::files::FileFinder),
    HistoryInput(HistoryInput),
    HistoryActions(HistoryAction),
    NoteChooser(NoteChooser),
    NoteEditor(NoteEditor),
}

impl Foreground {
    pub(in crate::app) fn take_prompt(&mut self) -> Option<Prompt> {
        if let Self::Prompt(_) = self
            && let Self::Prompt(prompt) = std::mem::take(self)
        {
            return Some(prompt);
        }
        None
    }

    pub(in crate::app) const fn note_editor(&self) -> Option<&NoteEditor> {
        if let Self::NoteEditor(editor) = self {
            return Some(editor);
        }
        None
    }

    pub(in crate::app) const fn note_editor_mut(&mut self) -> Option<&mut NoteEditor> {
        if let Self::NoteEditor(editor) = self {
            return Some(editor);
        }
        None
    }

    pub(in crate::app) fn take_note_editor(&mut self) -> Option<NoteEditor> {
        if let Self::NoteEditor(_) = self
            && let Self::NoteEditor(editor) = std::mem::take(self)
        {
            return Some(editor);
        }
        None
    }
}

/// What owns input and is drawn above the current view.
pub(in crate::app) enum Modal<'a> {
    OperationLog(u16),
    Confirmation(&'a Confirmation),
    NoteChooser(&'a NoteChooser),
    FileFinder(&'a super::files::FileFinder),
    HistoryInput(&'a HistoryInput),
    HistoryActions(HistoryAction),
    NoteEditor(&'a NoteEditor),
    CommitEditor(&'a CommitEditor),
    Help(u16),
    QuitConfirmation,
}

impl App {
    pub(in crate::app) fn modal(&self) -> Option<Modal<'_>> {
        let modal = match &self.foreground {
            Foreground::Pager(Pager::OperationLog(scroll)) => Modal::OperationLog(*scroll),
            Foreground::Pager(Pager::Help(scroll)) => Modal::Help(*scroll),
            Foreground::Prompt(Prompt::Repository(confirmation)) => {
                Modal::Confirmation(confirmation)
            }
            Foreground::Prompt(Prompt::Quit) => Modal::QuitConfirmation,
            Foreground::FileFinder(finder) => Modal::FileFinder(finder),
            Foreground::HistoryInput(input) => Modal::HistoryInput(input),
            Foreground::HistoryActions(action) => Modal::HistoryActions(*action),
            Foreground::NoteChooser(chooser) => Modal::NoteChooser(chooser),
            Foreground::NoteEditor(editor) => Modal::NoteEditor(editor),
            Foreground::None => {
                return self
                    .operations
                    .commit_draft
                    .open_editor()
                    .map(Modal::CommitEditor);
            }
        };
        Some(modal)
    }

    /// Keep a preview that arrives during input from changing the action a confirmation names.
    pub(in crate::app) fn offer_confirmation(&mut self, confirmation: Confirmation) {
        if self.modal().is_none() && self.chrome.deferred_confirmations.is_empty() {
            self.show_confirmation(confirmation);
        } else {
            self.chrome.deferred_confirmations.push_back(confirmation);
        }
    }

    pub(in crate::app) fn show_confirmation(&mut self, confirmation: Confirmation) {
        self.foreground = Foreground::Prompt(Prompt::Repository(confirmation));
    }

    /// Called after the input batch, so trailing keys cannot accept a newly revealed preview.
    pub(in crate::app) fn reveal_confirmation(&mut self) -> bool {
        if self.modal().is_none()
            && let Some(confirmation) = self.chrome.deferred_confirmations.pop_front()
        {
            self.show_confirmation(confirmation);
            return true;
        }
        false
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        match self.app.modal() {
            Some(Modal::OperationLog(_) | Modal::Help(_)) => return self.handle_pager_key(key),
            Some(Modal::Confirmation(_)) => return self.handle_confirmation_key(key),
            Some(Modal::NoteChooser(_)) => return self.handle_note_chooser_key(key),
            Some(Modal::FileFinder(_)) => return self.handle_file_finder_key(key),
            Some(Modal::HistoryInput(_)) => return self.handle_history_input_key(key),
            Some(Modal::HistoryActions(_)) => return self.handle_history_action_key(key),
            Some(Modal::NoteEditor(_)) => return self.handle_note_editor_key(key),
            Some(Modal::CommitEditor(_)) => return self.handle_editor_key(key),
            Some(Modal::QuitConfirmation) => {
                match keymap::confirm(key) {
                    // A write accepted while the prompt was open blocks the discard too; the
                    // prompt closes so the views stay usable and `q` asks again afterwards.
                    Some(ConfirmKey::Accept) => {
                        if self.quit_blocked() {
                            self.app.foreground = Foreground::None;
                        } else {
                            self.app.quit = true;
                        }
                    }
                    Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => {
                        self.app.foreground = Foreground::None;
                    }
                    None => return false,
                }
                return true;
            }
            None => {}
        }
        let global = keymap::global(key);
        if matches!(global, Some(GlobalKey::Help)) {
            self.app.notes.pending_navigation = None;
            self.app.foreground = Foreground::Pager(Pager::Help(0));
            return true;
        }
        if let Some(handled) = self.handle_preview_shortcut(key) {
            return handled;
        }
        if let Some(handled) = self.handle_note_shortcut(key) {
            return handled;
        }
        match global {
            Some(GlobalKey::OperationLog) => {
                if self.app.operations.current.is_none() {
                    return false;
                }
                self.app.foreground = Foreground::Pager(Pager::OperationLog(u16::MAX));
                return true;
            }
            Some(GlobalKey::Quit) => return self.request_quit(),
            Some(GlobalKey::ShowView(view)) => return self.show_view(view),
            Some(GlobalKey::Help) | None => {}
        }
        match self.app.view {
            View::History => self.handle_history_key(key),
            View::Files => self.handle_files_key(key),
            View::Status => self.handle_status_key(key),
        }
    }

    fn request_quit(&mut self) -> bool {
        if self.quit_blocked() {
            return true;
        }
        if self.app.review.dirty() {
            self.app.foreground = Foreground::Prompt(Prompt::Quit);
            self.app.chrome.message = None;
            return true;
        }
        self.app.quit = true;
        false
    }

    /// Whether an unanswered write forbids quitting now, which a direct quit and an accepted
    /// discard both check; it says why in the footer.
    fn quit_blocked(&mut self) -> bool {
        if !self.app.operations.writing() {
            return false;
        }
        self.app.chrome.message = Some(if self.app.operations.has_queued_writes() {
            "Repository change still running; wait to quit".into()
        } else {
            "Operation still running · O show output".into()
        });
        true
    }

    fn show_view(&mut self, view: View) -> bool {
        let changed = self.app.view != view;
        self.app.view = view;
        if changed {
            self.app.history.detail.source = None;
            self.app.diff.fullscreen = false;
            self.app.diff.visual_anchor = None;
            self.app.files.visual = None;
            self.app.chrome.pending_g = false;
            self.app.notes.active = None;
            self.app.notes.pending_delete = false;
            self.app.notes.pending_navigation = None;
            match view {
                View::Files => self.reload_files(),
                View::Status => self.request_selected_diff(),
                View::History => {
                    if self.app.history.branch_review.open {
                        self.invalidate_branch_review();
                    } else {
                        self.request_history_diff();
                        self.request_branches();
                    }
                }
            }
        }
        if view == View::History
            && (self.app.history.generation != Some(self.app.refresh.generation)
                || (self.app.history.rows().is_empty()
                    && self.app.history.page != PageLoad::Loading))
        {
            self.request_history();
        }
        changed
    }
}

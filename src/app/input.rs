//! Root key routing: the modal layer on top takes the key, otherwise global keys, then the
//! active view's feature.
use crossterm::event::KeyEvent;

use crate::app::{
    App, View,
    chrome::{Pager, Prompt},
    history::{HistoryInput, PageLoad},
    keymap::{self, ConfirmKey, GlobalKey},
    notes::{NoteChooser, NoteEditor},
    operations::{CommitEditor, Confirmation},
};

/// What owns input and is drawn above the current view.
pub(in crate::app) enum Modal<'a> {
    OperationLog(u16),
    Confirmation(&'a Confirmation),
    NoteChooser(&'a NoteChooser),
    HistoryInput(&'a HistoryInput),
    HistoryActions(usize),
    NoteEditor(&'a NoteEditor),
    CommitEditor(&'a CommitEditor),
    Help(u16),
    QuitConfirmation,
}

impl App {
    pub(in crate::app) fn modal(&self) -> Option<Modal<'_>> {
        if let Some(pager) = &self.chrome.pager {
            return Some(match pager {
                Pager::OperationLog(scroll) => Modal::OperationLog(*scroll),
                Pager::Help(scroll) => Modal::Help(*scroll),
            });
        }
        if let Some(prompt) = &self.chrome.prompt {
            return Some(match prompt {
                Prompt::Repository(confirmation) => Modal::Confirmation(confirmation),
                Prompt::Quit => Modal::QuitConfirmation,
            });
        }
        if let Some(chooser) = &self.notes.chooser {
            return Some(Modal::NoteChooser(chooser));
        }
        if let Some(input) = &self.history.input {
            return Some(Modal::HistoryInput(input));
        }
        if let Some(selected) = self.history.action_menu {
            return Some(Modal::HistoryActions(selected));
        }
        if let Some(editor) = &self.notes.editor {
            return Some(Modal::NoteEditor(editor));
        }
        self.operations
            .commit_editor
            .as_ref()
            .filter(|editor| editor.visible)
            .map(Modal::CommitEditor)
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
        self.chrome.prompt = Some(Prompt::Repository(confirmation));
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

    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        match self.modal() {
            Some(Modal::OperationLog(_) | Modal::Help(_)) => return self.handle_pager_key(key),
            Some(Modal::Confirmation(_)) => return self.handle_confirmation_key(key),
            Some(Modal::NoteChooser(_)) => return self.handle_note_chooser_key(key),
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
                            self.chrome.prompt = None;
                        } else {
                            self.quit = true;
                        }
                    }
                    Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => {
                        self.chrome.prompt = None;
                    }
                    None => return false,
                }
                return true;
            }
            None => {}
        }
        let global = keymap::global(key);
        if matches!(global, Some(GlobalKey::Help)) {
            self.notes.pending_navigation = None;
            self.chrome.pager = Some(Pager::Help(0));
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
                if self.operations.current.is_none() {
                    return false;
                }
                self.chrome.pager = Some(Pager::OperationLog(u16::MAX));
                return true;
            }
            Some(GlobalKey::Quit) => return self.request_quit(),
            Some(GlobalKey::ShowView(view)) => return self.show_view(view),
            Some(GlobalKey::Help) | None => {}
        }
        match self.view {
            View::History => self.handle_history_key(key),
            View::Files => self.handle_files_key(key),
            View::Status => self.handle_status_key(key),
        }
    }

    fn request_quit(&mut self) -> bool {
        if self.quit_blocked() {
            return true;
        }
        if self.review.dirty() {
            self.chrome.prompt = Some(Prompt::Quit);
            self.chrome.message = None;
            return true;
        }
        self.quit = true;
        false
    }

    /// Whether an unanswered write forbids quitting now, which a direct quit and an accepted
    /// discard both check; it says why in the footer.
    fn quit_blocked(&mut self) -> bool {
        if !self.operations.writing() {
            return false;
        }
        self.chrome.message = Some(if self.operations.has_queued_writes() {
            "Repository change still running; wait to quit".into()
        } else {
            "Operation still running · O show output".into()
        });
        true
    }

    fn show_view(&mut self, view: View) -> bool {
        let changed = self.view != view;
        self.view = view;
        if changed {
            self.diff.fullscreen = false;
            self.diff.visual_anchor = None;
            self.files.visual = None;
            self.chrome.pending_g = false;
            self.notes.active = None;
            self.notes.pending_delete = false;
            self.notes.pending_navigation = None;
            match view {
                View::Files => self.reload_files(),
                View::Status => self.request_selected_diff(),
                View::History => {
                    self.request_history_diff();
                    self.request_branches();
                }
            }
        }
        if view == View::History
            && (self.history.generation != Some(self.refresh.generation)
                || (self.history.entries.is_empty() && self.history.page != PageLoad::Loading))
        {
            self.request_history();
        }
        changed
    }
}

//! Root key routing: the modal layer on top takes the key, otherwise global keys, then the
//! active view's feature.
use crossterm::event::KeyEvent;

use crate::app::{
    App, View,
    history::PageLoad,
    keymap::{self, ConfirmKey, GlobalKey},
};

/// The modal layer that receives keys and paste, in precedence order. Drawing stacks its
/// overlays separately.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Modal {
    Confirmation,
    NoteChooser,
    HistoryInput,
    HistoryActions,
    NoteEditor,
    /// The commit editor while it is shown; help opened over it takes the keys.
    CommitEditor,
    Help,
    /// Quitting would discard an unexported review draft.
    QuitConfirmation,
}

impl App {
    /// The modal layer on top, derived from which overlays are open.
    pub(in crate::app) fn modal(&self) -> Option<Modal> {
        if self.operations.confirmation.is_some() {
            Some(Modal::Confirmation)
        } else if self.notes.chooser.is_some() {
            Some(Modal::NoteChooser)
        } else if self.history.input.is_some() {
            Some(Modal::HistoryInput)
        } else if self.history.actions.is_some() {
            Some(Modal::HistoryActions)
        } else if self.notes.editor.is_some() {
            Some(Modal::NoteEditor)
        } else if self.operations.commit_editor.is_some()
            && !self.operations.commit_editor_hidden
            && !self.chrome.help_open
        {
            Some(Modal::CommitEditor)
        } else if self.chrome.help_open {
            Some(Modal::Help)
        } else if self.chrome.quit_confirmation {
            Some(Modal::QuitConfirmation)
        } else {
            None
        }
    }

    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        match self.modal() {
            Some(Modal::Confirmation) => return self.handle_confirmation_key(key),
            Some(Modal::NoteChooser) => return self.handle_note_chooser_key(key),
            Some(Modal::HistoryInput) => return self.handle_history_input_key(key),
            Some(Modal::HistoryActions) => return self.handle_history_action_key(key),
            Some(Modal::NoteEditor) => return self.handle_note_editor_key(key),
            Some(Modal::CommitEditor) => return self.handle_editor_key(key),
            Some(Modal::Help) => return self.handle_help_key(key),
            Some(Modal::QuitConfirmation) => {
                match keymap::confirm(key) {
                    // A write accepted while the prompt was open blocks the discard too; the
                    // prompt closes so the views stay usable and `q` asks again afterwards.
                    Some(ConfirmKey::Accept) => {
                        if self.quit_blocked() {
                            self.chrome.quit_confirmation = false;
                        } else {
                            self.quit = true;
                        }
                    }
                    Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => {
                        self.chrome.quit_confirmation = false;
                    }
                    None => return false,
                }
                return true;
            }
            None => {}
        }
        let global = keymap::global(key);
        if matches!(global, Some(GlobalKey::Help)) {
            self.notes.preview_prefix = None;
            self.notes.pending_navigation = None;
            self.chrome.help_open = true;
            self.chrome.help_scroll = 0;
            return true;
        }
        if let Some(handled) = self.handle_preview_shortcut(key) {
            return handled;
        }
        if let Some(handled) = self.handle_note_shortcut(key) {
            return handled;
        }
        match global {
            Some(GlobalKey::Redo) => {
                self.review.redo();
                return true;
            }
            Some(GlobalKey::ToggleOutput) => {
                return self.operations.current.as_mut().is_some_and(|operation| {
                    operation.drawer_open = !operation.drawer_open;
                    true
                });
            }
            Some(GlobalKey::ScrollOutput(direction))
                if self
                    .operations
                    .current
                    .as_ref()
                    .is_some_and(|operation| operation.drawer_open) =>
            {
                return self.scroll_output(direction);
            }
            Some(GlobalKey::Quit) => return self.request_quit(),
            Some(GlobalKey::ShowView(view)) => return self.show_view(view),
            Some(GlobalKey::Help | GlobalKey::ScrollOutput(_)) | None => {}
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
            self.chrome.quit_confirmation = true;
            self.chrome.message =
                Some("Discard review draft? y/Enter confirm  n/Esc cancel".into());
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
        self.chrome.message = Some(if self.operations.queued_writes > 0 {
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
            self.files.pending_g = false;
            self.notes.active = None;
            self.notes.pending_delete = false;
            self.notes.pending_navigation = None;
            self.notes.preview_prefix = None;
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

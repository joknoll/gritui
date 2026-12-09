//! Root key routing: modal layer on top takes key, otherwise global keys, then
//! active view's feature.
use crossterm::event::KeyEvent;

use crate::app::{
    View,
    chrome::{Confirm, Pager},
    history::PageLoad,
    keymap::{self, ConfirmKey, GlobalKey},
    overlay::Foreground,
    update::Reducer,
};

impl Reducer<'_> {
    pub(in crate::app) fn handle_key(&mut self, key: KeyEvent) -> bool {
        // Modal keys take prefix too, so `g` never outlives modal; re-dispatch sees it unarmed.
        self.after_g = self.app.chrome.take_g();
        match &self.app.foreground {
            Foreground::Pager(_) => return self.handle_pager_key(key),
            Foreground::Confirm(Confirm::Repository(_)) => {
                return self.handle_confirmation_key(key);
            }
            Foreground::Confirm(Confirm::Quit) => return self.handle_quit_key(key),
            Foreground::Prompt(_) => return self.handle_prompt_key(key),
            Foreground::Menu(_) => return self.handle_menu_key(key),
            Foreground::Picker(_) => return self.handle_picker_key(key),
            Foreground::FileFinder(_) => return self.handle_file_finder_key(key),
            Foreground::NoteEditor(_) => return self.handle_note_editor_key(key),
            Foreground::None if self.app.commit_editor().is_some() => {
                return self.handle_editor_key(key);
            }
            Foreground::None => {}
        }
        let global = keymap::global(key);
        if matches!(global, Some(GlobalKey::Help)) {
            self.app.notes.cancel_chords();
            self.app.chrome.clear_notice_if("d again to delete comment");
            self.app.open_overlay(Foreground::Pager(Pager::Help(0)));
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
                self.app
                    .open_overlay(Foreground::Pager(Pager::OperationLog(u16::MAX)));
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
            View::Tickets => self.handle_tickets_key(key),
        }
    }

    fn request_quit(&mut self) -> bool {
        if self.quit_blocked() {
            return true;
        }
        if self.app.review.dirty() {
            self.app.open_overlay(Foreground::Confirm(Confirm::Quit));
            self.app.chrome.clear_notice();
            return true;
        }
        self.app.quit = true;
        false
    }

    fn handle_quit_key(&mut self, key: KeyEvent) -> bool {
        match keymap::confirm(key) {
            // Write accepted while prompt was open blocks discard too; prompt closes so
            // views stay usable and `q` asks again afterwards.
            Some(ConfirmKey::Accept) => {
                if self.quit_blocked() {
                    self.app.close_overlay();
                } else {
                    self.app.quit = true;
                }
            }
            Some(ConfirmKey::Decline | ConfirmKey::Dismiss) => self.app.close_overlay(),
            None => return false,
        }
        true
    }

    /// Whether unanswered write forbids quitting; if so, footer says why.
    fn quit_blocked(&mut self) -> bool {
        if !self.app.operations.writing() {
            return false;
        }
        self.app
            .chrome
            .notify(if self.app.operations.has_queued_writes() {
                "Repository change still running; wait to quit"
            } else {
                "Operation still running · O show output"
            });
        true
    }

    fn show_view(&mut self, view: View) -> bool {
        let changed = self.app.view != view;
        self.app.view = view;
        if changed {
            self.app.history.detail.source = None;
            self.app.diff.fullscreen = false;
            self.app.clear_visual_selection();
            self.app.notes.reset();
            match view {
                View::Files => self.reload_files(),
                View::Status => self.request_selected_diff(),
                View::Tickets => self.request_tickets(),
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
            && (self.app.history.generation != Some(self.app.refresh.history_generation)
                || (self.app.history.rows().is_empty()
                    && self.app.history.page != PageLoad::Loading))
        {
            self.request_history();
        }
        changed
    }
}

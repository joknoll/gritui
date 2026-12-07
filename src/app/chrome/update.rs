use crate::app::{
    chrome::Pager,
    input::{Foreground, Modal},
    keymap::{self, Nav, PagerKey},
    state::PagerBounds,
    update::Reducer,
};
use crossterm::event::KeyEvent;

impl Reducer<'_> {
    /// Pastes into the text field of the modal layer on top; other layers ignore it.
    pub(in crate::app) fn handle_paste(&mut self, text: &str) -> bool {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let text: String = normalized
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect();
        match self.app.modal() {
            Some(Modal::NoteEditor(_)) => self.paste_note(&text),
            Some(Modal::CommitEditor(_)) => {
                if self.app.operations.running() {
                    return false;
                }
                let Some(editor) = self.app.operations.commit_draft.open_editor_mut() else {
                    return false;
                };
                editor.message.push_str(&text);
                true
            }
            Some(Modal::FileFinder(_)) => self.paste_file_finder(&text.replace(['\n', '\t'], " ")),
            Some(Modal::HistoryInput(_)) => {
                let Foreground::HistoryInput(input) = &mut self.app.foreground else {
                    return false;
                };
                input.value.push_str(&text.replace(['\n', '\t'], " "));
                let (kind, value) = (input.kind.clone(), input.value.clone());
                self.apply_history_query(&kind, value);
                true
            }
            _ => false,
        }
    }

    pub(in crate::app) fn handle_pager_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::Pager(pager) = &mut self.app.foreground else {
            return false;
        };
        let (scroll, bounds) = match pager {
            Pager::Help(scroll) => (scroll, self.metrics.help),
            Pager::OperationLog(scroll) => (scroll, self.metrics.operation_log),
        };
        match page(scroll, key, bounds) {
            Some(true) => {}
            Some(false) => self.app.foreground = Foreground::None,
            None => return false,
        }
        true
    }
}

/// Scrolls a pager for `key`: `Some(true)` when it moved, `Some(false)` when it asks to close.
fn page(scroll: &mut u16, key: KeyEvent, bounds: Option<PagerBounds>) -> Option<bool> {
    match keymap::pager(key)? {
        PagerKey::Close => Some(false),
        PagerKey::Move(nav) => {
            let PagerBounds {
                maximum: max_scroll,
                page_height: page,
            } = bounds?;
            let current = (*scroll).min(max_scroll);
            *scroll = match nav {
                Nav::Down => current.saturating_add(1).min(max_scroll),
                Nav::Up => current.saturating_sub(1),
                Nav::PageDown => current.saturating_add(page).min(max_scroll),
                Nav::PageUp => current.saturating_sub(page),
                Nav::Top => 0,
                Nav::Bottom => max_scroll,
                Nav::GPrefix | Nav::Left | Nav::Right => return None,
            };
            Some(true)
        }
    }
}

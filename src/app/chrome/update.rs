use crate::app::{
    App, RenderMetrics,
    input::Modal,
    keymap::{self, Nav, PagerKey},
};
use crossterm::event::KeyEvent;

impl App {
    /// Pastes into the text field of the modal layer on top; other layers ignore it.
    pub(in crate::app) fn handle_paste(&mut self, text: &str) -> bool {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let text: String = normalized
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect();
        match self.modal() {
            Some(Modal::NoteEditor) => self.paste_note(&text),
            Some(Modal::CommitEditor) => {
                if self.operations.running() {
                    return false;
                }
                let Some(editor) = &mut self.operations.commit_editor else {
                    return false;
                };
                editor.message.push_str(&text);
                true
            }
            Some(Modal::HistoryInput) => {
                let Some(input) = &mut self.history.input else {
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

    pub(in crate::app) fn handle_help_key(&mut self, key: KeyEvent) -> bool {
        let metrics = self.context.metrics;
        match page(&mut self.chrome.help_scroll, key, metrics) {
            Some(true) => {}
            Some(false) => self.chrome.help_open = false,
            None => return false,
        }
        true
    }

    pub(in crate::app) fn handle_log_key(&mut self, key: KeyEvent) -> bool {
        let metrics = self.context.metrics;
        match page(&mut self.chrome.log_scroll, key, metrics) {
            Some(true) => {}
            Some(false) => self.chrome.log_open = false,
            None => return false,
        }
        true
    }
}

/// Scrolls a pager for `key`: `Some(true)` when it moved, `Some(false)` when it asks to close.
fn page(scroll: &mut u16, key: KeyEvent, metrics: RenderMetrics) -> Option<bool> {
    let max_scroll = metrics.pager_max_scroll;
    let page = metrics.pager_page_height;
    let current = (*scroll).min(max_scroll);
    match keymap::pager(key)? {
        PagerKey::Close => Some(false),
        PagerKey::Move(nav) => {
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

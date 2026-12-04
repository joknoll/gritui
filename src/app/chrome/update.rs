use crate::app::{
    App,
    input::Modal,
    keymap::{self, HelpKey, Nav},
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
        self.chrome.help_scroll = self
            .chrome
            .help_scroll
            .min(self.context.metrics.help_max_scroll);
        let max_scroll = self.context.metrics.help_max_scroll;
        let page = self.context.metrics.help_page_height;
        let scroll = self.chrome.help_scroll;
        match keymap::help(key) {
            Some(HelpKey::Close) => self.chrome.help_open = false,
            Some(HelpKey::Move(nav)) => {
                self.chrome.help_scroll = match nav {
                    Nav::Down => scroll.saturating_add(1).min(max_scroll),
                    Nav::Up => scroll.saturating_sub(1),
                    Nav::PageDown => scroll.saturating_add(page).min(max_scroll),
                    Nav::PageUp => scroll.saturating_sub(page),
                    Nav::Top => 0,
                    Nav::Bottom => max_scroll,
                    Nav::GPrefix | Nav::Left | Nav::Right => return false,
                };
            }
            None => return false,
        }
        true
    }
}

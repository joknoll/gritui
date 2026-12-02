use crate::app::{
    App,
    history::HistoryInputKind,
    keymap::{self, HelpKey, Nav},
};
use crossterm::event::KeyEvent;

impl App {
    pub(in crate::app) fn handle_paste(&mut self, text: &str) -> bool {
        if self.operations.confirmation.is_some()
            || self.notes.chooser.is_some()
            || self.history.actions.is_some()
            || self.chrome.help_open
            || self.diff.discard_confirmation
        {
            return false;
        }
        if self.notes.editor.is_some() {
            return self.paste_note(text);
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let text: String = normalized
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect();
        if let Some(editor) = &mut self.operations.commit_editor
            && !self.operations.commit_editor_hidden
            && self.history.input.is_none()
        {
            if self.operations.busy
                || self
                    .operations
                    .current
                    .as_ref()
                    .is_some_and(|operation| operation.active)
            {
                return false;
            }
            editor.message.push_str(&text);
            return true;
        }
        if let Some(input) = &mut self.history.input {
            input.value.push_str(&text.replace(['\n', '\t'], " "));
            let kind = input.kind.clone();
            let value = input.value.clone();
            match kind {
                HistoryInputKind::Search => self.update_history_search(value),
                HistoryInputKind::BranchSearch => {
                    self.history.branch_query.clone_from(&value);
                    self.select_branch_query(&value);
                }
                _ => {}
            }
            return true;
        }
        false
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

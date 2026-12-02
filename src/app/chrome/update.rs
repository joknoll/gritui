use crate::app::{App, history::HistoryInputKind};
use crossterm::event::{KeyCode, KeyEvent};

impl App {
    pub(in crate::app) fn handle_paste(&mut self, text: &str) -> bool {
        if self.confirmation.is_some()
            || self.note_chooser.is_some()
            || self.history.actions.is_some()
            || self.help_open
            || self.discard_confirmation
        {
            return false;
        }
        if self.note_editor.is_some() {
            return self.paste_note(text);
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let text: String = normalized
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect();
        if let Some(editor) = &mut self.editor
            && !self.commit_editor_hidden
            && self.history.input.is_none()
        {
            if self.busy
                || self
                    .operation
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
        self.help_scroll = self.help_scroll.min(self.metrics.help_max_scroll);
        match key.code {
            KeyCode::Esc | KeyCode::Char('?' | 'q') => self.help_open = false,
            KeyCode::Down | KeyCode::Char('j') => {
                self.help_scroll = self
                    .help_scroll
                    .saturating_add(1)
                    .min(self.metrics.help_max_scroll);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            KeyCode::PageDown => {
                self.help_scroll = self
                    .help_scroll
                    .saturating_add(self.metrics.help_page_height)
                    .min(self.metrics.help_max_scroll);
            }
            KeyCode::PageUp => {
                self.help_scroll = self
                    .help_scroll
                    .saturating_sub(self.metrics.help_page_height);
            }
            KeyCode::Home | KeyCode::Char('g') => self.help_scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.help_scroll = self.metrics.help_max_scroll,
            _ => return false,
        }
        true
    }
}

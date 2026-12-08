//! The overlay above the views. At most one overlay is open; it takes the keys and is the only
//! sheet drawn. One-line prompts, numbered menus and pickers are shared: a feature names the
//! purpose and says what submitting or choosing does, and this module handles editing, selection
//! and paste.
use crossterm::event::KeyEvent;

use crate::app::{
    App,
    chrome::{Confirm, Pager},
    files::FileFinder,
    history::{HistoryAction, HistoryPrompt},
    keymap::{self, FinderKey, LineKey, MenuKey},
    notes::{NoteAction, NoteEditor},
    operations::{CommitEditor, Confirmation},
    picker::Picker,
    text::TextInput,
    tickets::TicketPrompt,
    update::Reducer,
};
use crate::repository::TicketState;

/// A commit draft is not an overlay: it belongs to Operations because it stays open, and
/// becomes visible again, while an overlay such as Help covers it.
#[derive(Default)]
pub(in crate::app) enum Foreground {
    #[default]
    None,
    Pager(Pager),
    Confirm(Confirm),
    Prompt(Prompt),
    Menu(Menu),
    Picker(Picker),
    FileFinder(FileFinder),
    NoteEditor(NoteEditor),
}

/// A one-line text field and what its text is for.
pub(in crate::app) struct Prompt {
    pub(in crate::app) purpose: PromptPurpose,
    pub(in crate::app) input: TextInput,
}

pub(in crate::app) enum PromptPurpose {
    History(HistoryPrompt),
    Tickets(TicketPrompt),
}

impl From<HistoryPrompt> for PromptPurpose {
    fn from(purpose: HistoryPrompt) -> Self {
        Self::History(purpose)
    }
}

impl From<TicketPrompt> for PromptPurpose {
    fn from(purpose: TicketPrompt) -> Self {
        Self::Tickets(purpose)
    }
}

impl PromptPurpose {
    /// Whether `ctrl-e` submits and then opens the result in the external editor.
    const fn continues_in_editor(&self) -> bool {
        matches!(self, Self::Tickets(TicketPrompt::New))
    }
}

/// A numbered list of choices and the selected one.
pub(in crate::app) struct Menu {
    pub(in crate::app) purpose: MenuPurpose,
    pub(in crate::app) selected: usize,
}

pub(in crate::app) enum MenuPurpose {
    /// What to do with the selected History commit: [`HistoryAction::ALL`].
    HistoryActions,
    /// Which of the comments at the cursor to act on.
    Notes { ids: Vec<u64>, action: NoteAction },
    /// The exact lifecycle state to give a ticket: [`TicketState::ALL`].
    TicketState {
        id: String,
        title: String,
        current: TicketState,
    },
}

impl MenuPurpose {
    const fn len(&self) -> usize {
        match self {
            Self::HistoryActions => HistoryAction::ALL.len(),
            Self::Notes { ids, .. } => ids.len(),
            Self::TicketState { .. } => TicketState::ALL.len(),
        }
    }
}

impl Foreground {
    pub(in crate::app) fn take_confirm(&mut self) -> Option<Confirm> {
        if let Self::Confirm(_) = self
            && let Self::Confirm(confirm) = std::mem::take(self)
        {
            return Some(confirm);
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

impl App {
    /// Whether an overlay or the open commit editor takes keys instead of the view.
    pub(in crate::app) const fn modal_open(&self) -> bool {
        !matches!(self.foreground, Foreground::None) || self.commit_editor().is_some()
    }

    /// The commit editor when it is open and no overlay covers it.
    pub(in crate::app) const fn commit_editor(&self) -> Option<&CommitEditor> {
        if !matches!(self.foreground, Foreground::None) {
            return None;
        }
        self.operations.commit_draft.open_editor()
    }

    /// Opens `overlay` in place of the one open.
    pub(in crate::app) fn open_overlay(&mut self, overlay: Foreground) {
        self.foreground = overlay;
    }

    pub(in crate::app) fn open_prompt(&mut self, purpose: impl Into<PromptPurpose>, text: &str) {
        self.foreground = Foreground::Prompt(Prompt {
            purpose: purpose.into(),
            input: TextInput::new(text),
        });
    }

    pub(in crate::app) fn open_menu(&mut self, purpose: MenuPurpose, selected: usize) {
        self.foreground = Foreground::Menu(Menu { purpose, selected });
    }

    pub(in crate::app) fn close_overlay(&mut self) {
        self.foreground = Foreground::None;
    }

    /// Keep a preview that arrives during input from changing the action a confirmation names.
    pub(in crate::app) fn offer_confirmation(&mut self, confirmation: Confirmation) {
        if self.modal_open() || !self.chrome.deferred_confirmations.is_empty() {
            self.chrome.deferred_confirmations.push_back(confirmation);
        } else {
            self.show_confirmation(confirmation);
        }
    }

    pub(in crate::app) fn show_confirmation(&mut self, confirmation: Confirmation) {
        self.foreground = Foreground::Confirm(Confirm::Repository(confirmation));
    }

    /// Called after the input batch, so trailing keys cannot accept a newly revealed preview.
    pub(in crate::app) fn reveal_confirmation(&mut self) -> bool {
        if !self.modal_open()
            && let Some(confirmation) = self.chrome.deferred_confirmations.pop_front()
        {
            self.show_confirmation(confirmation);
            return true;
        }
        false
    }
}

impl Reducer<'_> {
    pub(in crate::app) fn handle_prompt_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::Prompt(prompt) = &mut self.app.foreground else {
            return false;
        };
        match keymap::line_input(key) {
            Some(LineKey::Cancel) => self.app.close_overlay(),
            Some(LineKey::Edit(edit)) => {
                if prompt.input.edit(edit) {
                    self.prompt_edited();
                }
            }
            Some(LineKey::Submit) => self.submit_prompt(false),
            Some(LineKey::SubmitAndEdit) if prompt.purpose.continues_in_editor() => {
                self.submit_prompt(true);
            }
            Some(LineKey::SubmitAndEdit) | None => return false,
        }
        true
    }

    pub(in crate::app) fn paste_prompt(&mut self, text: &str) -> bool {
        let Foreground::Prompt(prompt) = &mut self.app.foreground else {
            return false;
        };
        prompt.input.paste(text);
        self.prompt_edited();
        true
    }

    /// Searches update as their query is typed or pasted.
    fn prompt_edited(&mut self) {
        if let Foreground::Prompt(Prompt {
            purpose: PromptPurpose::History(purpose),
            input,
        }) = &self.app.foreground
        {
            let (purpose, query) = (purpose.clone(), input.text().to_owned());
            self.apply_history_query(&purpose, query);
        }
    }

    /// Hands the trimmed text to the prompt's feature. The prompt stays open with its text
    /// when the feature cannot use it, such as a blank comment or a full write queue.
    fn submit_prompt(&mut self, then_edit: bool) {
        let Foreground::Prompt(prompt) = std::mem::take(&mut self.app.foreground) else {
            return;
        };
        let text = prompt.input.text().trim();
        let done = match &prompt.purpose {
            PromptPurpose::History(purpose) => self.submit_history_prompt(purpose, text),
            PromptPurpose::Tickets(purpose) => self.submit_ticket_prompt(purpose, text, then_edit),
        };
        if !done && matches!(self.app.foreground, Foreground::None) {
            self.app.foreground = Foreground::Prompt(prompt);
        }
    }

    pub(in crate::app) fn handle_picker_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::Picker(picker) = &mut self.app.foreground else {
            return false;
        };
        match keymap::finder(key) {
            Some(FinderKey::Input(LineKey::Cancel)) => self.app.close_overlay(),
            Some(FinderKey::Input(LineKey::Edit(edit))) => {
                if picker.query.edit(edit) {
                    picker.refilter();
                }
            }
            Some(FinderKey::Up) => picker.select_previous(),
            Some(FinderKey::Down) => picker.select_next(),
            Some(FinderKey::Input(LineKey::Submit)) => self.submit_picker(),
            Some(FinderKey::Input(LineKey::SubmitAndEdit)) | None => return false,
        }
        true
    }

    pub(in crate::app) fn paste_picker(&mut self, text: &str) -> bool {
        let Foreground::Picker(picker) = &mut self.app.foreground else {
            return false;
        };
        picker.query.paste(text);
        picker.refilter();
        true
    }

    /// Hands the pick to the picker's feature. The picker stays open when nothing matches or
    /// the feature cannot use the pick, such as an unknown user.
    fn submit_picker(&mut self) {
        let Foreground::Picker(picker) = std::mem::take(&mut self.app.foreground) else {
            return;
        };
        let done = picker
            .pick()
            .is_some_and(|pick| self.submit_ticket_pick(&picker.purpose, pick));
        if !done && matches!(self.app.foreground, Foreground::None) {
            self.app.foreground = Foreground::Picker(picker);
        }
    }

    pub(in crate::app) fn handle_menu_key(&mut self, key: KeyEvent) -> bool {
        let Foreground::Menu(menu) = &mut self.app.foreground else {
            return false;
        };
        let last = menu.purpose.len().saturating_sub(1);
        let index = match keymap::menu(key) {
            Some(MenuKey::Close) => {
                self.app.close_overlay();
                return true;
            }
            Some(MenuKey::Up) => {
                menu.selected = menu.selected.saturating_sub(1);
                return true;
            }
            Some(MenuKey::Down) => {
                menu.selected = (menu.selected + 1).min(last);
                return true;
            }
            Some(MenuKey::Choose) => menu.selected,
            Some(MenuKey::Pick(index)) if index <= last => index,
            Some(MenuKey::Pick(_)) | None => return false,
        };
        let Foreground::Menu(menu) = std::mem::take(&mut self.app.foreground) else {
            return false;
        };
        // The menu closed, so the frame changes whatever the choice does.
        match menu.purpose {
            MenuPurpose::HistoryActions => {
                if let Some(&action) = HistoryAction::ALL.get(index) {
                    self.run_history_action(action);
                }
            }
            MenuPurpose::Notes { ids, action } => {
                if let Some(&id) = ids.get(index) {
                    self.apply_note_action(id, action);
                }
            }
            MenuPurpose::TicketState { id, current, .. } => {
                if let Some(&state) = TicketState::ALL.get(index) {
                    self.set_ticket_state(id, current, state);
                }
            }
        }
        true
    }
}

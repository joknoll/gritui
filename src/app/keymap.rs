//! Every key binding. Each input context maps a key to what it means there; handlers act on
//! the meaning and never inspect key codes. A context binds exactly the keys listed here, so a
//! key missing from a table is unbound in that context.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{View, diff::HunkDirection, review::Prefix};

/// Cursor movement. Which keys produce which movement differs per context.
#[derive(Clone, Copy)]
pub(in crate::app) enum Nav {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// The first `g` of `gg`.
    GPrefix,
    Left,
    Right,
}

/// Commands that write review notes, shared by every pane that shows reviewable lines.
#[derive(Clone, Copy)]
pub(in crate::app) enum ReviewKey {
    NoteLines,
    NoteHunk,
    NoteFile,
    ToggleVisual,
    EditNote,
    EditNoteExternally,
    Undo,
    CopyReview,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum ConfirmKey {
    Accept,
    Decline,
    Dismiss,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum HelpKey {
    Close,
    Move(Nav),
}

/// A vertical menu: the note chooser and the History action list.
#[derive(Clone, Copy)]
pub(in crate::app) enum MenuKey {
    Close,
    Up,
    Down,
    Choose,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum TextEdit {
    Insert(char),
    Newline,
    Indent,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    Backspace,
    Delete,
}

/// The one-line History prompt (search, branch names).
#[derive(Clone, Copy)]
pub(in crate::app) enum LineKey {
    Cancel,
    Submit,
    Edit(TextEdit),
}

#[derive(Clone, Copy)]
pub(in crate::app) enum CommitEditorKey {
    /// Hide the editor while its commit runs.
    Hide,
    /// Hide the editor and handle the same key again as a view switch.
    HideAndForward,
    Close,
    Amend,
    Commit,
    Edit(TextEdit),
}

#[derive(Clone, Copy)]
pub(in crate::app) enum NoteEditorKey {
    Close,
    Save,
    Edit(TextEdit),
}

/// Keys that work in every view when no overlay is open.
#[derive(Clone, Copy)]
pub(in crate::app) enum GlobalKey {
    Help,
    Redo,
    ToggleOutput,
    ScrollOutput(HunkDirection),
    Quit,
    ShowView(View),
}

/// Helix-style selection keys in a focused diff or source pane.
#[derive(Clone, Copy)]
pub(in crate::app) enum PreviewKey {
    Prefix(Prefix),
    Collapse,
    ClearSelection,
    ExtendLine,
    Scroll(isize),
}

/// The key after a selection prefix (`m`, `ma`, `mi`, `g`).
#[derive(Clone, Copy)]
pub(in crate::app) enum PreviewSuffix {
    Cancel,
    Prefix(Prefix),
    Paragraph,
    Top,
    Bottom,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum NoteKey {
    /// `d`; a second `d` opens the delete chooser.
    Delete,
    /// `[` or `]`, completed by a [`NoteJump`] key.
    Navigate(HunkDirection),
    /// `e`/`E` act on the active note, so they keep it active.
    Edit,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum NoteJump {
    Note,
    Hunk,
    Paragraph,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum StatusKey {
    SwitchList,
    Move(Nav),
    NextPane,
    PreviousPane,
    Review(ReviewKey),
    Stage,
    Revert,
    Commit,
    AbortRevert,
    StageAll,
    Fetch,
    Push,
    OpenFile,
    ScrollOutput(HunkDirection),
    Back,
    Reload,
    ShrinkPane,
    GrowPane,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum HistoryKey {
    Open,
    Branches,
    Search,
    NextMatch,
    PreviousMatch,
    ClearSearch,
    Actions,
    Move(Nav),
    Reword,
}

/// History commit detail: the file tree and the commit message pane.
#[derive(Clone, Copy)]
pub(in crate::app) enum DetailKey {
    NextPane,
    PreviousPane,
    Back,
    Reword,
    Open,
    Move(Nav),
}

#[derive(Clone, Copy)]
pub(in crate::app) enum HistoryDiffKey {
    Back,
    Fullscreen,
    OpenFile,
    Reword,
    Move(Nav),
    Review(ReviewKey),
}

#[derive(Clone, Copy)]
pub(in crate::app) enum BranchKey {
    Close,
    Move(Nav),
    Search,
    NextMatch,
    PreviousMatch,
    Checkout,
    Create,
    Rename,
    Delete,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum FilesKey {
    SwitchPane,
    Back,
    Reload,
    ShowHistory,
    ShowBlame,
    ShowSource,
    Open,
    Move(Nav),
    Review(ReviewKey),
}

pub(in crate::app) fn confirm(key: KeyEvent) -> Option<ConfirmKey> {
    match key.code {
        KeyCode::Char('y') | KeyCode::Enter => Some(ConfirmKey::Accept),
        KeyCode::Char('n') => Some(ConfirmKey::Decline),
        KeyCode::Esc => Some(ConfirmKey::Dismiss),
        _ => None,
    }
}

pub(in crate::app) fn help(key: KeyEvent) -> Option<HelpKey> {
    let nav = match key.code {
        KeyCode::Esc | KeyCode::Char('?' | 'q') => return Some(HelpKey::Close),
        KeyCode::Down | KeyCode::Char('j') => Nav::Down,
        KeyCode::Up | KeyCode::Char('k') => Nav::Up,
        KeyCode::PageDown => Nav::PageDown,
        KeyCode::PageUp => Nav::PageUp,
        KeyCode::Home | KeyCode::Char('g') => Nav::Top,
        KeyCode::End | KeyCode::Char('G') => Nav::Bottom,
        _ => return None,
    };
    Some(HelpKey::Move(nav))
}

pub(in crate::app) fn menu(key: KeyEvent) -> Option<MenuKey> {
    match key.code {
        KeyCode::Esc => Some(MenuKey::Close),
        KeyCode::Up | KeyCode::Char('k') => Some(MenuKey::Up),
        KeyCode::Down | KeyCode::Char('j') => Some(MenuKey::Down),
        KeyCode::Enter => Some(MenuKey::Choose),
        _ => None,
    }
}

pub(in crate::app) fn line_input(key: KeyEvent) -> Option<LineKey> {
    match key.code {
        KeyCode::Esc => Some(LineKey::Cancel),
        KeyCode::Enter => Some(LineKey::Submit),
        KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(LineKey::Edit(TextEdit::Insert(character)))
        }
        KeyCode::Backspace => Some(LineKey::Edit(TextEdit::Backspace)),
        _ => None,
    }
}

/// `committing`: the editor's own commit is running, so it can only be hidden.
pub(in crate::app) fn commit_editor(key: KeyEvent, committing: bool) -> Option<CommitEditorKey> {
    if committing {
        match key.code {
            KeyCode::Esc => return Some(CommitEditorKey::Hide),
            KeyCode::Char('1'..='3') => return Some(CommitEditorKey::HideAndForward),
            _ => {}
        }
    }
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Esc => Some(CommitEditorKey::Close),
        KeyCode::Char('a') if control => Some(CommitEditorKey::Amend),
        KeyCode::Char('d' | 's') if control => Some(CommitEditorKey::Commit),
        KeyCode::Char(character) if !control => {
            Some(CommitEditorKey::Edit(TextEdit::Insert(character)))
        }
        KeyCode::Enter => Some(CommitEditorKey::Edit(TextEdit::Newline)),
        KeyCode::Backspace => Some(CommitEditorKey::Edit(TextEdit::Backspace)),
        _ => None,
    }
}

pub(in crate::app) fn note_editor(key: KeyEvent) -> Option<NoteEditorKey> {
    let save = (key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL))
        || (key.code == KeyCode::Enter && key.modifiers.is_empty());
    if key.code == KeyCode::Esc {
        return Some(NoteEditorKey::Close);
    }
    if save {
        return Some(NoteEditorKey::Save);
    }
    let edit = match key.code {
        KeyCode::Char(character)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            TextEdit::Insert(character)
        }
        KeyCode::Enter => TextEdit::Newline,
        KeyCode::Tab => TextEdit::Indent,
        KeyCode::Left => TextEdit::Left,
        KeyCode::Right => TextEdit::Right,
        KeyCode::Home => TextEdit::Home,
        KeyCode::End => TextEdit::End,
        KeyCode::Up => TextEdit::Up,
        KeyCode::Down => TextEdit::Down,
        KeyCode::Backspace => TextEdit::Backspace,
        KeyCode::Delete => TextEdit::Delete,
        _ => return None,
    };
    Some(NoteEditorKey::Edit(edit))
}

pub(in crate::app) fn global(key: KeyEvent) -> Option<GlobalKey> {
    match key.code {
        KeyCode::Char('?') => Some(GlobalKey::Help),
        KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            Some(GlobalKey::Redo)
        }
        KeyCode::Char('O') => Some(GlobalKey::ToggleOutput),
        KeyCode::Char('[') => Some(GlobalKey::ScrollOutput(HunkDirection::Previous)),
        KeyCode::Char(']') => Some(GlobalKey::ScrollOutput(HunkDirection::Next)),
        KeyCode::Char('q') => Some(GlobalKey::Quit),
        KeyCode::Char(number @ '1'..='3') => view_for_number(number).map(GlobalKey::ShowView),
        _ => None,
    }
}

fn view_for_number(number: char) -> Option<View> {
    View::ALL.into_iter().find(|view| view.number() == number)
}

pub(in crate::app) fn preview(key: KeyEvent) -> Option<PreviewKey> {
    if key.modifiers.is_empty() {
        return match key.code {
            KeyCode::Char('m') => Some(PreviewKey::Prefix(Prefix::Match)),
            KeyCode::Char('g') => Some(PreviewKey::Prefix(Prefix::Goto)),
            KeyCode::Char(';') => Some(PreviewKey::Collapse),
            KeyCode::Esc => Some(PreviewKey::ClearSelection),
            KeyCode::Char('x') => Some(PreviewKey::ExtendLine),
            _ => None,
        };
    }
    if key.modifiers != KeyModifiers::CONTROL {
        return None;
    }
    match key.code {
        KeyCode::Char('d') => Some(PreviewKey::Scroll(10)),
        KeyCode::Char('u') => Some(PreviewKey::Scroll(-10)),
        KeyCode::Char('f') => Some(PreviewKey::Scroll(20)),
        KeyCode::Char('b') => Some(PreviewKey::Scroll(-20)),
        _ => None,
    }
}

pub(in crate::app) fn preview_suffix(prefix: Prefix, key: KeyEvent) -> Option<PreviewSuffix> {
    if key.code == KeyCode::Esc {
        return Some(PreviewSuffix::Cancel);
    }
    if !key.modifiers.is_empty() {
        return None;
    }
    match (prefix, key.code) {
        (Prefix::Match, KeyCode::Char('a')) => Some(PreviewSuffix::Prefix(Prefix::Around)),
        (Prefix::Match, KeyCode::Char('i')) => Some(PreviewSuffix::Prefix(Prefix::Inside)),
        (Prefix::Around | Prefix::Inside, KeyCode::Char('p')) => Some(PreviewSuffix::Paragraph),
        (Prefix::Goto, KeyCode::Char('g')) => Some(PreviewSuffix::Top),
        (Prefix::Goto, KeyCode::Char('e')) => Some(PreviewSuffix::Bottom),
        _ => None,
    }
}

pub(in crate::app) fn note(key: KeyEvent) -> Option<NoteKey> {
    match key.code {
        KeyCode::Char('d') if key.modifiers.is_empty() => Some(NoteKey::Delete),
        KeyCode::Char('[') => Some(NoteKey::Navigate(HunkDirection::Previous)),
        KeyCode::Char(']') => Some(NoteKey::Navigate(HunkDirection::Next)),
        KeyCode::Char('e' | 'E') => Some(NoteKey::Edit),
        _ => None,
    }
}

pub(in crate::app) fn note_jump(key: KeyEvent) -> Option<NoteJump> {
    if !key.modifiers.is_empty() {
        return None;
    }
    match key.code {
        KeyCode::Char('n') => Some(NoteJump::Note),
        KeyCode::Char('c') => Some(NoteJump::Hunk),
        KeyCode::Char('p') => Some(NoteJump::Paragraph),
        _ => None,
    }
}

fn review(key: KeyEvent) -> Option<ReviewKey> {
    match key.code {
        KeyCode::Char('n') => Some(ReviewKey::NoteLines),
        KeyCode::Char('N') => Some(ReviewKey::NoteHunk),
        KeyCode::Char('C') => Some(ReviewKey::NoteFile),
        KeyCode::Char('v') => Some(ReviewKey::ToggleVisual),
        KeyCode::Char('e') => Some(ReviewKey::EditNote),
        KeyCode::Char('E') => Some(ReviewKey::EditNoteExternally),
        KeyCode::Char('u') => Some(ReviewKey::Undo),
        KeyCode::Char('y') => Some(ReviewKey::CopyReview),
        _ => None,
    }
}

pub(in crate::app) fn status(key: KeyEvent) -> Option<StatusKey> {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let action = match key.code {
        KeyCode::Char('w') => StatusKey::SwitchList,
        KeyCode::Char('h') => StatusKey::Move(Nav::Left),
        KeyCode::Char('l') => StatusKey::Move(Nav::Right),
        KeyCode::Tab => StatusKey::NextPane,
        KeyCode::BackTab => StatusKey::PreviousPane,
        KeyCode::Down | KeyCode::Char('j') => StatusKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => StatusKey::Move(Nav::Up),
        KeyCode::PageDown => StatusKey::Move(Nav::PageDown),
        KeyCode::PageUp => StatusKey::Move(Nav::PageUp),
        KeyCode::Char('d') if control => StatusKey::Move(Nav::PageDown),
        KeyCode::Char('u') if control => StatusKey::Move(Nav::PageUp),
        KeyCode::Char('G') => StatusKey::Move(Nav::Bottom),
        KeyCode::Char('g') => StatusKey::Move(Nav::GPrefix),
        KeyCode::Enter => StatusKey::Stage,
        KeyCode::Char('r') => StatusKey::Revert,
        KeyCode::Char('c') => StatusKey::Commit,
        KeyCode::Char('A') => StatusKey::AbortRevert,
        KeyCode::Char('a') => StatusKey::StageAll,
        KeyCode::Char('f') => StatusKey::Fetch,
        KeyCode::Char('p') => StatusKey::Push,
        KeyCode::Char('o') => StatusKey::OpenFile,
        KeyCode::Char('[') => StatusKey::ScrollOutput(HunkDirection::Previous),
        KeyCode::Char(']') => StatusKey::ScrollOutput(HunkDirection::Next),
        KeyCode::Esc => StatusKey::Back,
        KeyCode::Char('R') => StatusKey::Reload,
        KeyCode::Char('<') => StatusKey::ShrinkPane,
        KeyCode::Char('>') => StatusKey::GrowPane,
        _ => return review(key).map(StatusKey::Review),
    };
    Some(action)
}

pub(in crate::app) fn history(key: KeyEvent) -> Option<HistoryKey> {
    let action = match key.code {
        KeyCode::Enter | KeyCode::Char('l') => HistoryKey::Open,
        KeyCode::Char('b') => HistoryKey::Branches,
        KeyCode::Char('/') => HistoryKey::Search,
        KeyCode::Char('n') => HistoryKey::NextMatch,
        KeyCode::Char('N') => HistoryKey::PreviousMatch,
        KeyCode::Esc => HistoryKey::ClearSearch,
        KeyCode::Char('a') => HistoryKey::Actions,
        KeyCode::Down | KeyCode::Char('j') => HistoryKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => HistoryKey::Move(Nav::Up),
        KeyCode::PageDown => HistoryKey::Move(Nav::PageDown),
        KeyCode::PageUp => HistoryKey::Move(Nav::PageUp),
        KeyCode::Char('G') => HistoryKey::Move(Nav::Bottom),
        KeyCode::Char('g') => HistoryKey::Move(Nav::GPrefix),
        KeyCode::Char('r') => HistoryKey::Reword,
        _ => return None,
    };
    Some(action)
}

pub(in crate::app) fn history_detail(key: KeyEvent) -> Option<DetailKey> {
    let action = match key.code {
        KeyCode::Tab => DetailKey::NextPane,
        KeyCode::BackTab => DetailKey::PreviousPane,
        KeyCode::Esc => DetailKey::Back,
        KeyCode::Char('r') => DetailKey::Reword,
        KeyCode::Enter => DetailKey::Open,
        KeyCode::Down | KeyCode::Char('j') => DetailKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => DetailKey::Move(Nav::Up),
        KeyCode::PageDown => DetailKey::Move(Nav::PageDown),
        KeyCode::PageUp => DetailKey::Move(Nav::PageUp),
        KeyCode::Home => DetailKey::Move(Nav::Top),
        KeyCode::End | KeyCode::Char('G') => DetailKey::Move(Nav::Bottom),
        KeyCode::Char('g') => DetailKey::Move(Nav::GPrefix),
        KeyCode::Left | KeyCode::Char('h') => DetailKey::Move(Nav::Left),
        KeyCode::Right | KeyCode::Char('l') => DetailKey::Move(Nav::Right),
        _ => return None,
    };
    Some(action)
}

pub(in crate::app) fn history_diff(key: KeyEvent) -> Option<HistoryDiffKey> {
    let action = match key.code {
        KeyCode::Esc => HistoryDiffKey::Back,
        KeyCode::Char('l') => HistoryDiffKey::Fullscreen,
        KeyCode::Char('o') => HistoryDiffKey::OpenFile,
        KeyCode::Char('r') => HistoryDiffKey::Reword,
        KeyCode::Down | KeyCode::Char('j') => HistoryDiffKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => HistoryDiffKey::Move(Nav::Up),
        KeyCode::PageDown => HistoryDiffKey::Move(Nav::PageDown),
        KeyCode::PageUp => HistoryDiffKey::Move(Nav::PageUp),
        _ => return review(key).map(HistoryDiffKey::Review),
    };
    Some(action)
}

pub(in crate::app) fn branches(key: KeyEvent) -> Option<BranchKey> {
    let action = match key.code {
        KeyCode::Esc | KeyCode::Char('b') => BranchKey::Close,
        KeyCode::Down | KeyCode::Char('j') => BranchKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => BranchKey::Move(Nav::Up),
        KeyCode::Char('/') => BranchKey::Search,
        KeyCode::Char('n') => BranchKey::NextMatch,
        KeyCode::Char('N') => BranchKey::PreviousMatch,
        KeyCode::Enter => BranchKey::Checkout,
        KeyCode::Char('c') => BranchKey::Create,
        KeyCode::Char('r') => BranchKey::Rename,
        KeyCode::Char('d') => BranchKey::Delete,
        _ => return None,
    };
    Some(action)
}

/// The Files view, in source, blame and file-history modes.
pub(in crate::app) fn files(key: KeyEvent) -> Option<FilesKey> {
    let action = match key.code {
        KeyCode::Tab | KeyCode::BackTab => FilesKey::SwitchPane,
        KeyCode::Esc => FilesKey::Back,
        KeyCode::Char('R') => FilesKey::Reload,
        KeyCode::Char('H') => FilesKey::ShowHistory,
        KeyCode::Char('b') => FilesKey::ShowBlame,
        KeyCode::Char('s') => FilesKey::ShowSource,
        KeyCode::Enter => FilesKey::Open,
        KeyCode::Down | KeyCode::Char('j') => FilesKey::Move(Nav::Down),
        KeyCode::Up | KeyCode::Char('k') => FilesKey::Move(Nav::Up),
        KeyCode::PageDown => FilesKey::Move(Nav::PageDown),
        KeyCode::PageUp => FilesKey::Move(Nav::PageUp),
        KeyCode::Char('G') => FilesKey::Move(Nav::Bottom),
        KeyCode::Char('g') => FilesKey::Move(Nav::GPrefix),
        KeyCode::Left | KeyCode::Char('h') => FilesKey::Move(Nav::Left),
        KeyCode::Right | KeyCode::Char('l') => FilesKey::Move(Nav::Right),
        _ => return review(key).map(FilesKey::Review),
    };
    Some(action)
}

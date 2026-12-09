//! Every key binding. Each input context maps key to what it means there, so handlers never
//! inspect key codes; key missing from context's table is unbound there.
use crossterm::event::{
    KeyCode::{
        self, BackTab, Backspace, Char, Delete, Down, End, Enter, Esc, Home, Left, PageDown,
        PageUp, Right, Tab, Up,
    },
    KeyEvent, KeyModifiers,
};

use crate::app::{View, diff::HunkDirection, tickets::Direction};

/// Cursor movement; each context picks its own keys for it.
#[derive(Clone, Copy)]
pub(in crate::app) enum Nav {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// First `g` of `gg`.
    GPrefix,
    Left,
    Right,
}

/// Note commands, shared by every pane that shows reviewable lines.
#[derive(Clone, Copy)]
pub(in crate::app) enum ReviewKey {
    NoteLines,
    NoteFile,
    ToggleVisual,
    EditNote,
    EditNoteExternally,
    CopyReview,
}

pub(in crate::app) enum ConfirmKey {
    Accept,
    Decline,
    Dismiss,
}

/// Full-screen pager: help and operation log.
pub(in crate::app) enum PagerKey {
    Close,
    Move(Nav),
}

/// File finder and picker: arrows move selection while characters edit query.
pub(in crate::app) enum FinderKey {
    Up,
    Down,
    Input(LineKey),
}

/// Vertical menu: note chooser and History action list.
pub(in crate::app) enum MenuKey {
    Close,
    Up,
    Down,
    Choose,
    /// `1`–`9` choose numbered entry at this index.
    Pick(usize),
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
    DeleteWord,
    DeleteToStart,
}

/// One-line prompt or file finder's query.
pub(in crate::app) enum LineKey {
    Cancel,
    Submit,
    /// `ctrl-e`: submit, then continue in external editor where prompt supports it.
    SubmitAndEdit,
    Edit(TextEdit),
}

pub(in crate::app) enum CommitEditorKey {
    /// Hide editor while its commit runs.
    Hide,
    /// Hide editor and handle same key again as view switch.
    HideAndForward,
    Close,
    Amend,
    Commit,
    Edit(TextEdit),
}

pub(in crate::app) enum NoteEditorKey {
    Close,
    Save,
    Edit(TextEdit),
}

/// Keys that work in every view when no overlay is open.
pub(in crate::app) enum GlobalKey {
    Help,
    OperationLog,
    Quit,
    ShowView(View),
}

pub(in crate::app) enum TicketsKey {
    Move(Nav),
    /// Move selected card to adjacent lane, as in tiui.
    MoveCard(Direction),
    Lifecycle,
    AssignToMe,
    Edit,
    Comment,
    New,
    Detail,
    Back,
    Backlog,
    Filter,
    Refresh,
    /// Run `ti init` where no local store exists yet.
    Init,
    Assign,
    Priority,
    Tags,
    Milestone,
    /// `ti sync` with git-meta remote.
    Sync,
    Fetch,
    Push,
}

/// Selection keys in focused diff or source pane.
pub(in crate::app) enum PreviewKey {
    Collapse,
    ClearSelection,
    Scroll(isize),
}

pub(in crate::app) enum NoteKey {
    /// `d`; second `d` opens delete chooser.
    Delete,
    /// `[` or `]`, completed by [`NoteJump`] key.
    Navigate(HunkDirection),
    /// `e`/`E` act on active note, so they keep it active.
    Edit,
}

pub(in crate::app) enum NoteJump {
    Note,
    Hunk,
}

#[derive(Clone, Copy)]
pub(in crate::app) enum StatusKey {
    SwitchList,
    Move(Nav),
    NextPane,
    PreviousPane,
    Review(ReviewKey),
    Stage,
    Discard,
    Commit,
    StageAll,
    Fetch,
    Push,
    OpenFile,
    Back,
    Reload,
    ShrinkPane,
    GrowPane,
}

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

/// History commit detail: file tree and commit message pane.
#[derive(Clone, Copy)]
pub(in crate::app) enum DetailKey {
    NextPane,
    PreviousPane,
    Back,
    Reword,
    Open,
    Move(Nav),
}

pub(in crate::app) enum HistoryDiffKey {
    Back,
    Fullscreen,
    OpenFile,
    ViewSource,
    Reword,
    Move(Nav),
    Review(ReviewKey),
}

pub(in crate::app) enum HistorySourceKey {
    Back,
    Move(Nav),
}

pub(in crate::app) enum BranchReviewKey {
    Back,
    SwitchPane,
    Open,
    Reload,
    ToggleViewed,
    Move(Nav),
}

pub(in crate::app) enum BranchKey {
    Close,
    Move(Nav),
    Search,
    NextMatch,
    PreviousMatch,
    Checkout,
    CompareWithHead,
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
    ShowSource,
    Find,
    Open,
    Move(Nav),
    Review(ReviewKey),
}

/// Ignores modifiers; contexts check them where needed.
macro_rules! bindings {
    ($key:expr; $($codes:pat => $action:expr),+ $(,)?) => {
        match $key {
            $($codes => Some($action),)+
            _ => None,
        }
    };
}

/// View keys take Shift but neither Control nor Alt, so chords never trigger plain commands.
const fn chorded(key: KeyEvent) -> bool {
    key.modifiers
        .intersects(KeyModifiers::CONTROL.union(KeyModifiers::ALT))
}

const fn row_nav(code: KeyCode) -> Option<Nav> {
    bindings!(code;
        Down | Char('j') => Nav::Down,
        Up | Char('k') => Nav::Up,
    )
}

fn list_nav(code: KeyCode) -> Option<Nav> {
    row_nav(code).or(bindings!(code; PageDown => Nav::PageDown, PageUp => Nav::PageUp))
}

pub(in crate::app) const fn confirm(key: KeyEvent) -> Option<ConfirmKey> {
    bindings!(key.code;
        Char('y' | '1') | Enter => ConfirmKey::Accept,
        Char('n' | '2') => ConfirmKey::Decline,
        Esc => ConfirmKey::Dismiss,
    )
}

pub(in crate::app) fn pager(key: KeyEvent) -> Option<PagerKey> {
    bindings!(key.code;
        Esc | Char('?' | 'q' | 'O') => PagerKey::Close,
        Home | Char('g') => PagerKey::Move(Nav::Top),
        End | Char('G') => PagerKey::Move(Nav::Bottom),
    )
    .or_else(|| list_nav(key.code).map(PagerKey::Move))
}

pub(in crate::app) const fn menu(key: KeyEvent) -> Option<MenuKey> {
    bindings!(key.code;
        Esc => MenuKey::Close,
        Up | Char('k') => MenuKey::Up,
        Down | Char('j') => MenuKey::Down,
        Enter => MenuKey::Choose,
        Char('1') => MenuKey::Pick(0),
        Char('2') => MenuKey::Pick(1),
        Char('3') => MenuKey::Pick(2),
        Char('4') => MenuKey::Pick(3),
        Char('5') => MenuKey::Pick(4),
        Char('6') => MenuKey::Pick(5),
        Char('7') => MenuKey::Pick(6),
        Char('8') => MenuKey::Pick(7),
        Char('9') => MenuKey::Pick(8),
    )
}

/// Editing keys shared by every text field. `Enter` and `Tab` are left to field, since what
/// they do differs between one line and multi-line editor. Alt-modified characters are typed,
/// because some terminals report `AltGr` compositions with Alt.
const fn text_edit(key: KeyEvent) -> Option<TextEdit> {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return bindings!(key.code;
            Char('w') | Backspace => TextEdit::DeleteWord,
            Char('u') => TextEdit::DeleteToStart,
        );
    }
    match key.code {
        Char(character) => Some(TextEdit::Insert(character)),
        Backspace if key.modifiers.contains(KeyModifiers::ALT) => Some(TextEdit::DeleteWord),
        Left => Some(TextEdit::Left),
        Right => Some(TextEdit::Right),
        Home => Some(TextEdit::Home),
        End => Some(TextEdit::End),
        Up => Some(TextEdit::Up),
        Down => Some(TextEdit::Down),
        Backspace => Some(TextEdit::Backspace),
        Delete => Some(TextEdit::Delete),
        _ => None,
    }
}

pub(in crate::app) fn line_input(key: KeyEvent) -> Option<LineKey> {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == Char('e') {
        return Some(LineKey::SubmitAndEdit);
    }
    bindings!(key.code; Esc => LineKey::Cancel, Enter => LineKey::Submit)
        .or_else(|| text_edit(key).map(LineKey::Edit))
}

pub(in crate::app) fn finder(key: KeyEvent) -> Option<FinderKey> {
    bindings!(key.code;
        Up => FinderKey::Up,
        Down => FinderKey::Down,
    )
    .or_else(|| line_input(key).map(FinderKey::Input))
}

/// During its own commit, Escape hides editor and view keys also pass through.
/// Caller still handles any other keys according to operation state.
pub(in crate::app) fn commit_editor(key: KeyEvent, committing: bool) -> Option<CommitEditorKey> {
    if committing {
        if key.code == Esc {
            return Some(CommitEditorKey::Hide);
        }
        if view_number(key.code).is_some() {
            return Some(CommitEditorKey::HideAndForward);
        }
    }
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && let Some(action) = bindings!(key.code;
            Char('a') => CommitEditorKey::Amend,
            Char('d' | 's') => CommitEditorKey::Commit,
        )
    {
        return Some(action);
    }
    bindings!(key.code;
        Esc => CommitEditorKey::Close,
        Enter => CommitEditorKey::Edit(TextEdit::Newline),
        Tab => CommitEditorKey::Edit(TextEdit::Indent),
    )
    .or_else(|| text_edit(key).map(CommitEditorKey::Edit))
}

pub(in crate::app) fn note_editor(key: KeyEvent) -> Option<NoteEditorKey> {
    if (key.code == Char('s') && key.modifiers.contains(KeyModifiers::CONTROL))
        || (key.code == Enter && key.modifiers.is_empty())
    {
        return Some(NoteEditorKey::Save);
    }
    // Unlike other fields, a note types only unmodified or shifted characters.
    if key.modifiers.contains(KeyModifiers::ALT) && matches!(key.code, Char(_)) {
        return None;
    }
    bindings!(key.code;
        Esc => NoteEditorKey::Close,
        Enter => NoteEditorKey::Edit(TextEdit::Newline),
        Tab => NoteEditorKey::Edit(TextEdit::Indent),
    )
    .or_else(|| text_edit(key).map(NoteEditorKey::Edit))
}

pub(in crate::app) fn global(key: KeyEvent) -> Option<GlobalKey> {
    if let Some(number) = view_number(key.code) {
        return View::ALL
            .into_iter()
            .find(|view| view.number() == number)
            .map(GlobalKey::ShowView);
    }
    bindings!(key.code;
        Char('?') => GlobalKey::Help,
        Char('O') => GlobalKey::OperationLog,
        Char('q') => GlobalKey::Quit,
    )
}

const fn view_number(code: KeyCode) -> Option<char> {
    if let Char(number @ '1'..='4') = code {
        return Some(number);
    }
    None
}

pub(in crate::app) fn tickets(key: KeyEvent) -> Option<TicketsKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Left | Char('h') | BackTab => TicketsKey::Move(Nav::Left),
        Right | Char('l') | Tab => TicketsKey::Move(Nav::Right),
        Char('H') => TicketsKey::MoveCard(Direction::Previous),
        Char('L') => TicketsKey::MoveCard(Direction::Next),
        Char('s') => TicketsKey::Lifecycle,
        Char('A') => TicketsKey::AssignToMe,
        Char('e') => TicketsKey::Edit,
        Char('c') => TicketsKey::Comment,
        Char('n') => TicketsKey::New,
        Enter => TicketsKey::Detail,
        Esc => TicketsKey::Back,
        Char('b') => TicketsKey::Backlog,
        Char('/') => TicketsKey::Filter,
        Char('r' | 'R') => TicketsKey::Refresh,
        Char('I') => TicketsKey::Init,
        Char('a') => TicketsKey::Assign,
        Char('P') => TicketsKey::Priority,
        Char('t') => TicketsKey::Tags,
        Char('m') => TicketsKey::Milestone,
        Char('S') => TicketsKey::Sync,
        Char('f') => TicketsKey::Fetch,
        Char('p') => TicketsKey::Push,
    )
    .or_else(|| row_nav(key.code).map(TicketsKey::Move))
}

pub(in crate::app) fn preview(key: KeyEvent) -> Option<PreviewKey> {
    if key.modifiers.is_empty() {
        return bindings!(key.code;
            Char(';') => PreviewKey::Collapse,
            Esc => PreviewKey::ClearSelection,
        );
    }
    if key.modifiers != KeyModifiers::CONTROL {
        return None;
    }
    bindings!(key.code;
        Char('d') => PreviewKey::Scroll(10),
        Char('u') => PreviewKey::Scroll(-10),
        Char('f') => PreviewKey::Scroll(20),
        Char('b') => PreviewKey::Scroll(-20),
    )
}

pub(in crate::app) const fn note(key: KeyEvent) -> Option<NoteKey> {
    if key.modifiers.is_empty() && matches!(key.code, Char('d')) {
        return Some(NoteKey::Delete);
    }
    bindings!(key.code;
        Char('[') => NoteKey::Navigate(HunkDirection::Previous),
        Char(']') => NoteKey::Navigate(HunkDirection::Next),
        Char('e' | 'E') => NoteKey::Edit,
    )
}

pub(in crate::app) const fn note_jump(key: KeyEvent) -> Option<NoteJump> {
    if !key.modifiers.is_empty() {
        return None;
    }
    bindings!(key.code; Char('n') => NoteJump::Note, Char('c') => NoteJump::Hunk)
}

const fn review(code: KeyCode) -> Option<ReviewKey> {
    bindings!(code;
        Char('n') => ReviewKey::NoteLines,
        Char('C') => ReviewKey::NoteFile,
        Char('v') => ReviewKey::ToggleVisual,
        Char('e') => ReviewKey::EditNote,
        Char('E') => ReviewKey::EditNoteExternally,
        Char('y') => ReviewKey::CopyReview,
    )
}

pub(in crate::app) fn status(key: KeyEvent) -> Option<StatusKey> {
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && let Some(nav) = bindings!(key.code;
            Char('d') => Nav::PageDown,
            Char('u') => Nav::PageUp,
        )
    {
        return Some(StatusKey::Move(nav));
    }
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Char('w') => StatusKey::SwitchList,
        Char('h') => StatusKey::Move(Nav::Left),
        Char('l') => StatusKey::Move(Nav::Right),
        Tab => StatusKey::NextPane,
        BackTab => StatusKey::PreviousPane,
        Char('G') => StatusKey::Move(Nav::Bottom),
        Char('g') => StatusKey::Move(Nav::GPrefix),
        Enter => StatusKey::Stage,
        Char('r') => StatusKey::Discard,
        Char('c') => StatusKey::Commit,
        Char('a') => StatusKey::StageAll,
        Char('f') => StatusKey::Fetch,
        Char('p') => StatusKey::Push,
        Char('o') => StatusKey::OpenFile,
        Esc => StatusKey::Back,
        Char('R') => StatusKey::Reload,
        Char('<') => StatusKey::ShrinkPane,
        Char('>') => StatusKey::GrowPane,
    )
    .or_else(|| list_nav(key.code).map(StatusKey::Move))
    .or_else(|| review(key.code).map(StatusKey::Review))
}

pub(in crate::app) fn history(key: KeyEvent) -> Option<HistoryKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Enter | Char('l') => HistoryKey::Open,
        Char('b') => HistoryKey::Branches,
        Char('/') => HistoryKey::Search,
        Char('n') => HistoryKey::NextMatch,
        Char('N') => HistoryKey::PreviousMatch,
        Esc => HistoryKey::ClearSearch,
        Char('a') => HistoryKey::Actions,
        Char('G') => HistoryKey::Move(Nav::Bottom),
        Char('g') => HistoryKey::Move(Nav::GPrefix),
        Char('r') => HistoryKey::Reword,
    )
    .or_else(|| list_nav(key.code).map(HistoryKey::Move))
}

pub(in crate::app) fn history_detail(key: KeyEvent) -> Option<DetailKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Tab => DetailKey::NextPane,
        BackTab => DetailKey::PreviousPane,
        Esc => DetailKey::Back,
        Char('r') => DetailKey::Reword,
        Enter => DetailKey::Open,
        Home => DetailKey::Move(Nav::Top),
        End | Char('G') => DetailKey::Move(Nav::Bottom),
        Char('g') => DetailKey::Move(Nav::GPrefix),
        Left | Char('h') => DetailKey::Move(Nav::Left),
        Right | Char('l') => DetailKey::Move(Nav::Right),
    )
    .or_else(|| list_nav(key.code).map(DetailKey::Move))
}

pub(in crate::app) fn history_diff(key: KeyEvent) -> Option<HistoryDiffKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Esc => HistoryDiffKey::Back,
        Char('l') => HistoryDiffKey::Fullscreen,
        Char('o') => HistoryDiffKey::OpenFile,
        Char('s') => HistoryDiffKey::ViewSource,
        Char('r') => HistoryDiffKey::Reword,
    )
    .or_else(|| list_nav(key.code).map(HistoryDiffKey::Move))
    .or_else(|| review(key.code).map(HistoryDiffKey::Review))
}

pub(in crate::app) fn history_source(key: KeyEvent) -> Option<HistorySourceKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Esc => HistorySourceKey::Back,
        Home => HistorySourceKey::Move(Nav::Top),
        End | Char('G') => HistorySourceKey::Move(Nav::Bottom),
        Char('g') => HistorySourceKey::Move(Nav::GPrefix),
        Left | Char('h') => HistorySourceKey::Move(Nav::Left),
        Right | Char('l') => HistorySourceKey::Move(Nav::Right),
    )
    .or_else(|| list_nav(key.code).map(HistorySourceKey::Move))
}

pub(in crate::app) fn branch_review(key: KeyEvent) -> Option<BranchReviewKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Esc => BranchReviewKey::Back,
        Tab | BackTab => BranchReviewKey::SwitchPane,
        Enter => BranchReviewKey::Open,
        Char('R') => BranchReviewKey::Reload,
        Char('v') => BranchReviewKey::ToggleViewed,
        Home => BranchReviewKey::Move(Nav::Top),
        End | Char('G') => BranchReviewKey::Move(Nav::Bottom),
        Char('g') => BranchReviewKey::Move(Nav::GPrefix),
        Left | Char('h') => BranchReviewKey::Move(Nav::Left),
        Right | Char('l') => BranchReviewKey::Move(Nav::Right),
    )
    .or_else(|| list_nav(key.code).map(BranchReviewKey::Move))
}

pub(in crate::app) fn branches(key: KeyEvent) -> Option<BranchKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Esc | Char('b') => BranchKey::Close,
        Char('/') => BranchKey::Search,
        Char('n') => BranchKey::NextMatch,
        Char('N') => BranchKey::PreviousMatch,
        Enter => BranchKey::Checkout,
        Char('=') => BranchKey::CompareWithHead,
        Char('c') => BranchKey::Create,
        Char('r') => BranchKey::Rename,
        Char('d') => BranchKey::Delete,
    )
    .or_else(|| row_nav(key.code).map(BranchKey::Move))
}

/// Both Files modes, source and file history, share these keys.
pub(in crate::app) fn files(key: KeyEvent) -> Option<FilesKey> {
    if chorded(key) {
        return None;
    }
    bindings!(key.code;
        Tab | BackTab => FilesKey::SwitchPane,
        Esc => FilesKey::Back,
        Char('R') => FilesKey::Reload,
        Char('H') => FilesKey::ShowHistory,
        Char('s') => FilesKey::ShowSource,
        Char('/') => FilesKey::Find,
        Enter => FilesKey::Open,
        Char('G') => FilesKey::Move(Nav::Bottom),
        Char('g') => FilesKey::Move(Nav::GPrefix),
        Left | Char('h') => FilesKey::Move(Nav::Left),
        Right | Char('l') => FilesKey::Move(Nav::Right),
    )
    .or_else(|| list_nav(key.code).map(FilesKey::Move))
    .or_else(|| review(key.code).map(FilesKey::Review))
}

#[cfg(test)]
mod tests {
    use super::{
        CommitEditorKey, GlobalKey, LineKey, NoteEditorKey, TextEdit, View, commit_editor, global,
        line_input, note_editor,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers as Mod};

    #[test]
    fn commit_editor_only_forwards_view_keys_while_committing() {
        for (digit, view) in [
            ('1', View::Status),
            ('2', View::History),
            ('3', View::Files),
            ('4', View::Tickets),
        ] {
            let key = KeyEvent::new(KeyCode::Char(digit), Mod::ALT);
            assert!(matches!(
                commit_editor(key, true),
                Some(CommitEditorKey::HideAndForward)
            ));
            assert!(matches!(global(key), Some(GlobalKey::ShowView(target)) if target == view));
            assert!(matches!(
                commit_editor(key, false),
                Some(CommitEditorKey::Edit(TextEdit::Insert(character))) if character == digit
            ));
        }
        let escape = KeyEvent::new(KeyCode::Esc, Mod::SHIFT);
        assert!(matches!(
            commit_editor(escape, true),
            Some(CommitEditorKey::Hide)
        ));
        assert!(matches!(
            commit_editor(escape, false),
            Some(CommitEditorKey::Close)
        ));
        let other_digit = KeyEvent::new(KeyCode::Char('5'), Mod::NONE);
        assert!(matches!(
            commit_editor(other_digit, true),
            Some(CommitEditorKey::Edit(TextEdit::Insert('5')))
        ));
        assert!(global(other_digit).is_none());
    }

    #[test]
    fn editors_apply_different_modifier_rules_to_text_and_enter() {
        let text = KeyEvent::new(KeyCode::Char('é'), Mod::ALT);
        assert!(matches!(
            line_input(text),
            Some(LineKey::Edit(TextEdit::Insert('é')))
        ));
        assert!(matches!(
            commit_editor(text, false),
            Some(CommitEditorKey::Edit(TextEdit::Insert('é')))
        ));
        assert!(note_editor(text).is_none());

        let save = KeyEvent::new(KeyCode::Char('s'), Mod::CONTROL | Mod::ALT);
        assert!(line_input(save).is_none());
        assert!(matches!(
            commit_editor(save, false),
            Some(CommitEditorKey::Commit)
        ));
        assert!(matches!(note_editor(save), Some(NoteEditorKey::Save)));

        let enter = KeyEvent::new(KeyCode::Enter, Mod::NONE);
        let shifted_enter = KeyEvent::new(KeyCode::Enter, Mod::SHIFT);
        assert!(matches!(line_input(shifted_enter), Some(LineKey::Submit)));
        assert!(matches!(
            commit_editor(shifted_enter, false),
            Some(CommitEditorKey::Edit(TextEdit::Newline))
        ));
        assert!(matches!(note_editor(enter), Some(NoteEditorKey::Save)));
        assert!(matches!(
            note_editor(shifted_enter),
            Some(NoteEditorKey::Edit(TextEdit::Newline))
        ));
    }
}

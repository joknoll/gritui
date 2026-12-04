use crate::app::{
    App, RenderState, View, history::HistoryFocus, input::Modal, status::Focus, style, widgets,
};
use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub(super) struct Shortcut {
    pub(super) keys: &'static str,
    pub(super) label: &'static str,
}

const fn shortcut(keys: &'static str, label: &'static str) -> Shortcut {
    Shortcut { keys, label }
}

const GLOBAL: &[Shortcut] = &[
    shortcut("1 / 2 / 3", "status / history / files"),
    shortcut("tab / shift-tab", "change pane focus"),
    shortcut("j/k / arrows", "move selection"),
    shortcut("pgup / pgdn", "move one page"),
    shortcut("gg / G", "first / last item"),
    shortcut("O", "operation log"),
    shortcut("?", "all keys"),
    shortcut("q", "quit"),
];
const NOTES: &[Shortcut] = &[
    shortcut("n", "comment on line or selected range"),
    shortcut("C", "comment on file"),
    shortcut("v", "start or end a line range"),
    shortcut("; / esc", "clear code selection"),
    shortcut("e / E", "edit comment / use external editor"),
    shortcut("dd", "delete comment"),
    shortcut("[n / ]n", "previous / next comment"),
    shortcut("[c / ]c", "previous / next diff hunk"),
    shortcut("y", "copy comments as Markdown"),
    shortcut("enter / ctrl-s", "save comment while editing"),
    shortcut("shift-enter", "insert newline while editing"),
    shortcut("esc", "close comment editor"),
];

impl App {
    /// The keys of the modal layer that takes them, else of the focused view, most useful first.
    pub(super) fn context_shortcuts(&self) -> Vec<Shortcut> {
        let confirm = || vec![shortcut("y/enter", "confirm"), shortcut("n/esc", "cancel")];
        match self.modal() {
            Some(Modal::OperationLog | Modal::Help) => {
                return vec![
                    shortcut("j/k", "scroll"),
                    shortcut("pgup/pgdn", "page"),
                    shortcut("esc", "close"),
                ];
            }
            Some(Modal::Confirmation | Modal::QuitConfirmation) => return confirm(),
            Some(Modal::NoteEditor)
                if self
                    .notes
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.discard_confirmation) =>
            {
                return confirm();
            }
            Some(Modal::NoteChooser | Modal::HistoryActions) => {
                return vec![
                    shortcut("enter", "choose"),
                    shortcut("j/k", "select"),
                    shortcut("esc", "cancel"),
                ];
            }
            Some(Modal::HistoryInput) => {
                return vec![shortcut("enter", "apply"), shortcut("esc", "cancel")];
            }
            Some(Modal::NoteEditor) => {
                return vec![
                    shortcut("enter", "save"),
                    shortcut("shift-enter", "newline"),
                    shortcut("esc", "cancel"),
                ];
            }
            Some(Modal::CommitEditor) if self.operations.running() => {
                return vec![
                    shortcut("esc", "browse while running"),
                    shortcut("1/2/3", "switch view"),
                ];
            }
            Some(Modal::CommitEditor) => {
                return vec![
                    shortcut("ctrl-s", "commit"),
                    shortcut("ctrl-a", "amend"),
                    shortcut("esc", "cancel"),
                ];
            }
            None => {}
        }
        if self.notes.pending_navigation.is_some() && self.preview_focused() {
            return vec![
                shortcut("n", "comment"),
                shortcut("c", "hunk"),
                shortcut("esc", "cancel"),
            ];
        }
        if self.preview_selection().is_some() {
            return vec![
                shortcut("n", "comment on selection"),
                shortcut("j/k", "extend range"),
                shortcut(";/esc", "clear"),
            ];
        }
        self.view_shortcuts()
    }

    fn view_shortcuts(&self) -> Vec<Shortcut> {
        match self.view {
            View::Status if self.status.focus == Focus::Diff => vec![
                shortcut(
                    "enter",
                    if self.diff.staged {
                        "unstage line/hunk"
                    } else {
                        "stage line/hunk"
                    },
                ),
                shortcut("n", "comment"),
                shortcut("v", "range"),
                shortcut(
                    "l",
                    if self.diff.fullscreen {
                        "scroll right"
                    } else {
                        "fullscreen"
                    },
                ),
                shortcut("o", "open file"),
                shortcut("esc", "files"),
                shortcut("y", "copy comments"),
            ],
            View::Status => {
                let staged = self.status.focus == Focus::Staged;
                let mut hints = vec![
                    shortcut("enter", if staged { "unstage" } else { "stage" }),
                    shortcut("l", "open diff"),
                ];
                if staged {
                    hints.push(shortcut("c", "commit"));
                }
                hints.extend([
                    shortcut("r", "discard"),
                    shortcut("f/p", "fetch/push"),
                    shortcut("a", if staged { "unstage all" } else { "stage all" }),
                    shortcut("w", "switch list"),
                    shortcut("R", "refresh"),
                    shortcut("</>", "resize lists"),
                ]);
                hints
            }
            View::History if self.history.branches_open => vec![
                shortcut("enter", "checkout"),
                shortcut("c", "create"),
                shortcut("r", "rename"),
                shortcut("d", "delete"),
                shortcut("/", "search"),
                shortcut("esc", "history"),
                shortcut("n/N", "search match"),
            ],
            View::History if self.history.detail => {
                let mut hints = vec![shortcut("tab", "change pane")];
                if self.history.focus == HistoryFocus::Diff {
                    hints.extend([
                        shortcut("n", "comment"),
                        shortcut("l", "fullscreen"),
                        shortcut("o", "open file"),
                        shortcut("y", "copy comments"),
                    ]);
                } else if self.history.focus == HistoryFocus::Files {
                    hints.push(shortcut("enter/l", "open diff"));
                }
                hints.extend([
                    shortcut("esc", "back"),
                    shortcut("j/k", "move/scroll"),
                    shortcut("r", "reword"),
                ]);
                hints
            }
            View::History => vec![
                shortcut("enter", "details"),
                shortcut("/", "search"),
                shortcut("b", "branches"),
                shortcut("a", "actions"),
                shortcut("r", "reword"),
                shortcut("n/N", "search match"),
            ],
            View::Files => {
                let mut hints = vec![shortcut("tab", "change pane")];
                match self.files.request.mode {
                    crate::repository::files::Mode::Source => hints.extend([
                        shortcut("n", "comment"),
                        shortcut("C", "file comment"),
                        shortcut("H", "file history"),
                    ]),
                    crate::repository::files::Mode::History => {
                        if self.files.source_focus {
                            hints.push(shortcut("n", "comment"));
                        } else {
                            hints.push(shortcut("enter", "open diff"));
                        }
                        hints.push(shortcut("s", "source"));
                    }
                }
                hints.extend([
                    shortcut("y", "copy comments"),
                    shortcut("esc", "back"),
                    shortcut("R", "refresh"),
                ]);
                hints
            }
        }
    }

    /// Every key of the current view, then the keys that work everywhere and in comments, in the
    /// full-screen pager.
    pub(in crate::app) fn draw_help(&self, frame: &mut Frame, render: &mut RenderState) {
        let width = usize::from(frame.area().width);
        let mut rows = vec![Line::raw("")];
        let mut section = |title: &str, shortcuts: &[Shortcut]| {
            rows.push(Line::styled(
                format!("  {title}"),
                Style::default().add_modifier(Modifier::BOLD),
            ));
            for hint in shortcuts {
                let keys = format!("    {:<18} ", hint.keys);
                let indent = UnicodeWidthStr::width(keys.as_str());
                for (index, label) in widgets::wrap(hint.label, width.saturating_sub(indent))
                    .into_iter()
                    .enumerate()
                {
                    rows.push(Line::from(vec![
                        if index == 0 {
                            Span::styled(keys.clone(), style::accent())
                        } else {
                            Span::raw(" ".repeat(indent))
                        },
                        Span::raw(label),
                    ]));
                }
            }
            rows.push(Line::raw(""));
        };
        section(self.view.title(), &self.view_shortcuts());
        section("Everywhere", GLOBAL);
        section("Comments in source and diffs", NOTES);
        super::view::draw_pager(
            frame,
            frame.area(),
            "keys",
            rows,
            self.chrome.help_scroll,
            render,
        );
    }
}

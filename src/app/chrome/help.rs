use crate::app::widgets::panel_border;
use crate::app::{
    App, RenderState, View, history::HistoryFocus, input::Modal, status::Focus, style,
    widgets::centered_size,
};
use ratatui::{
    Frame,
    style::Modifier,
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthChar;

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
    shortcut("y", "copy review Markdown"),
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
                shortcut("y", "copy review"),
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
                        shortcut("y", "copy review"),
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
                    shortcut("y", "copy review"),
                    shortcut("esc", "back"),
                    shortcut("R", "refresh"),
                ]);
                hints
            }
        }
    }

    pub(in crate::app) fn draw_help(&self, frame: &mut Frame, render: &mut RenderState) {
        let area = centered_size(
            frame.area(),
            76,
            frame.area().height.saturating_sub(4).max(3),
        );
        let block = Block::default()
            .title(format!(" Help · {} ", self.view.title()))
            .title_bottom(" Esc close · j/k scroll ")
            .borders(Borders::ALL)
            .border_style(panel_border(true));
        let inner = block.inner(area);
        let mut rows = Vec::new();
        let mut section = |title: &str, shortcuts: &[Shortcut]| {
            rows.push(Line::styled(
                title.to_owned(),
                style::accent().add_modifier(Modifier::BOLD),
            ));
            for hint in shortcuts {
                let text = format!("{:<18} {}", hint.keys, hint.label);
                let mut row = String::new();
                let mut width = 0;
                for ch in text.chars() {
                    let columns = ch.width().unwrap_or(0);
                    if width + columns > inner.width.max(1) as usize && !row.is_empty() {
                        rows.push(Line::raw(std::mem::take(&mut row)));
                        width = 0;
                    }
                    row.push(ch);
                    width += columns;
                }
                rows.push(Line::raw(row));
            }
            rows.push(Line::raw(""));
        };
        section("Current view", &self.view_shortcuts());
        section("Navigation", GLOBAL);
        section("Comments · source and diffs", NOTES);
        let maximum =
            u16::try_from(rows.len().saturating_sub(usize::from(inner.height))).unwrap_or(u16::MAX);
        render.metrics.pager_max_scroll = maximum;
        render.metrics.pager_page_height = inner.height.max(1);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(rows).scroll((self.chrome.help_scroll.min(maximum), 0)),
            inner,
        );
    }
}

use crate::app::widgets::panel_border;
use crate::app::{
    App, RenderState, View, history::HistoryFocus, input::Modal, review, status::Focus,
    widgets::centered_size,
};
use ratatui::{
    Frame,
    style::{Color, Modifier, Style},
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
    shortcut("1 / 2 / 3", "Status / History / Files"),
    shortcut("Tab / Shift-Tab", "Change pane focus"),
    shortcut("j/k / arrows", "Move selection"),
    shortcut("PgUp / PgDn", "Move one page"),
    shortcut("gg / G", "First / last item"),
    shortcut("O", "Toggle operation output"),
    shortcut("?", "Help"),
    shortcut("q", "Quit"),
];
const NOTES: &[Shortcut] = &[
    shortcut("n", "Comment on line or selected range"),
    shortcut("N", "Comment on whole diff hunk"),
    shortcut("C", "Comment on file"),
    shortcut("v", "Start or end a line range"),
    shortcut("map / mip", "Select around / inside a paragraph"),
    shortcut("[p / ]p", "Previous / next paragraph start"),
    shortcut("x", "Select line, then extend downward"),
    shortcut("; / Esc", "Clear code selection"),
    shortcut("gg / ge", "First / last preview line"),
    shortcut("e / E", "Edit comment / use external editor"),
    shortcut("dd", "Delete comment"),
    shortcut("[n / ]n", "Previous / next comment"),
    shortcut("[c / ]c", "Previous / next diff hunk"),
    shortcut("u / Ctrl-r", "Undo / redo review changes"),
    shortcut("y", "Copy review Markdown"),
    shortcut("Enter", "Save comment while editing"),
    shortcut("Shift-Enter", "Insert newline while editing"),
    shortcut("Ctrl-s", "Save comment while editing"),
    shortcut("Esc", "Close comment editor"),
];

impl App {
    /// The keys of the modal layer that takes them, else of the focused view.
    pub(super) fn context_shortcuts(&self) -> Vec<Shortcut> {
        match self.modal() {
            Some(Modal::Confirmation | Modal::QuitConfirmation) => {
                return vec![shortcut("y/Enter", "Confirm"), shortcut("n/Esc", "Cancel")];
            }
            Some(Modal::NoteEditor)
                if self
                    .notes
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.discard_confirmation) =>
            {
                return vec![shortcut("y/Enter", "Confirm"), shortcut("n/Esc", "Cancel")];
            }
            Some(Modal::NoteChooser | Modal::HistoryActions) => {
                return vec![
                    shortcut("Enter", "Choose"),
                    shortcut("j/k", "Select"),
                    shortcut("Esc", "Cancel"),
                ];
            }
            Some(Modal::HistoryInput) => {
                return vec![shortcut("Enter", "Apply"), shortcut("Esc", "Cancel")];
            }
            Some(Modal::Help) => {
                return vec![
                    shortcut("j/k", "Scroll"),
                    shortcut("PgUp/PgDn", "Page"),
                    shortcut("Esc", "Close help"),
                ];
            }
            Some(Modal::NoteEditor) => {
                return vec![
                    shortcut("←/→/↑/↓", "Move cursor"),
                    shortcut("Home/End", "Line boundaries"),
                ];
            }
            Some(Modal::CommitEditor) if self.operations.running() => {
                return vec![
                    shortcut("Esc", "Browse while running"),
                    shortcut("1/2/3", "Switch view"),
                ];
            }
            Some(Modal::CommitEditor) => {
                return vec![
                    shortcut("Ctrl-s", "Commit"),
                    shortcut("Ctrl-a", "Amend"),
                    shortcut("Esc", "Cancel"),
                ];
            }
            None => {}
        }
        if let Some(prefix) = self.notes.preview_prefix {
            return match prefix {
                review::Prefix::Match => vec![
                    shortcut("a", "Around"),
                    shortcut("i", "Inside"),
                    shortcut("Esc", "Cancel selection command"),
                ],
                review::Prefix::Around | review::Prefix::Inside => vec![
                    shortcut("p", "Paragraph"),
                    shortcut("Esc", "Cancel selection command"),
                ],
                review::Prefix::Goto => vec![
                    shortcut("g", "First line"),
                    shortcut("e", "Last line"),
                    shortcut("Esc", "Cancel"),
                ],
            };
        }
        if self.notes.pending_navigation.is_some() && self.preview_focused() {
            return vec![
                shortcut("p", "Paragraph"),
                shortcut("n", "Comment"),
                shortcut("c", "Hunk"),
                shortcut("Esc", "Cancel"),
            ];
        }
        if self.preview_selection().is_some() {
            return vec![
                shortcut("n", "Comment on selection"),
                shortcut("x", "Extend line"),
                shortcut("j/k", "Extend range"),
                shortcut(";/Esc", "Clear"),
            ];
        }
        self.view_shortcuts()
    }

    fn view_shortcuts(&self) -> Vec<Shortcut> {
        match self.view {
            View::Status if self.status.focus == Focus::Diff => vec![
                shortcut("n", "Comment"),
                shortcut(
                    "Enter",
                    if self.diff.staged {
                        "Unstage line/hunk"
                    } else {
                        "Stage line/hunk"
                    },
                ),
                shortcut("v", "Range"),
                shortcut("map", "Paragraph"),
                shortcut("N", "Hunk note"),
                shortcut(
                    "l",
                    if self.diff.fullscreen {
                        "Scroll right"
                    } else {
                        "Fullscreen"
                    },
                ),
                shortcut("o", "Open file"),
                shortcut("y", "Copy review"),
                shortcut("Esc", "Files"),
            ],
            View::Status => {
                let mut hints = vec![
                    shortcut(
                        "Enter",
                        if self.status.focus == Focus::Staged {
                            "Unstage"
                        } else {
                            "Stage"
                        },
                    ),
                    shortcut("l", "Open diff"),
                ];
                if matches!(
                    self.operations.revert,
                    crate::repository::RevertStatus::Owned(_)
                ) {
                    hints.extend([
                        shortcut("c", "Continue revert"),
                        shortcut("A", "Abort revert"),
                    ]);
                    return hints;
                }
                if self.status.focus == Focus::Staged {
                    hints.push(shortcut("c", "Commit"));
                }
                hints.extend([
                    shortcut(
                        "a",
                        if self.status.focus == Focus::Staged {
                            "Unstage all"
                        } else {
                            "Stage all"
                        },
                    ),
                    shortcut("r", "Discard"),
                    shortcut("w", "Switch list"),
                    shortcut("f/p", "Fetch/push"),
                    shortcut("R", "Refresh"),
                    shortcut("</>", "Resize lists"),
                ]);
                hints
            }
            View::History if self.history.branches_open => vec![
                shortcut("Enter", "Checkout"),
                shortcut("c", "Create"),
                shortcut("r", "Rename"),
                shortcut("d", "Delete"),
                shortcut("/", "Search"),
                shortcut("n/N", "Search match"),
                shortcut("Esc", "History"),
            ],
            View::History if self.history.detail => {
                let mut hints = vec![
                    shortcut("Tab", "Change pane"),
                    shortcut("j/k", "Move/scroll"),
                    shortcut("Esc", "Back"),
                ];
                if self.history.focus == HistoryFocus::Diff {
                    hints.extend([
                        shortcut("n", "Comment"),
                        shortcut("map", "Paragraph"),
                        shortcut("l", "Fullscreen"),
                        shortcut("y", "Copy review"),
                        shortcut("o", "Open file"),
                    ]);
                } else if self.history.focus == HistoryFocus::Files {
                    hints.push(shortcut("Enter/l", "Open diff"));
                }
                hints.push(shortcut("r", "Reword"));
                hints
            }
            View::History => vec![
                shortcut("Enter", "Details"),
                shortcut("/", "Search"),
                shortcut("n/N", "Search match"),
                shortcut("b", "Branches"),
                shortcut("a", "Actions"),
                shortcut("r", "Reword"),
            ],
            View::Files => {
                let mut hints = vec![shortcut("Tab", "Change pane")];
                match self.files.request.mode {
                    crate::repository::files::Mode::Source => hints.extend([
                        shortcut("n", "Comment"),
                        shortcut("map", "Paragraph"),
                        shortcut("C", "File note"),
                        shortcut("b", "Blame"),
                        shortcut("H", "File history"),
                    ]),
                    crate::repository::files::Mode::History => {
                        if self.files.source_focus {
                            hints.push(shortcut("n", "Comment"));
                            hints.push(shortcut("map", "Paragraph"));
                            hints.push(shortcut("N", "Hunk note"));
                        } else {
                            hints.push(shortcut("Enter", "Open diff"));
                        }
                        hints.push(shortcut("s", "Source"));
                    }
                    crate::repository::files::Mode::Blame => {
                        hints.extend([shortcut("s", "Source"), shortcut("H", "File history")]);
                    }
                }
                hints.extend([
                    shortcut("y", "Copy review"),
                    shortcut("R", "Refresh"),
                    shortcut("Esc", "Back"),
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
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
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
        section("Review notes · source and diffs", NOTES);
        section(
            "Operation output · outside source/diff focus",
            &[
                shortcut("[ / ]", "Scroll output"),
                shortcut("O", "Close output drawer"),
            ],
        );
        let maximum =
            u16::try_from(rows.len().saturating_sub(usize::from(inner.height))).unwrap_or(u16::MAX);
        render.metrics.help_max_scroll = maximum;
        render.metrics.help_page_height = inner.height.max(1);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(rows).scroll((self.chrome.help_scroll.min(maximum), 0)),
            inner,
        );
    }
}

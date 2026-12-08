use crate::app::{
    App, View,
    history::{HistoryFocus, HistoryPrompt},
    overlay::{Foreground, Menu, MenuPurpose, Prompt, PromptPurpose},
    status::Focus,
    tickets::{Lane, Load, TicketPick, TicketPrompt},
    ui::{RenderState, style::Palette, widgets},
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
    shortcut("1 / 2 / 3 / 4", "status / history / files / tickets"),
    shortcut("tab / shift-tab", "change pane focus"),
    shortcut("j/k / arrows", "move selection"),
    shortcut("pgup / pgdn", "move one page"),
    shortcut("gg / G", "first / last item"),
    shortcut("O", "operation log"),
    shortcut("?", "all keys"),
    shortcut("q", "quit"),
];
const TEXT: &[Shortcut] = &[
    shortcut("←/→ home/end", "move the cursor"),
    shortcut("backspace/delete", "delete before / after the cursor"),
    shortcut(
        "ctrl-w",
        "delete the word before the cursor; also alt-backspace",
    ),
    shortcut("ctrl-u", "delete to the start of the line"),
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
        let menu = |choose| {
            vec![
                shortcut("enter / 1-9", choose),
                shortcut("j/k", "select"),
                shortcut("esc", "cancel"),
            ]
        };
        match &self.foreground {
            Foreground::Pager(_) => {
                return vec![
                    shortcut("j/k", "scroll"),
                    shortcut("pgup/pgdn", "page"),
                    shortcut("esc", "close"),
                ];
            }
            Foreground::Confirm(_) => return confirm(),
            Foreground::NoteEditor(editor) if editor.discard_confirmation => return confirm(),
            Foreground::NoteEditor(_) => {
                return vec![
                    shortcut("enter", "save"),
                    shortcut("shift-enter", "newline"),
                    shortcut("esc", "cancel"),
                ];
            }
            Foreground::Menu(Menu { purpose, .. }) => {
                return menu(match purpose {
                    MenuPurpose::TicketState { .. } => "set state",
                    MenuPurpose::HistoryActions | MenuPurpose::Notes { .. } => "choose",
                });
            }
            Foreground::Picker(picker) => {
                return vec![
                    shortcut(
                        "enter",
                        match picker.purpose {
                            TicketPick::Assignee { .. } => "assign",
                            TicketPick::Milestone { .. } => "set milestone",
                        },
                    ),
                    shortcut("↑/↓", "select"),
                    shortcut("esc", "cancel"),
                ];
            }
            Foreground::FileFinder(_) => {
                return vec![
                    shortcut("enter", "open file"),
                    shortcut("↑/↓", "select"),
                    shortcut("esc", "cancel"),
                ];
            }
            Foreground::Prompt(Prompt { purpose, .. }) => {
                let submit = match purpose {
                    PromptPurpose::History(HistoryPrompt::CreateBranch { .. }) => "create",
                    PromptPurpose::History(HistoryPrompt::RenameBranch { .. }) => "rename",
                    PromptPurpose::History(HistoryPrompt::Search | HistoryPrompt::BranchSearch)
                    | PromptPurpose::Tickets(TicketPrompt::Filter) => "apply",
                    PromptPurpose::Tickets(TicketPrompt::Comment { .. }) => "add comment",
                    PromptPurpose::Tickets(TicketPrompt::Priority { .. }) => "set priority",
                    PromptPurpose::Tickets(TicketPrompt::Tags { .. }) => "save tags",
                    PromptPurpose::Tickets(TicketPrompt::StartWork { .. }) => "create branch",
                    PromptPurpose::Tickets(TicketPrompt::New) => {
                        return vec![
                            shortcut("enter", "create"),
                            shortcut("ctrl-e", "create and edit"),
                            shortcut("esc", "cancel"),
                        ];
                    }
                };
                return vec![shortcut("enter", submit), shortcut("esc", "cancel")];
            }
            Foreground::None if self.operations.running() && self.commit_editor().is_some() => {
                return vec![
                    shortcut("esc", "browse while running"),
                    shortcut("1/2/3/4", "switch view"),
                ];
            }
            Foreground::None if self.commit_editor().is_some() => {
                return vec![
                    shortcut("ctrl-s", "commit"),
                    shortcut("ctrl-a", "amend"),
                    shortcut("esc", "cancel"),
                ];
            }
            Foreground::None => {}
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
            View::History if self.history.branch_review.open => {
                let review = &self.history.branch_review;
                let mut hints = if review.diff_focus {
                    vec![
                        shortcut("tab/esc", "files"),
                        shortcut("j/k", "move"),
                        shortcut("h/l", "scroll sideways"),
                    ]
                } else {
                    vec![
                        shortcut("enter/l", "open diff"),
                        shortcut("esc", "branches"),
                    ]
                };
                if let Some((_, file)) = review.tree.selected_file()
                    && review.bounds.is_some()
                {
                    let label = if review.is_viewed(file) {
                        "unmark viewed"
                    } else {
                        "mark viewed"
                    };
                    hints.push(shortcut("v", label));
                }
                hints.push(shortcut("R", "refresh"));
                hints
            }
            View::History if self.history.branches.open => vec![
                shortcut("enter", "checkout"),
                shortcut("=", "compare HEAD"),
                shortcut("c", "create"),
                shortcut("r", "rename"),
                shortcut("d", "delete"),
                shortcut("/", "search"),
                shortcut("esc", "history"),
                shortcut("n/N", "search match"),
            ],
            View::History if self.history.detail.source_open() => vec![
                shortcut("esc", "back to diff"),
                shortcut("j/k", "move"),
                shortcut("h/l", "scroll sideways"),
                shortcut("pgup/pgdn", "page"),
                shortcut("gg/G", "first/last line"),
            ],
            View::History if self.history.detail.open => {
                let mut hints = vec![shortcut("tab", "change pane")];
                if self.history.detail.focus == HistoryFocus::Diff {
                    hints.extend([
                        shortcut("n", "comment"),
                        shortcut("s", "source at commit"),
                        shortcut("l", "fullscreen"),
                        shortcut("o", "open file"),
                        shortcut("y", "copy comments"),
                    ]);
                } else if self.history.detail.focus == HistoryFocus::Files {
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
                    crate::repository::files::Mode::Source => {
                        if !self.files.source_focus {
                            hints.push(shortcut("/", "find file"));
                        }
                        hints.extend([
                            shortcut("n", "comment"),
                            shortcut("C", "file comment"),
                            shortcut("H", "file history"),
                        ]);
                    }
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
            View::Tickets => self.ticket_shortcuts(),
        }
    }

    fn ticket_shortcuts(&self) -> Vec<Shortcut> {
        let refresh = shortcut("R", "refresh tickets");
        if matches!(self.tickets.load, Load::Uninitialized) {
            return vec![shortcut("I", "init TicGit"), refresh];
        }
        if !matches!(self.tickets.load, Load::Ready) {
            return vec![refresh];
        }
        let writable = self.tickets.writable();
        let actions = [
            shortcut("s", "set state"),
            shortcut("w", "start work"),
            shortcut("c", "comment"),
            shortcut("e", "edit"),
            shortcut("A", "assign to me"),
            shortcut("a", "assign"),
            shortcut("p", "priority"),
            shortcut("t", "tags"),
            shortcut("m", "milestone"),
        ];
        if self.tickets.detail_scroll.is_some() {
            let mut hints = vec![shortcut("esc/enter", "back")];
            if writable {
                hints.extend(actions);
            }
            hints.extend([shortcut("j/k", "scroll"), refresh]);
            return hints;
        }
        let backlog = self.tickets.lane() == Lane::Backlog;
        let mut hints = vec![shortcut("enter", "details")];
        if !writable {
            hints.push(shortcut("I", "init local store"));
        }
        if writable {
            hints.push(if backlog {
                shortcut("L", "promote to Todo")
            } else {
                shortcut("H/L", "move card")
            });
            hints.push(shortcut("n", "new ticket"));
            hints.extend(actions);
        }
        hints.extend([
            shortcut("b", if backlog { "board" } else { "backlog" }),
            shortcut("/", "filter"),
        ]);
        if !backlog {
            hints.push(shortcut("h/l", "switch lanes"));
        }
        hints.extend([shortcut("j/k", "select"), refresh]);
        hints
    }

    /// Every key of the current view, then the keys that work everywhere and in comments, in the
    /// full-screen pager.
    pub(in crate::app) fn draw_help(
        &self,
        frame: &mut Frame,
        render: &mut RenderState,
        scroll: u16,
        palette: &Palette,
    ) {
        let area = frame.area();
        let width = usize::from(area.width);
        let accent = palette.accent();
        let mut rows = vec![Line::raw("")];
        let mut section = |title: &str, shortcuts: &[Shortcut]| {
            rows.push(Line::styled(
                format!("  {title}"),
                Style::default().add_modifier(Modifier::BOLD),
            ));
            for hint in shortcuts {
                let keys = format!("    {:<18} ", hint.keys);
                let indent = keys.width();
                let label_width = width.saturating_sub(indent);
                for (index, label) in widgets::wrap(hint.label, label_width)
                    .into_iter()
                    .enumerate()
                {
                    rows.push(Line::from(vec![
                        if index == 0 {
                            Span::styled(keys.clone(), accent)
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
        section("Text fields", TEXT);
        render.measurements.help = Some(super::draw_pager(
            frame, area, "keys", rows, scroll, palette,
        ));
    }
}

use super::{
    App, Block, Borders, Clear, Color, Focus, Frame, HistoryFocus, HistoryInputKind, KeyCode,
    KeyEvent, Line, Modifier, Paragraph, Rect, Span, Style, UnicodeWidthChar, UnicodeWidthStr,
    View, centered_size, review,
};

#[derive(Clone, Copy)]
struct Shortcut {
    keys: &'static str,
    label: &'static str,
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

pub(super) fn panel_border(focused: bool) -> Style {
    Style::default().fg(if focused {
        Color::Cyan
    } else {
        Color::DarkGray
    })
}

pub(super) fn selection_style(active: bool) -> Style {
    if active {
        Style::default().fg(Color::White).bg(Color::Rgb(45, 58, 72))
    } else {
        Style::default()
    }
}

pub(super) fn fit(text: &str, width: usize) -> String {
    let clean: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if UnicodeWidthStr::width(clean.as_str()) <= width {
        return clean;
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for ch in clean.chars() {
        let columns = ch.width().unwrap_or(0);
        if used + columns > width - 1 {
            break;
        }
        used += columns;
        result.push(ch);
    }
    result.push('…');
    result
}

impl App {
    pub(super) fn handle_paste(&mut self, text: &str) -> bool {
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

    fn context_shortcuts(&self) -> Vec<Shortcut> {
        if self.confirmation.is_some()
            || self.discard_confirmation
            || self
                .note_editor
                .as_ref()
                .is_some_and(|editor| editor.discard_confirmation)
        {
            return vec![shortcut("y/Enter", "Confirm"), shortcut("n/Esc", "Cancel")];
        }
        if self.note_chooser.is_some() || self.history.actions.is_some() {
            return vec![
                shortcut("Enter", "Choose"),
                shortcut("j/k", "Select"),
                shortcut("Esc", "Cancel"),
            ];
        }
        if self.history.input.is_some() {
            return vec![shortcut("Enter", "Apply"), shortcut("Esc", "Cancel")];
        }
        if self.help_open {
            return vec![
                shortcut("j/k", "Scroll"),
                shortcut("PgUp/PgDn", "Page"),
                shortcut("Esc", "Close help"),
            ];
        }
        if self.note_editor.is_some() {
            return vec![
                shortcut("←/→/↑/↓", "Move cursor"),
                shortcut("Home/End", "Line boundaries"),
            ];
        }
        if self.editor.is_some() && !self.commit_editor_hidden {
            if self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.active)
            {
                return vec![
                    shortcut("Esc", "Browse while running"),
                    shortcut("1/2/3", "Switch view"),
                ];
            }
            #[cfg(feature = "grit-read")]
            if self.editor.as_ref().is_some_and(|editor| {
                matches!(
                    editor.kind,
                    crate::repository::CommitKind::PreparedRevert { .. }
                )
            }) {
                return vec![
                    shortcut("Ctrl-s", "Commit revert"),
                    shortcut("Esc", "Back to Status"),
                ];
            }
            return vec![
                shortcut("Ctrl-s", "Commit"),
                shortcut("Ctrl-a", "Amend"),
                shortcut("Esc", "Cancel"),
            ];
        }
        if let Some(prefix) = self.preview_prefix {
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
        if self.pending_note_navigation.is_some() && self.preview_focused() {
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
                    if self.diff_staged {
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
                    if self.diff_fullscreen {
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
                #[cfg(feature = "grit-read")]
                if matches!(self.grit_revert, crate::repository::RevertStatus::Owned(_)) {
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
                    shortcut("r", "Revert"),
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
                    crate::files::Mode::Source => hints.extend([
                        shortcut("n", "Comment"),
                        shortcut("map", "Paragraph"),
                        shortcut("C", "File note"),
                        shortcut("b", "Blame"),
                        shortcut("H", "File history"),
                    ]),
                    crate::files::Mode::History => {
                        if self.files.source_focus {
                            hints.push(shortcut("n", "Comment"));
                            hints.push(shortcut("map", "Paragraph"));
                            hints.push(shortcut("N", "Hunk note"));
                        } else {
                            hints.push(shortcut("Enter", "Open diff"));
                        }
                        hints.push(shortcut("s", "Source"));
                    }
                    crate::files::Mode::Blame => {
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
            View::Worktrees => Vec::new(),
        }
    }

    pub(super) fn draw_tabs(&self, frame: &mut Frame, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        for (index, view) in View::ALL.iter().enumerate() {
            if index != 0 {
                spans.push(Span::styled("  |  ", panel_border(false)));
            }
            let style = if *view == self.view {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(Color::Gray)
            };
            spans.push(Span::styled(
                format!("{} [{}]", view.title(), view.number()),
                style,
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).block(
                Block::default()
                    .borders(Borders::BOTTOM)
                    .border_style(panel_border(false)),
            ),
            area,
        );
    }

    pub(super) fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let width = area.width as usize;
        let help_available = !self.help_open
            && (self.editor.is_none() || self.commit_editor_hidden)
            && self.note_editor.is_none()
            && self.confirmation.is_none()
            && !self.discard_confirmation
            && self.note_chooser.is_none()
            && self.history.input.is_none()
            && self.history.actions.is_none();
        let help_width = if help_available { 9 } else { 0 };
        let mut indicators = Vec::new();
        if self.note_editor.is_some() {
            indicators.push("COMMENT".to_owned());
        } else if let Some((start, end)) = self.preview_selection() {
            let count = end - start + 1;
            indicators.push(format!(
                "SELECT · {count} {}",
                if count == 1 { "line" } else { "lines" }
            ));
        }
        if let Some(operation) = &self.operation
            && operation.active
        {
            let spinner = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
            indicators.push(format!(
                "{} {} {}s",
                spinner[(self
                    .now
                    .saturating_duration_since(operation.started)
                    .as_millis()
                    / 100) as usize
                    % spinner.len()],
                operation.kind.label(),
                self.now
                    .saturating_duration_since(operation.started)
                    .as_secs()
            ));
        }
        #[cfg(feature = "grit-read")]
        if self.grit_revert == crate::repository::RevertStatus::Unmanaged
            && self
                .message
                .as_deref()
                .is_some_and(|text| text != crate::repository::UNMANAGED_REVERT)
        {
            indicators.push("Revert: finish outside GritUI".to_owned());
        }
        if !self.review.draft.notes.is_empty() || self.review.dirty() {
            indicators.push(format!(
                "Notes {}{}",
                self.review.draft.notes.len(),
                if self.review.dirty() { "*" } else { "" }
            ));
        }
        let status = fit(&indicators.join("  "), width.saturating_sub(10));
        let status_width = UnicodeWidthStr::width(status.as_str());
        let available = width.saturating_sub(status_width + if status.is_empty() { 0 } else { 2 });
        let mut spans = Vec::new();
        let mut used = 0;
        let message = self.message.as_deref();
        #[cfg(feature = "grit-read")]
        let message = message.or_else(|| {
            (self.grit_revert == crate::repository::RevertStatus::Unmanaged)
                .then_some(crate::repository::UNMANAGED_REVERT)
        });
        if let Some(message) = message {
            let message = fit(message, available.saturating_sub(help_width));
            used = UnicodeWidthStr::width(message.as_str());
            spans.push(Span::styled(message, Style::default().fg(Color::Yellow)));
        } else {
            for hint in self.context_shortcuts() {
                let label = format!("{} {}", hint.keys, hint.label);
                let size = UnicodeWidthStr::width(label.as_str());
                let gap = if used == 0 { 0 } else { 2 };
                if used + gap + size + help_width > available {
                    continue;
                }
                if gap > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(
                    hint.keys,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    format!(" {}", hint.label),
                    Style::default().fg(Color::Gray),
                ));
                used += gap + size;
            }
        }
        if help_available && available >= used + 8 {
            spans.push(Span::styled("  ? Help", Style::default().fg(Color::Gray)));
            used += 8;
        }
        if !status.is_empty() {
            spans.push(Span::raw(
                " ".repeat(width.saturating_sub(used + status_width)),
            ));
            spans.push(Span::styled(status, Style::default().fg(Color::Cyan)));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    pub(super) fn handle_help_key(&mut self, key: KeyEvent) -> bool {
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

    pub(super) fn draw_help(&self, frame: &mut Frame, render: &mut super::RenderState) {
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
            Paragraph::new(rows).scroll((self.help_scroll.min(maximum), 0)),
            inner,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::TestApp;
    use super::super::{
        CommitEditor, CommitKind, Completion, ConfirmAction, Confirmation, DiffKey, Duration,
        Event, FileDiff, HistoryAction, Instant, KeyModifiers, OperationKind, OperationState, Path,
    };
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn chrome_hides_unfinished_view_and_path_at_supported_sizes() {
        let (_temp, app) = super::super::tests::history_app(0);
        for (width, height) in [(80, 24), (120, 32), (160, 48), (5, 3), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| app.draw(frame, &mut super::super::RenderState::default()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect();
            assert!(!text.contains("Worktrees"));
            assert!(!text.contains(&app.root.display().to_string()));
            if width >= 80 {
                assert!(text.contains("Status [1]"));
                assert!(text.contains("? Help"));
            }
        }
    }

    #[test]
    fn help_is_modal_and_legacy_view_falls_back_to_status() {
        let (temp, mut app) = super::super::tests::history_app(0);
        assert_eq!(
            TestApp::new(temp.path().to_owned(), View::Worktrees, 30, None, None).view,
            View::Status
        );
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('4'),
            KeyModifiers::NONE,
        )));
        assert_eq!(app.view, View::Status);
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('?'),
            KeyModifiers::NONE,
        )));
        assert!(app.help_open);
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('2'),
            KeyModifiers::NONE,
        )));
        assert_eq!(app.view, View::Status);
        app.handle(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(!app.help_open);
        assert!(!app.quit);
    }

    #[test]
    fn pasted_commands_are_never_executed_and_messages_remain_multiline() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        app.handle(Event::Paste("q\n2\nf".into()));
        assert!(!app.quit);
        assert_eq!(app.view, View::Status);
        app.busy = false;
        app.editor = Some(CommitEditor {
            kind: CommitKind::Normal,
            message: String::new(),
        });
        app.handle(Event::Paste("subject\r\n\r\nbody\u{1b}".into()));
        assert_eq!(app.editor.as_ref().unwrap().message, "subject\n\nbody");
        assert!(!app.busy);
    }

    #[test]
    fn truncation_respects_display_width_and_sanitizes_controls() {
        assert_eq!(fit("a界xyz", 4), "a界…");
        assert_eq!(fit("a\nb", 3), "a b");
        assert_eq!(fit("hello", 0), "");
    }

    #[test]
    fn running_commit_allows_browsing_and_restores_failed_message() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        app.editor = Some(CommitEditor {
            kind: CommitKind::Normal,
            message: "keep this message".into(),
        });
        app.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('2'),
            KeyModifiers::NONE,
        )));
        assert_eq!(app.view, View::History);
        assert!(app.commit_editor_hidden);
        app.handle(Event::Paste("must not edit a running commit".into()));
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('q'),
            KeyModifiers::NONE,
        )));
        assert!(!app.quit);
        assert_eq!(app.editor.as_ref().unwrap().message, "keep this message");
        app.complete(Completion::OperationFinished {
            kind: OperationKind::Commit,
            result: Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("hook rejected commit"),
            )),
        });
        assert!(!app.commit_editor_hidden);
        assert_eq!(app.editor.as_ref().unwrap().message, "keep this message");
        app.operation.as_mut().unwrap().active = true;
        app.commit_editor_hidden = true;
        app.complete(Completion::OperationFinished {
            kind: OperationKind::Commit,
            result: Ok(()),
        });
        assert!(app.editor.is_none());
        assert!(!app.commit_editor_hidden);
    }

    #[test]
    fn failed_amend_preparation_releases_operation_and_preserves_draft() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        while app.busy {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            app.complete(completion);
        }
        app.editor = Some(CommitEditor {
            kind: CommitKind::Normal,
            message: "initial commit draft".into(),
        });
        assert!(app.prepare_commit(true));
        app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        app.complete(Completion::RefreshFailed {
            generation: app.generation,
            error: rootcause::Report::new(crate::repository::RepositoryError::Operation(
                "background refresh failed",
            )),
        });
        assert!(app.operation.as_ref().unwrap().active);
        while app.operation.as_ref().unwrap().active {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            app.complete(completion);
        }
        assert!(!app.busy);
        assert!(!app.commit_editor_hidden);
        assert_eq!(app.editor.as_ref().unwrap().message, "initial commit draft");
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .contains("opening commit editor failed")
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.quit);
    }

    #[test]
    fn running_commit_blocks_revert_and_modal_paste_cannot_change_failed_message() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        app.editor = Some(CommitEditor {
            kind: CommitKind::Normal,
            message: "preserved message".into(),
        });
        app.commit_editor_hidden = true;
        app.operation = Some(OperationState {
            kind: OperationKind::Commit,
            started: Instant::now(),
            output: Vec::new(),
            drawer_open: false,
            scroll: 0,
            active: true,
            ansi_escape: false,
        });
        // A background status completion can clear busy while the operation is active.
        app.busy = false;
        app.confirmation = Some(Confirmation {
            title: "Revert commit",
            prompt: "Revert?".into(),
            #[cfg(not(feature = "grit-read"))]
            action: ConfirmAction::PrepareRevert("unreachable".into()),
            #[cfg(feature = "grit-read")]
            action: ConfirmAction::ApproveRevert(0),
        });
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.confirmation.is_some());
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .contains("Wait for the current operation")
        );
        app.confirmation = None;
        app.history.actions = Some((vec![HistoryAction::Revert], 0));
        app.complete(Completion::OperationFinished {
            kind: OperationKind::Commit,
            result: Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("hook rejected commit"),
            )),
        });
        while app.busy {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            app.complete(completion);
        }
        assert!(!app.handle_paste("unexpected paste"));
        assert_eq!(app.editor.as_ref().unwrap().message, "preserved message");
    }

    #[test]
    fn help_scroll_recovers_after_resize_and_editor_hints_match_bindings() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        app.help_open = true;
        app.help_scroll = 50;
        app.metrics.help_max_scroll = 5;
        app.handle_help_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.help_scroll, 4);
        app.help_open = false;
        app.editor = Some(CommitEditor {
            kind: CommitKind::Normal,
            message: String::new(),
        });
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|frame| app.draw_footer(frame, frame.area()))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        assert!(text.contains("Ctrl-s Commit"));
        assert!(!text.contains("? Help"));
    }

    #[test]
    fn status_file_switch_clears_old_diff_before_completion() {
        let (_temp, mut app) = super::super::tests::history_app(0);
        app.status
            .unstaged_tree
            .update(&[Path::new("old"), Path::new("new")])
            .unwrap();
        app.status.unstaged_tree.select_file(Path::new("new"));
        app.diff_key = Some(DiffKey {
            path: "old".into(),
            staged: false,
        });
        app.diff = Some(FileDiff::default());
        app.request_selected_diff();
        assert!(app.diff.is_none());
        assert_eq!(app.diff_key.as_ref().unwrap().path, "new");
    }

    #[test]
    fn enter_in_status_diff_stages_the_selected_hunk() {
        let temp = tempfile::tempdir().unwrap();
        let repository = git2::Repository::init(temp.path()).unwrap();
        let file = temp.path().join("file.txt");
        std::fs::write(&file, "before\n").unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("file.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repository.find_tree(tree_id).unwrap();
        let signature = git2::Signature::now("Test", "test@example.com").unwrap();
        repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .unwrap();
        std::fs::write(&file, "after\n").unwrap();
        let mut app = TestApp::new(temp.path().to_owned(), View::Status, 30, None, None);
        while app.diff.is_none() {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            app.complete(completion);
        }
        assert!(app.enter_diff(false));
        app.diff_selected = 0;
        assert!(app.handle(Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE
        ))));
        loop {
            let completion = app
                .runtime
                .repository
                .completions
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            if let Completion::Mutation { result, .. } = &completion {
                assert!(result.is_ok(), "{result:?}");
                break;
            }
            app.complete(completion);
        }
        index.read(true).unwrap();
        let staged = index.get_path(Path::new("file.txt"), 0).unwrap();
        assert_eq!(
            repository.find_blob(staged.id).unwrap().content(),
            b"after\n"
        );
    }
}

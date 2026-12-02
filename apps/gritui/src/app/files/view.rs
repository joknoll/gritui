use crate::app::{
    App, Block, Borders, Color, Constraint, DiffProjection, Frame, Layout, Line, Paragraph, Rect,
    Span, Style, StyledSpan, Target, UnicodeWidthChar, chrome, note_editor_cursor_row,
    note_editor_lines, note_lines, notes, path_label, source_line, syntax_style, viewport_start,
};
use crate::{
    files::{Content, Mode},
    path_tree::RowKind,
    repository::status_path_label,
};

impl App {
    fn draw_file_history(&self, frame: &mut Frame, list_area: Rect, diff_area: Rect) {
        let height = list_area.height.saturating_sub(2) as usize;
        let entries = match &self.files.content {
            Content::History(entries) => entries.as_slice(),
            _ => &[],
        };
        let start = viewport_start(self.files.history_selected, entries.len(), height);
        let mut rows = entries
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, entry)| {
                Line::from(vec![
                    Span::styled(&entry.id[..8], Style::default().fg(Color::Magenta)),
                    Span::styled(
                        format!(" {}  ", entry.subject),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(&entry.author, Style::default().fg(Color::Green)),
                ])
                .style(chrome::selection_style(
                    index == self.files.history_selected && !self.files.source_focus,
                ))
            })
            .collect::<Vec<_>>();
        if let Content::Unavailable(error) = &self.files.content {
            rows.push(Line::raw(error));
        } else if entries.is_empty() {
            rows.push(Line::raw("No commits for this path"));
        }
        let border = chrome::panel_border;
        frame.render_widget(
            Paragraph::new(rows).block(
                Block::default()
                    .title("File history")
                    .borders(Borders::ALL)
                    .border_style(border(!self.files.source_focus)),
            ),
            list_area,
        );
        let id = entries
            .get(self.files.history_selected)
            .map_or("", |entry| &entry.id[..8]);
        let path = self
            .files
            .path
            .as_deref()
            .map(status_path_label)
            .unwrap_or_default();
        let title = format!("Diff  {id}  {path}");
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(border(self.files.source_focus));
        let inner = block.inner(diff_area);
        frame.render_widget(block, diff_area);
        let mut rows = Vec::new();
        if let Some(error) = &self.files.history_error {
            rows.push(Line::raw(error));
        } else if let Some(diff) = &self.files.history_diff {
            let path = entries
                .get(self.files.history_selected)
                .map(|entry| format!("{}:{}", entry.id, self.files.path.as_deref().unwrap_or("")))
                .unwrap_or_default();
            rows = self.annotated_diff_rows(DiffProjection {
                diff,
                path: &path,
                syntax: &self.files.history_syntax,
                emphasis: &[],
                selected: self.files.selected,
                horizontal: self.files.horizontal,
                visual: self.files.visual,
                focused: self.files.source_focus,
                width: inner.width as usize,
                height: inner.height as usize,
            });
        } else if !entries.is_empty() {
            rows.push(Line::raw("Loading diff"));
        }
        frame.render_widget(Paragraph::new(rows), inner);
    }

    pub(in crate::app) fn draw_source_view(&self, frame: &mut Frame, area: Rect) {
        let [tree_area, source_area] = Layout::horizontal([
            Constraint::Percentage(self.status_pane_percent),
            Constraint::Min(1),
        ])
        .areas(area);
        if self.files.request.mode == Mode::History {
            self.draw_file_history(frame, tree_area, source_area);
            return;
        }
        let height = tree_area.height.saturating_sub(2) as usize;
        let (index, count) = self.files.tree.selection();
        let width = usize::from(tree_area.width.saturating_sub(2));
        let rows = self
            .files
            .tree
            .rows(viewport_start(index, count, height), height)
            .map(|row| {
                let marker = match row.kind {
                    RowKind::Directory { collapsed: true } => "▸ ",
                    RowKind::Directory { collapsed: false } => "▾ ",
                    RowKind::File(()) => "  ",
                };
                Line::styled(
                    format!(
                        "{}{marker}{}",
                        "  ".repeat(row.depth.min(width / 2)),
                        path_label(row.label)
                    ),
                    chrome::selection_style(row.selected && !self.files.source_focus),
                )
            })
            .collect::<Vec<_>>();
        frame.render_widget(
            Paragraph::new(rows).block(
                Block::default()
                    .title("Tracked files")
                    .borders(Borders::ALL)
                    .border_style(chrome::panel_border(!self.files.source_focus)),
            ),
            tree_area,
        );
        let title = format!(
            "{:?}  {}",
            self.files.request.mode,
            self.files
                .path
                .as_deref()
                .map(status_path_label)
                .unwrap_or_default()
        );
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(chrome::panel_border(self.files.source_focus));
        let inner = block.inner(source_area);
        frame.render_widget(block, source_area);
        let height = inner.height as usize;
        let start = self.files.selected.saturating_sub(height);
        let mut rows = notes::RowProjection::new(height);
        let editing = self.note_editor.is_some();
        if self.files.request.mode == Mode::Source {
            for note in &self.review.draft.notes {
                if matches!(&note.target, Target::Source { path, range: None } if Some(path) == self.files.path.as_ref())
                {
                    if self.active_note == Some(note.id) && !editing {
                        rows.focus_here(0);
                    }
                    if self
                        .note_editor
                        .as_ref()
                        .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(note, inner.width as usize, height));
                    }
                }
            }
        }
        if let Some(editor) = &self.note_editor
            && matches!(editor.target, Target::Source { range: None, .. })
        {
            rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
            rows.extend(note_editor_lines(editor, inner.width as usize, height));
        }
        match &self.files.content {
            Content::Unavailable(message) => {
                rows.push(Line::styled(
                    message.as_str(),
                    Style::default().fg(Color::DarkGray),
                ));
                if let Some(editor) = &self.note_editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
                    rows.extend(note_editor_lines(editor, inner.width as usize, height));
                }
            }
            Content::Source(source) => {
                if source.lines.is_empty()
                    && let Some(editor) = &self.note_editor
                    && matches!(editor.target, Target::Source { range: Some(_), .. })
                {
                    rows.focus_here(note_editor_cursor_row(editor, inner.width as usize, height));
                    rows.extend(note_editor_lines(editor, inner.width as usize, height));
                }
                let end = self.files.selected.saturating_add(height).saturating_add(1);
                for (index, text) in source.lines.iter().enumerate().take(end).skip(start) {
                    if index == self.files.selected && !editing && self.active_note.is_none() {
                        rows.focus_here(0);
                    }
                    let editor_targeted = self.note_editor.as_ref().is_some_and(|editor| matches!(&editor.target,
                        Target::Source { path, range: Some((start, end)) } if Some(path) == self.files.path.as_ref() && index >= (*start as usize).saturating_sub(1) && index < *end as usize));
                    let selected = editor_targeted
                        || !editing
                            && self.files.source_focus
                            && (index == self.files.selected
                                || self.files.visual.is_some_and(|v| {
                                    index >= v.min(self.files.selected)
                                        && index <= v.max(self.files.selected)
                                }));
                    let background = chrome::selection_style(selected).bg.unwrap_or(Color::Reset);
                    let annotated = self.review.draft.notes.iter().any(|note| !note.stale && matches!(&note.target,
                        Target::Source { path, range: Some((start, end)) } if Some(path) == self.files.path.as_ref() && source_line(index) >= *start && source_line(index) <= *end));
                    let selected_range = !editing && selected && self.files.visual.is_some();
                    let marker = if editor_targeted || selected_range {
                        "▌"
                    } else if annotated {
                        "│"
                    } else {
                        " "
                    };
                    let mut spans = vec![Span::styled(
                        format!("{:6}{marker}", index + 1),
                        Style::default()
                            .fg(if editor_targeted || selected_range {
                                Color::Cyan
                            } else if annotated {
                                Color::Yellow
                            } else {
                                Color::DarkGray
                            })
                            .bg(background),
                    )];
                    spans.extend(source_spans(
                        text,
                        self.files
                            .syntax
                            .get(index)
                            .map(Vec::as_slice)
                            .unwrap_or_default(),
                        self.files.horizontal,
                        inner.width.saturating_sub(7) as usize,
                        background,
                    ));
                    rows.push(Line::from(spans));
                    for note in &self.review.draft.notes {
                        if matches!(&note.target, Target::Source { path, range: Some((_, end)) } if Some(path) == self.files.path.as_ref() && (*end as usize == index + 1 || self.active_note == Some(note.id) && index == self.files.selected))
                        {
                            if self.active_note == Some(note.id) && !editing {
                                rows.focus_here(0);
                            }
                            if self
                                .note_editor
                                .as_ref()
                                .is_none_or(|editor| editor.id != Some(note.id))
                            {
                                rows.extend(note_lines(note, inner.width as usize, height));
                            }
                        }
                    }
                    if let Some(editor) = &self.note_editor
                        && matches!(editor.target, Target::Source { range: Some(_), .. })
                        && index == self.files.selected
                    {
                        rows.focus_here(note_editor_cursor_row(
                            editor,
                            inner.width as usize,
                            height,
                        ));
                        rows.extend(note_editor_lines(editor, inner.width as usize, height));
                    }
                }
            }
            Content::Blame(lines) => {
                for (index, line) in lines
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(height.saturating_mul(2).saturating_add(1))
                {
                    if index == self.files.selected {
                        rows.focus_here(0);
                    }
                    let id = line.commit.map_or_else(
                        || "worktree".to_owned(),
                        |commit| commit.to_string()[..8].to_owned(),
                    );
                    let prefix = format!("{id} {} {:6} ", line.author, index + 1);
                    let background = chrome::selection_style(
                        self.files.source_focus && index == self.files.selected,
                    )
                    .bg
                    .unwrap_or(Color::Reset);
                    let mut spans = vec![Span::raw(prefix)];
                    spans.extend(source_spans(
                        &line.text,
                        &[],
                        self.files.horizontal,
                        inner.width.saturating_sub(24) as usize,
                        background,
                    ));
                    rows.push(Line::from(spans));
                }
            }
            Content::History(_) => {}
        }
        let rows = rows.finish();
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

fn source_spans<'a>(
    text: &'a str,
    syntax: &[StyledSpan],
    horizontal: usize,
    width: usize,
    background: Color,
) -> Vec<Span<'a>> {
    let mut column = 0;
    let mut spans = Vec::new();
    for (byte, ch) in text.char_indices() {
        let cells = if ch == '\t' {
            4 - column % 4
        } else {
            ch.width().unwrap_or(0)
        };
        if column >= horizontal.saturating_add(width) {
            break;
        }
        if column >= horizontal && column + cells <= horizontal.saturating_add(width) {
            let style = syntax
                .iter()
                .find(|span| byte >= span.start && byte < span.end)
                .map_or(Style::default().bg(background), |span| {
                    syntax_style(span.style, background)
                });
            if ch == '\t' {
                spans.push(Span::styled(" ".repeat(cells), style));
            } else if !ch.is_control() {
                spans.push(Span::styled(&text[byte..byte + ch.len_utf8()], style));
            }
        }
        column += cells;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::TestApp;
    use crate::app::{
        DiffKey, DiffLineType, FileDiff, KeyCode, KeyEvent, KeyModifiers, View, review,
    };
    use crate::files::{Completion as FilesCompletion, Request, Source};
    use crate::repository::{DiffLine, Hunk, tests::init_repo};

    #[test]
    fn tracked_tree_starts_collapsed_and_supports_top_and_end() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
        let request = app.files.request.clone();
        app.complete_files(FilesCompletion::Loaded {
            request,
            paths: vec!["a/nested/file".into(), "a/root".into(), "z/file".into()],
            path: Some("a/nested/file".into()),
            content: Content::Unavailable("test".into()),
        });
        assert!(
            app.files
                .tree
                .rows(0, 100)
                .all(|row| matches!(row.kind, RowKind::Directory { collapsed: true }))
        );
        assert_eq!(app.files.tree.rows(0, 100).count(), 2);
        let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
        app.handle_files_key(key('G'));
        assert_eq!(app.files.tree.selection().0, 1);
        app.handle_files_key(key('g'));
        assert_eq!(app.files.tree.selection().0, 1);
        app.handle_files_key(key('g'));
        assert_eq!(app.files.tree.selection().0, 0);
        app.handle_files_key(key('l'));
        assert!(app.files.tree.rows(0, 100).any(|row| row.label == b"nested"
            && matches!(row.kind, RowKind::Directory { collapsed: true })));
    }

    #[test]
    fn refresh_loads_the_leaf_at_the_previous_visual_position() {
        let dir = tempfile::tempdir().expect("fixture directory");
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
        app.files.tree.replace(
            [b"a", b"b", b"c", b"d"].map(|path| (path.to_vec(), ())),
            crate::path_tree::Expansion::Collapsed,
        );
        app.files.tree.select_file(b"c");
        let request = app.files.reload();
        assert!(app.complete_files(FilesCompletion::Loaded {
            request,
            paths: vec![b"a".to_vec(), b"b".to_vec(), b"d".to_vec()],
            path: Some(b"a".to_vec()),
            content: Content::Unavailable("fallback file".into()),
        }));
        assert_eq!(app.files.tree.selection(), (2, 3));
        assert_eq!(app.files.request.path.as_deref(), Some(b"d".as_slice()));
        assert!(app.files.path.is_none());
    }

    #[test]
    fn hunk_notes_work_from_body_lines_in_every_diff_view() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
        let diff = FileDiff {
            hunks: vec![Hunk {
                header_hash: 42,
                lines: vec![
                    DiffLine {
                        line_type: DiffLineType::Header,
                        content: "@@ -1 +1 @@".into(),
                        ..Default::default()
                    },
                    DiffLine {
                        line_type: DiffLineType::Add,
                        content: "new".into(),
                        ..Default::default()
                    },
                ],
            }],
            lines: 2,
            ..Default::default()
        };
        app.diff = Some(diff.clone());
        app.diff_key = Some(DiffKey {
            path: "a".into(),
            staged: false,
        });
        app.diff_selected = 1;
        for view in [View::Status, View::History] {
            app.view = view;
            assert!(app.open_note(true));
            assert!(matches!(
                app.note_editor.take().unwrap().target,
                Target::Hunk { header: 42, .. }
            ));
        }
        app.view = View::Files;
        app.files.request.mode = Mode::History;
        app.files.source_focus = true;
        app.files.selected = 1;
        app.files.path = Some("a".into());
        app.files.content = Content::History(vec![crate::files::FileCommit {
            id: "a".repeat(40),
            author: "A".into(),
            subject: "subject".into(),
        }]);
        app.files.history_diff = Some(diff);
        app.handle_files_key(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE));
        let editor = app.note_editor.as_mut().unwrap();
        assert!(
            matches!(&editor.target, Target::Hunk { path, header: 42 } if path == &format!("{}:a", "a".repeat(40)))
        );
        editor.text = "hunk feedback".into();
        app.handle_note_editor_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_ne!(app.matching_note_ids().len(), 0);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                app.draw_source_view(frame, frame.area());
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>();
        assert!(text.contains("Comment on this hunk"));
        assert!(text.contains("hunk feedback"));
    }

    #[test]
    fn copy_exports_directly_and_preserves_dirty_notes_on_failure() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let command = dir.path().join("clipboard");
        std::fs::write(&command, "#!/bin/sh\ncat > \"$0.output\"\n").unwrap();
        std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut app = TestApp::new(
            dir.path().to_owned(),
            View::Files,
            30,
            None,
            Some(command.to_string_lossy().into_owned()),
        );
        app.review
            .add("feedback".into(), Target::File { path: "a".into() }, None)
            .unwrap();
        app.handle_files_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        app.complete_clipboard();
        assert!(!app.review.dirty());
        assert_eq!(
            std::fs::read_to_string(command.with_extension("output")).unwrap(),
            review::markdown(&app.review.draft).unwrap()
        );
        app.review
            .add("more".into(), Target::File { path: "b".into() }, None)
            .unwrap();
        app.clipboard = "/bin/false".into();
        app.copy_review();
        assert!(app.review.dirty());
        assert!(app.message.as_deref().unwrap().contains("clipboard"));
    }

    #[test]
    fn source_range_notes_mark_every_line_and_render_multiline_text() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
        app.files.path = Some("a".into());
        app.files.content = Content::Source(Source {
            lines: vec!["one".into(), "two".into(), "three".into()],
            text: "one\ntwo\nthree".into(),
            snapshot: 1,
        });
        app.review
            .add(
                "first comment line\nsecond comment line".into(),
                Target::Source {
                    path: "a".into(),
                    range: Some((1, 2)),
                },
                None,
            )
            .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                app.draw_source_view(frame, frame.area());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(37, 1)].symbol(), "│");
        assert_eq!(buffer[(37, 2)].symbol(), "│");
        assert_eq!(buffer[(37, 1)].fg, Color::Yellow);
        let text = buffer
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>();
        assert!(text.contains("Comment on lines 1–2"));
        assert!(text.contains("second comment line"));
    }

    #[test]
    fn stale_source_and_highlight_cannot_replace_selection() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Status, 30, None, None);
        app.files.request = Request {
            revision: 2,
            path: Some("new".into()),
            mode: Mode::Source,
        };
        let stale = Request {
            revision: 1,
            path: Some("old".into()),
            mode: Mode::Source,
        };
        assert!(!app.complete_files(FilesCompletion::Loaded {
            request: stale.clone(),
            paths: vec![],
            path: Some("old".into()),
            content: Content::Source(Source {
                lines: vec!["old".into()],
                text: "old".into(),
                snapshot: 1
            })
        }));
        assert!(!app.complete_files(FilesCompletion::Highlighted {
            request: stale,
            path: "old".into(),
            snapshot: 1,
            syntax: vec![]
        }));
        assert_eq!(app.files.path, None);
    }

    #[test]
    fn file_history_navigation_rejects_obsolete_diffs_and_returns_to_tree() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path());
        let mut app = TestApp::new(dir.path().to_owned(), View::Files, 30, None, None);
        app.files.request.mode = Mode::History;
        app.files.path = Some("a".into());
        app.files.tree.replace(
            [(b"a".to_vec(), ())],
            crate::path_tree::Expansion::Collapsed,
        );
        app.files.tree.select_file(b"a");
        app.files.content = Content::History(vec![
            crate::files::FileCommit {
                id: "a".repeat(40),
                author: "A".into(),
                subject: "new".into(),
            },
            crate::files::FileCommit {
                id: "b".repeat(40),
                author: "B".into(),
                subject: "old".into(),
            },
        ]);
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        app.handle_files_key(key(KeyCode::Char('j')));
        assert_eq!(app.files.history_selected, 1);
        let revision = app.files.history_diff_revision;
        app.complete_file_history_diff(
            revision.wrapping_sub(1),
            &"b".repeat(40),
            "a",
            Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("obsolete"),
            )),
        );
        app.complete_file_history_diff(
            revision,
            &"a".repeat(40),
            "a",
            Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("wrong commit"),
            )),
        );
        app.complete_file_history_diff(
            revision,
            &"b".repeat(40),
            "other",
            Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("wrong path"),
            )),
        );
        assert!(app.files.history_error.is_none());
        app.complete_file_history_diff(
            revision,
            &"b".repeat(40),
            "a",
            Err(rootcause::Report::new(
                crate::repository::RepositoryError::Operation("current error"),
            )),
        );
        assert_eq!(app.files.history_error.as_deref(), Some("current error"));
        let backend = ratatui::backend::TestBackend::new(100, 20);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| app.draw(frame, &mut crate::app::RenderState::default()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text = buffer
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect::<String>();
        assert!(text.contains("File history"));
        assert!(!text.contains("Tracked files"));
        assert!(text.contains("current error"));
        assert_eq!(buffer[(1, 3)].fg, Color::Magenta);
        assert_eq!(buffer[(10, 3)].fg, Color::White);
        assert_eq!(buffer[(15, 3)].fg, Color::Green);
        assert_eq!(buffer[(1, 4)].bg, chrome::selection_style(true).bg.unwrap());
        app.handle_files_key(key(KeyCode::Tab));
        assert!(app.files.source_focus);
        app.handle_files_key(key(KeyCode::Esc));
        assert_eq!(app.files.request.mode, Mode::History);
        app.handle_files_key(key(KeyCode::Esc));
        assert_eq!(app.files.request.mode, Mode::Source);
        assert_eq!(app.files.tree.selected_file().unwrap().0, b"a");
    }

    #[test]
    fn source_projection_limits_columns_and_sanitizes_controls() {
        let text = format!("{}\u{1b}bad", "x".repeat(100_000));
        let spans = source_spans(&text, &[], 10, 20, Color::Reset);
        assert_eq!(spans.len(), 20);
        assert_eq!(
            source_spans("a\u{1b}b", &[], 0, 10, Color::Reset)
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>(),
            "ab"
        );
    }
}

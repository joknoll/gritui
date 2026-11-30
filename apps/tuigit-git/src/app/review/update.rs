use crate::app::{
    Anchor, App, DiffLineType, FileDiff, Focus, HistoryFocus, HunkDirection, KeyCode, KeyEvent,
    KeyModifiers, Side, Target, View, source_line,
};
use crate::files::{Content, Mode};

#[derive(Clone, Copy)]
pub(in crate::app) enum Prefix {
    Match,
    Around,
    Inside,
    Goto,
}

/// A line in the displayed source or diff. Diff runs stop at headers, gaps,
/// old/new side changes and hunk boundaries, so every selected range is commentable.
struct PreviewLine<'a> {
    text: &'a str,
    location: Option<(usize, Side, u32)>,
}

impl PreviewLine<'_> {
    fn blank(&self) -> bool {
        self.text.trim_end_matches(['\r', '\n']).is_empty()
    }
}

fn contiguous(left: &PreviewLine<'_>, right: &PreviewLine<'_>) -> bool {
    match (left.location, right.location) {
        (Some((hunk, side, number)), Some((next_hunk, next_side, next_number))) => {
            hunk == next_hunk && side == next_side && number.checked_add(1) == Some(next_number)
        }
        _ => false,
    }
}

fn paragraph(lines: &[PreviewLine<'_>], selected: usize, around: bool) -> Option<(usize, usize)> {
    let current = lines.get(selected)?;
    current.location?;
    let mut selected = selected;
    if current.blank() {
        let mut next = selected;
        while next + 1 < lines.len()
            && lines[next].blank()
            && contiguous(&lines[next], &lines[next + 1])
        {
            next += 1;
        }
        if lines[next].blank() {
            while selected > 0
                && lines[selected].blank()
                && contiguous(&lines[selected - 1], &lines[selected])
            {
                selected -= 1;
            }
        } else {
            selected = next;
        }
    }
    let current = &lines[selected];
    let blank = current.blank();
    let mut start = selected;
    let mut end = selected;
    while start > 0
        && contiguous(&lines[start - 1], &lines[start])
        && lines[start - 1].blank() == blank
    {
        start -= 1;
    }
    while end + 1 < lines.len()
        && contiguous(&lines[end], &lines[end + 1])
        && lines[end + 1].blank() == blank
    {
        end += 1;
    }
    if around {
        // Around includes the following empty separator lines.
        while end + 1 < lines.len()
            && contiguous(&lines[end], &lines[end + 1])
            && lines[end + 1].blank() != blank
        {
            end += 1;
        }
    }
    Some((start, end))
}

fn diff_preview_lines(diff: &FileDiff) -> Vec<PreviewLine<'_>> {
    diff.hunks
        .iter()
        .enumerate()
        .flat_map(|(hunk, entry)| {
            entry.lines.iter().map(move |line| {
                let side = if line.line_type == DiffLineType::Delete {
                    Side::Old
                } else {
                    Side::New
                };
                let number = if side == Side::Old {
                    line.position.old_lineno
                } else {
                    line.position.new_lineno
                };
                PreviewLine {
                    text: &line.content,
                    location: number
                        .filter(|_| line.line_type != DiffLineType::Header)
                        .map(|number| (hunk, side, number)),
                }
            })
        })
        .collect()
}

pub(in crate::app) fn diff_note(
    diff: &FileDiff,
    path: String,
    selected: usize,
    visual: Option<usize>,
    snapshot: u64,
    whole_hunk: bool,
) -> Result<(Target, Option<Anchor>), String> {
    let lines = diff
        .hunks
        .iter()
        .enumerate()
        .flat_map(|(index, hunk)| hunk.lines.iter().map(move |line| (line, index)))
        .collect::<Vec<_>>();
    let (line, hunk) = *lines.get(selected).ok_or("Select a code line to comment")?;
    if whole_hunk {
        return Ok((
            Target::Hunk {
                path,
                header: diff.hunks[hunk].header_hash,
            },
            None,
        ));
    }
    let side = if line.line_type == DiffLineType::Delete {
        Side::Old
    } else {
        Side::New
    };
    let number = if side == Side::Old {
        line.position.old_lineno
    } else {
        line.position.new_lineno
    }
    .ok_or("Select a code line, or use N to comment on the whole hunk")?;
    let first = visual.unwrap_or(selected).min(selected);
    let last = visual.unwrap_or(selected).max(selected);
    let mut expected = None;
    let mut start = number;
    let mut end = number;
    for index in first..=last {
        let (candidate, candidate_hunk) = *lines
            .get(index)
            .ok_or("Selection is no longer available; select it again")?;
        let candidate_side = if candidate.line_type == DiffLineType::Delete {
            Side::Old
        } else {
            Side::New
        };
        let candidate_number = if candidate_side == Side::Old {
            candidate.position.old_lineno
        } else {
            candidate.position.new_lineno
        }
        .ok_or("Range must contain numbered lines")?;
        if candidate_hunk != hunk
            || candidate_side != side
            || expected.is_some_and(|wanted| wanted != candidate_number)
        {
            return Err("Range must be contiguous lines on one side in one hunk".into());
        }
        if index == first {
            start = candidate_number;
        }
        end = candidate_number;
        expected = candidate_number.checked_add(1);
    }
    let anchor = Anchor {
        path: path.clone(),
        side,
        start,
        end,
        excerpt: line.content.to_string(),
        excerpt_offset: number.saturating_sub(start),
        context_before: selected
            .checked_sub(1)
            .and_then(|index| lines.get(index))
            .filter(|(line, _)| line.line_type != DiffLineType::Header)
            .map(|(line, _)| line.content.to_string()),
        context_after: lines
            .get(selected + 1)
            .filter(|(line, _)| line.line_type != DiffLineType::Header)
            .map(|(line, _)| line.content.to_string()),
        snapshot,
        stale: false,
    };
    Ok((
        Target::Lines {
            path,
            side,
            start,
            end,
        },
        Some(anchor),
    ))
}

impl App {
    pub(in crate::app) fn review_diff_path(&self) -> Option<String> {
        if self.view != View::Files {
            return self.diff_key.as_ref().map(|key| key.path.clone());
        }
        if self.files.request.mode != Mode::History {
            return None;
        }
        let Content::History(entries) = &self.files.content else {
            return None;
        };
        Some(format!(
            "{}:{}",
            entries.get(self.files.history_selected)?.id,
            self.files.path.as_ref()?
        ))
    }

    pub(in crate::app) fn review_diff(&self) -> Option<&FileDiff> {
        if self.view == View::Files {
            self.files.history_diff.as_ref()
        } else {
            self.diff.as_ref()
        }
    }

    pub(in crate::app) fn selected_review_line(&self) -> Option<(&asyncgit::DiffLine, usize)> {
        self.review_diff()?
            .hunks
            .iter()
            .enumerate()
            .flat_map(|(index, hunk)| hunk.lines.iter().map(move |line| (line, index)))
            .nth(self.preview_cursor())
    }

    pub(in crate::app) fn preview_focused(&self) -> bool {
        match self.view {
            View::Status => self.status.focus == Focus::Diff,
            View::History => {
                self.history.detail
                    && !self.history.branches_open
                    && self.history.focus == HistoryFocus::Diff
            }
            View::Files => {
                self.files.source_focus
                    && matches!(self.files.request.mode, Mode::Source | Mode::History)
            }
            View::Worktrees => false,
        }
    }

    fn preview_lines(&self) -> Vec<PreviewLine<'_>> {
        if self.view == View::Files {
            if self.files.request.mode == Mode::Source {
                return match &self.files.content {
                    Content::Source(source) => source
                        .lines
                        .iter()
                        .enumerate()
                        .map(|(index, text)| PreviewLine {
                            text,
                            location: Some((0, Side::New, source_line(index))),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
            }
            return self
                .files
                .history_diff
                .as_ref()
                .map(diff_preview_lines)
                .unwrap_or_default();
        }
        self.diff
            .as_ref()
            .map(diff_preview_lines)
            .unwrap_or_default()
    }

    fn preview_cursor(&self) -> usize {
        if self.view == View::Files {
            self.files.selected
        } else {
            self.diff_selected
        }
    }

    pub(in crate::app) fn preview_selection(&self) -> Option<(usize, usize)> {
        if !self.preview_focused() {
            return None;
        }
        let anchor = if self.view == View::Files {
            self.files.visual
        } else {
            self.visual_anchor
        }?;
        Some((
            anchor.min(self.preview_cursor()),
            anchor.max(self.preview_cursor()),
        ))
    }

    fn set_preview_selection(&mut self, cursor: usize, anchor: Option<usize>) {
        if self.view == View::Files {
            self.files.selected = cursor;
            self.files.visual = anchor;
        } else {
            self.diff_selected = cursor;
            self.visual_anchor = anchor;
        }
        self.active_note = None;
    }

    fn move_preview(&mut self, cursor: usize) -> bool {
        let anchor = if self.view == View::Files {
            self.files.visual
        } else {
            self.visual_anchor
        };
        self.set_preview_selection(cursor, anchor);
        true
    }

    pub(in crate::app) fn handle_preview_shortcut(&mut self, key: KeyEvent) -> Option<bool> {
        if !self.preview_focused() {
            // A focus/content update must never reinterpret a pending suffix
            // as a normal command (notably p = push).
            if self.preview_prefix.take().is_some() {
                return Some(true);
            }
            return None;
        }
        if let Some(prefix) = self.preview_prefix.take() {
            self.pending_g = false;
            self.files.pending_g = false;
            self.pending_note_delete = false;
            self.pending_note_navigation = None;
            if key.code == KeyCode::Esc {
                return Some(true);
            }
            match (prefix, key.code) {
                (Prefix::Match, KeyCode::Char('a')) if key.modifiers.is_empty() => {
                    self.preview_prefix = Some(Prefix::Around);
                }
                (Prefix::Match, KeyCode::Char('i')) if key.modifiers.is_empty() => {
                    self.preview_prefix = Some(Prefix::Inside);
                }
                (Prefix::Around | Prefix::Inside, KeyCode::Char('p'))
                    if key.modifiers.is_empty() =>
                {
                    let range = paragraph(
                        &self.preview_lines(),
                        self.preview_cursor(),
                        matches!(prefix, Prefix::Around),
                    );
                    if let Some((start, end)) = range {
                        self.set_preview_selection(end, Some(start));
                    } else {
                        self.message = Some("Select a code line to choose a paragraph".into());
                    }
                }
                (Prefix::Goto, KeyCode::Char('g')) if key.modifiers.is_empty() => {
                    self.move_preview(0);
                }
                (Prefix::Goto, KeyCode::Char('e')) if key.modifiers.is_empty() => {
                    self.move_preview(self.preview_lines().len().saturating_sub(1));
                }
                _ => {
                    self.message = Some(
                        "Unknown selection key · map around paragraph · mip inside paragraph"
                            .into(),
                    );
                }
            }
            return Some(true);
        }
        // Let an existing bracket sequence consume its next key before starting
        // a different prefix (and never let an incomplete sequence stage/push).
        if self.pending_note_navigation.is_some() {
            return None;
        }
        if key.modifiers.is_empty() {
            match key.code {
                KeyCode::Char('m') => self.preview_prefix = Some(Prefix::Match),
                KeyCode::Char('g') => self.preview_prefix = Some(Prefix::Goto),
                KeyCode::Char(';') => self.set_preview_selection(self.preview_cursor(), None),
                KeyCode::Esc if self.preview_selection().is_some() => {
                    self.set_preview_selection(self.preview_cursor(), None);
                }
                KeyCode::Char('x') => {
                    let cursor = self.preview_cursor();
                    let lines = self.preview_lines();
                    if lines.get(cursor).is_none_or(|line| line.location.is_none()) {
                        return Some(false);
                    }
                    let (start, end) = self.preview_selection().unwrap_or((cursor, cursor));
                    let end = if self.preview_selection().is_some()
                        && end + 1 < lines.len()
                        && contiguous(&lines[end], &lines[end + 1])
                    {
                        end + 1
                    } else {
                        end
                    };
                    self.set_preview_selection(end, Some(start));
                }
                _ => return None,
            }
            self.pending_note_delete = false;
            return Some(true);
        }
        if key.modifiers == KeyModifiers::CONTROL {
            let amount = match key.code {
                KeyCode::Char('d') => 10,
                KeyCode::Char('u') => -10,
                KeyCode::Char('f') => 20,
                KeyCode::Char('b') => -20,
                _ => return None,
            };
            let cursor = self
                .preview_cursor()
                .saturating_add_signed(amount)
                .min(self.preview_lines().len().saturating_sub(1));
            self.pending_note_delete = false;
            return Some(self.move_preview(cursor));
        }
        None
    }

    pub(in crate::app) fn navigate_paragraph(&mut self, direction: HunkDirection) -> bool {
        if !self.preview_focused() {
            return false;
        }
        let lines = self.preview_lines();
        let cursor = self.preview_cursor();
        let starts = (0..lines.len()).filter(|&index| {
            lines[index].location.is_some()
                && !lines[index].blank()
                && (index == 0
                    || lines[index - 1].blank()
                    || !contiguous(&lines[index - 1], &lines[index]))
        });
        let target = match direction {
            HunkDirection::Next => starts.into_iter().find(|index| *index > cursor),
            HunkDirection::Previous => starts.into_iter().rev().find(|index| *index < cursor),
        };
        if let Some(target) = target {
            self.move_preview(target)
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Completion, DiffKey, DiffLinePosition, Event, Path, tests::TestApp};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(app: &mut TestApp, text: &str) {
        for ch in text.chars() {
            app.handle(key(KeyCode::Char(ch)));
        }
    }

    fn diff(text: &[&str]) -> FileDiff {
        FileDiff {
            hunks: vec![asyncgit::sync::diff::Hunk {
                header_hash: 42,
                lines: std::iter::once(asyncgit::DiffLine {
                    line_type: DiffLineType::Header,
                    content: "@@ -0,0 +1,5 @@".into(),
                    ..Default::default()
                })
                .chain(
                    text.iter()
                        .enumerate()
                        .map(|(index, text)| asyncgit::DiffLine {
                            line_type: DiffLineType::Add,
                            content: (*text).into(),
                            position: DiffLinePosition {
                                old_lineno: None,
                                new_lineno: Some(source_line(index)),
                            },
                        }),
                )
                .collect(),
            }],
            lines: text.len() + 1,
            ..Default::default()
        }
    }

    fn app() -> (tempfile::TempDir, TestApp) {
        let (dir, mut app) = crate::app::tests::history_app(0);
        app.status.focus = Focus::Diff;
        app.diff_key = Some(DiffKey {
            path: "notes.md".into(),
            staged: false,
        });
        app.diff = Some(diff(&["first", "paragraph", "", "second", ""]));
        app.diff_selected = 1;
        app.busy = false;
        (dir, app)
    }

    #[test]
    fn paragraph_objects_select_code_then_open_the_correct_comment_in_every_preview() {
        let (_dir, mut app) = app();
        for (view, source) in [
            (View::Status, false),
            (View::History, false),
            (View::Files, false),
            (View::Files, true),
        ] {
            app.view = view;
            app.history.detail = true;
            app.history.focus = HistoryFocus::Diff;
            app.files.source_focus = true;
            app.files.path = Some("notes.md".into());
            app.files.history_selected = 0;
            app.files.selected = usize::from(!source);
            app.diff_selected = 1;
            app.files.request.mode = if source { Mode::Source } else { Mode::History };
            app.files.content = if source {
                Content::Source(crate::files::Source {
                    lines: ["first", "paragraph", "", "second", ""]
                        .map(str::to_owned)
                        .to_vec(),
                    text: "first\nparagraph\n\nsecond\n".into(),
                    snapshot: 1,
                })
            } else {
                Content::History(vec![crate::files::FileCommit {
                    id: "a".repeat(40),
                    author: "A".into(),
                    subject: "Subject".into(),
                }])
            };
            app.files.history_diff = app.diff.clone();
            press(&mut app, "map");
            assert_eq!(
                app.preview_selection(),
                Some(if source { (0, 2) } else { (1, 3) })
            );
            press(&mut app, "n");
            let editor = app.note_editor.take().expect("paragraph comment editor");
            if source {
                assert!(matches!(
                    editor.target,
                    Target::Source {
                        range: Some((1, 3)),
                        ..
                    }
                ));
            } else {
                assert!(matches!(
                    &editor.target,
                    Target::Lines {
                        side: Side::New,
                        start: 1,
                        end: 3,
                        ..
                    }
                ));
                if view == View::Files {
                    assert!(
                        matches!(&editor.target, Target::Lines { path, .. } if path == &format!("{}:notes.md", "a".repeat(40)))
                    );
                    app.review
                        .add("paragraph comment".into(), editor.target, editor.anchor)
                        .unwrap();
                    let id = app.review.draft.notes.last().unwrap().id;
                    assert!(app.matching_note_ids().contains(&id));
                    press(&mut app, "e");
                    assert_eq!(app.note_editor.take().unwrap().text, "paragraph comment");
                    app.review.delete(id);
                }
            }
            // On an empty separator, inner selects the following paragraph.
            press(&mut app, "mip");
            assert_eq!(
                app.preview_selection(),
                Some(if source { (3, 3) } else { (4, 4) })
            );
            press(&mut app, ";");
        }
    }

    #[test]
    fn paragraph_boundaries_keep_spaces_and_stop_at_diff_side_hunk_and_number_gaps() {
        let mut fixture = diff(&["first", "   ", "last", "", "", "next"]);
        let rows = diff_preview_lines(&fixture);
        assert_eq!(paragraph(&rows, 2, false), Some((1, 3)));
        assert_eq!(paragraph(&rows, 2, true), Some((1, 5)));
        assert_eq!(paragraph(&rows, 5, false), Some((6, 6)));
        assert_eq!(paragraph(&rows, 0, true), None);
        fixture.hunks[0].lines[2].line_type = DiffLineType::Delete;
        fixture.hunks[0].lines[2].position = DiffLinePosition {
            old_lineno: Some(2),
            new_lineno: None,
        };
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 1, true),
            Some((1, 1))
        );
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 2, true),
            Some((2, 2))
        );
        fixture.hunks[0].lines[2].line_type = DiffLineType::Add;
        fixture.hunks[0].lines[2].position.new_lineno = Some(20);
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 1, true),
            Some((1, 1))
        );
        fixture.hunks.push(asyncgit::sync::diff::Hunk {
            header_hash: 43,
            lines: vec![asyncgit::DiffLine {
                line_type: DiffLineType::Add,
                content: "another hunk".into(),
                position: DiffLinePosition {
                    new_lineno: Some(7),
                    old_lineno: None,
                },
            }],
        });
        assert_eq!(
            paragraph(&diff_preview_lines(&fixture), 6, true),
            Some((6, 6))
        );
        let empty = diff(&[]);
        let rows = diff_preview_lines(&empty);
        assert_eq!(paragraph(&rows, 0, false), None);
    }

    #[test]
    fn prefixes_cannot_stage_or_push_and_escape_clears_selection_before_leaving() {
        let (_dir, mut app) = app();
        press(&mut app, "m");
        app.handle(key(KeyCode::Enter));
        assert!(!app.busy);
        press(&mut app, "mp");
        assert!(app.operation.is_none());
        press(&mut app, "mO");
        assert!(app.preview_prefix.is_none());
        app.review
            .add(
                "draft".into(),
                Target::File {
                    path: "notes.md".into(),
                },
                None,
            )
            .unwrap();
        app.review.undo();
        press(&mut app, "m");
        app.handle(Event::Key(KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(app.review.draft.notes.len(), 0);
        press(&mut app, "ma");
        app.handle(key(KeyCode::Esc));
        assert!(app.preview_prefix.is_none());
        assert_eq!(app.status.focus, Focus::Diff);
        press(&mut app, "[a");
        assert!(!app.busy);
        press(&mut app, "mip");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        app.handle(key(KeyCode::Esc));
        assert!(app.preview_selection().is_none());
        assert_eq!(app.status.focus, Focus::Diff);
        app.handle(key(KeyCode::Esc));
        assert_eq!(app.status.focus, Focus::Unstaged);
    }

    #[test]
    fn line_selection_navigation_and_invalid_ranges_remain_predictable() {
        let (_dir, mut app) = app();
        press(&mut app, "xx");
        assert_eq!(app.preview_selection(), Some((1, 2)));
        press(&mut app, ";]p");
        assert_eq!(app.diff_selected, 4);
        press(&mut app, "[p");
        assert_eq!(app.diff_selected, 1);
        press(&mut app, "ge");
        assert_eq!(app.diff_selected, 5);
        press(&mut app, "gg");
        assert_eq!(app.diff_selected, 0);
        app.visual_anchor = Some(0);
        app.diff_selected = 2;
        press(&mut app, "n");
        assert!(app.note_editor.is_none());
        assert_eq!(app.visual_anchor, Some(0));
        assert!(app.message.as_ref().unwrap().contains("numbered lines"));
        app.view = View::Files;
        app.files.source_focus = true;
        app.files.request.mode = Mode::Source;
        app.files.path = Some("notes.md".into());
        app.files.content = Content::Source(crate::files::Source {
            lines: vec!["remaining".into()],
            text: "remaining".into(),
            snapshot: 2,
        });
        app.files.selected = 0;
        app.files.visual = Some(99);
        press(&mut app, "n");
        assert!(app.note_editor.is_none());
        assert_eq!(app.files.visual, Some(99));
        assert!(
            app.message
                .as_ref()
                .unwrap()
                .contains("no longer available")
        );
    }

    #[test]
    fn asynchronous_refresh_cannot_turn_pending_selection_keys_into_repository_actions() {
        let (_dir, mut app) = app();
        app.status
            .unstaged_tree
            .update(&[Path::new("notes.md")])
            .unwrap();
        let refresh = |app: &mut TestApp| {
            app.complete(Completion::Diff {
                #[cfg(feature = "grit-read")]
                discard_snapshot: None,
                generation: app.generation,
                key: app.diff_key.clone().unwrap(),
                diff: app.diff.clone().unwrap(),
                #[cfg(feature = "grit-read")]
                stage_snapshot: None,
            });
            assert_eq!(app.diff_selected, 0); // confirms the completion was accepted
        };
        press(&mut app, "ma");
        refresh(&mut app);
        press(&mut app, "p");
        assert!(app.operation.is_none());
        assert!(!app.busy);
        assert!(app.preview_prefix.is_none());
        press(&mut app, "[");
        refresh(&mut app);
        app.handle(key(KeyCode::Enter));
        assert!(!app.busy);
        assert!(app.pending_note_navigation.is_none());
        press(&mut app, "ma");
        app.status.focus = Focus::Unstaged;
        press(&mut app, "p");
        assert!(app.operation.is_none());
    }
}

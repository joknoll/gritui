use super::DiffPreview;
use crate::app::{
    App, View,
    history::HistoryFocus,
    notes::{self, DiffProjection, note_lines},
    review::{ReviewPath, Target},
    status::Focus,
    style,
    widgets::{self, Pane},
};
use crate::highlight::{StyledSpan, SyntaxStyle};
use crate::repository::{DiffLine, DiffLineType, FileDiff};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use similar::{ChangeTag, TextDiff};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(in crate::app) fn prepare_emphasis(diff: &FileDiff) -> Vec<Vec<(usize, usize)>> {
    let mut result = Vec::new();
    for hunk in &diff.hunks {
        let offset = result.len();
        result.resize(offset + hunk.lines.len(), Vec::new());
        let mut index = 0;
        while index < hunk.lines.len() {
            if hunk.lines[index].line_type != DiffLineType::Delete {
                index += 1;
                continue;
            }
            let delete_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Delete {
                index += 1;
            }
            let delete_end = index;
            let add_start = index;
            while index < hunk.lines.len() && hunk.lines[index].line_type == DiffLineType::Add {
                index += 1;
            }
            for pair in 0..(delete_end - delete_start).min(index - add_start) {
                let delete = delete_start + pair;
                let add = add_start + pair;
                let (deleted, added) =
                    changed_word_ranges(&hunk.lines[delete].content, &hunk.lines[add].content);
                result[offset + delete] = deleted;
                result[offset + add] = added;
            }
        }
    }
    result
}

type WordRanges = Vec<(usize, usize)>;

fn changed_word_ranges(old: &str, new: &str) -> (WordRanges, WordRanges) {
    const SIMILARITY_DENOMINATOR: usize = 5;
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added, mut old_at, mut new_at, mut unchanged) =
        (Vec::new(), Vec::new(), 0, 0, 0);
    for change in diff.iter_all_changes() {
        let len = change.value().len();
        match change.tag() {
            ChangeTag::Equal => {
                if change
                    .value()
                    .chars()
                    .any(|character| !character.is_whitespace())
                {
                    unchanged += change.value().trim().len();
                }
                old_at += len;
                new_at += len;
            }
            ChangeTag::Delete => {
                deleted.push((old_at, old_at + len));
                old_at += len;
            }
            ChangeTag::Insert => {
                added.push((new_at, new_at + len));
                new_at += len;
            }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged < total.div_ceil(SIMILARITY_DENOMINATOR) {
        (Vec::new(), Vec::new())
    } else {
        (deleted, added)
    }
}

fn hunk_header_line(content: &str, width: usize, selected: bool) -> Line<'_> {
    let palette = style::palette();
    let base = Style::default().bg(if selected {
        palette.selection
    } else {
        palette.surface
    });
    let mut spans = vec![Span::styled("           ", base)];
    for token in content.split_inclusive(' ') {
        let style = if token.starts_with('-') {
            base.fg(palette.deleted)
        } else if token.starts_with('+') {
            base.fg(palette.added)
        } else if token.starts_with("@@") {
            base.fg(if selected {
                palette.attention
            } else {
                palette.accent
            })
            .add_modifier(Modifier::BOLD)
        } else {
            base.fg(palette.muted)
        };
        spans.push(Span::styled(token, style));
    }
    let used = 11 + content.trim_end_matches(['\r', '\n']).chars().count();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), base));
    }
    Line::from(spans)
}

pub(in crate::app) fn diff_line<'a>(
    line: &'a DiffLine,
    syntax: &'a [StyledSpan],
    emphasis: &[(usize, usize)],
    width: usize,
    horizontal: usize,
    selected: bool,
) -> Line<'a> {
    if line.line_type == DiffLineType::Header {
        return hunk_header_line(&line.content, width, selected);
    }
    let old = line
        .position
        .old_lineno
        .map_or(String::new(), |number| number.to_string());
    let new = line
        .position
        .new_lineno
        .map_or(String::new(), |number| number.to_string());
    let palette = style::palette();
    let background = if selected {
        palette.selection
    } else {
        match line.line_type {
            DiffLineType::Add => palette.added_fill,
            DiffLineType::Delete => palette.deleted_fill,
            DiffLineType::Header => palette.surface,
            DiffLineType::None => Color::Reset,
        }
    };
    let mut gutter_style = Style::default()
        .fg(match line.line_type {
            DiffLineType::Add => palette.added,
            DiffLineType::Delete => palette.deleted,
            DiffLineType::Header => palette.accent,
            DiffLineType::None if selected => palette.attention,
            DiffLineType::None => palette.muted,
        })
        .bg(background);
    if selected {
        gutter_style = gutter_style.fg(palette.accent).add_modifier(Modifier::BOLD);
    }
    let gutter = format!("{old:>4} {new:>4}  ");
    let content = line.content.as_ref();
    let mut content_spans = Vec::new();
    let mut cuts = vec![0, content.len()];
    cuts.extend(syntax.iter().flat_map(|span| [span.start, span.end]));
    cuts.extend(emphasis.iter().copied().flat_map(<[usize; 2]>::from));
    cuts.retain(|offset| *offset <= content.len() && content.is_char_boundary(*offset));
    cuts.sort_unstable();
    cuts.dedup();
    for &[start, end] in cuts.array_windows() {
        let mut style = syntax
            .iter()
            .find(|span| span.start <= start && end <= span.end)
            .map_or_else(
                || Style::default().bg(background),
                |span| syntax_style(span.style, background),
            );
        if emphasis
            .iter()
            .any(|&(from, to)| from <= start && end <= to)
        {
            style = style
                .bg(match line.line_type {
                    DiffLineType::Add => palette.added_word,
                    DiffLineType::Delete => palette.deleted_word,
                    _ => background,
                })
                .add_modifier(Modifier::BOLD);
        }
        content_spans.push(Span::styled(&content[start..end], style));
    }
    let code_width = width.saturating_sub(UnicodeWidthStr::width(gutter.as_str()));
    let mut spans = vec![Span::styled(gutter, gutter_style)];
    let mut visible = clip_spans(content_spans, horizontal, code_width);
    let used = visible
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum::<usize>();
    spans.append(&mut visible);
    if used < code_width {
        spans.push(Span::styled(
            " ".repeat(code_width - used),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

fn clip_spans(spans: Vec<Span<'_>>, mut skip: usize, width: usize) -> Vec<Span<'_>> {
    let mut remaining = width;
    let mut result = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let mut text = String::new();
        for character in span.content.chars() {
            let columns = UnicodeWidthChar::width(character).unwrap_or(0);
            if skip >= columns {
                skip -= columns;
                continue;
            }
            if skip > 0 {
                skip = 0;
                if remaining > 0 {
                    text.push(' ');
                    remaining -= 1;
                }
                continue;
            }
            if columns > remaining {
                break;
            }
            text.push(character);
            remaining -= columns;
        }
        if !text.is_empty() {
            result.push(Span::styled(text, span.style));
        }
    }
    result
}

pub(in crate::app) fn syntax_style(style: SyntaxStyle, background: Color) -> Style {
    let mut out = Style::default().bg(background);
    if let Some(foreground) = style.foreground {
        out = out.fg(style::palette().syntax(foreground));
    }
    if style.bold {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.italic {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.underline {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    if style.crossed_out {
        out = out.add_modifier(Modifier::CROSSED_OUT);
    }
    if style.dim {
        out = out.add_modifier(Modifier::DIM);
    }
    out
}

impl App {
    pub(in crate::app) fn draw_diff(&self, frame: &mut Frame, area: Rect) {
        let focused = self.view == View::History && self.history.detail.focus == HistoryFocus::Diff
            || self.view == View::Status && self.status.focus == Focus::Diff;
        let path = self.diff.review_path();
        let label = path
            .as_ref()
            .map(|path| crate::paths::stored_path_label(path.path()));
        let mut pane = Pane::new(label.as_deref().unwrap_or("Diff"), focused);
        let mut position = Vec::new();
        if let Some(key) = self.diff.status_key() {
            position.push(if key.staged { "staged" } else { "unstaged" }.to_owned());
        } else if let Some(ReviewPath::Commit { id, .. }) = &path {
            position.push(id.chars().take(8).collect());
        }
        let loaded = self.diff.loaded();
        if let Some(loaded) = loaded {
            let diff = &loaded.file;
            pane = pane.detail_spans(change_counts(diff));
            let hunks = diff.hunks.len();
            if hunks > 1 {
                let current = diff
                    .lines_with_hunk()
                    .nth(self.diff.selected)
                    .map_or(0, |(_, hunk)| hunk);
                position.push(format!("hunk {} of {hunks}", current + 1));
            }
        }
        let inner = pane.right(position.join(" · ")).render(frame, area);
        let rows = if let (Some(loaded), Some(path)) = (loaded, &path) {
            self.annotated_diff_rows(DiffProjection {
                diff: &loaded.file,
                path,
                syntax: &loaded.syntax,
                emphasis: &loaded.emphasis,
                selected: self.diff.selected,
                horizontal: self.diff.horizontal as usize,
                visual: self.diff.visual_anchor,
                focused,
                width: inner.width as usize,
                height: inner.height as usize,
            })
        } else {
            let mut rows = notes::RowProjection::new(inner.height as usize);
            rows.focus_here(0);
            if let Some(path) = &path {
                for note in self.review.notes() {
                    if matches!(&note.target, Target::File { path: target } if target == path)
                        && self
                            .notes
                            .editor
                            .as_ref()
                            .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(
                            note,
                            inner.width as usize,
                            inner.height as usize,
                        ));
                    }
                }
                if let Some(editor) = &self.notes.editor
                    && editor.target.diff_path() == Some(path)
                {
                    rows.push_editor(editor, inner.width as usize, inner.height as usize);
                }
            }
            if rows.is_empty() {
                rows.push(widgets::empty_row(match self.diff.preview {
                    DiffPreview::LoadingStatus { .. } => "Loading diff…",
                    DiffPreview::UnavailableStatus(_) => "Diff unavailable",
                    _ => "Select a file to inspect its changes",
                }));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

/// `+added −deleted` for a diff pane title.
fn change_counts(diff: &FileDiff) -> Vec<Span<'static>> {
    let (mut added, mut deleted) = (0, 0);
    for line in diff.diff_lines() {
        match line.line_type {
            DiffLineType::Add => added += 1,
            DiffLineType::Delete => deleted += 1,
            DiffLineType::None | DiffLineType::Header => {}
        }
    }
    let palette = style::palette();
    let mut spans = Vec::new();
    if added > 0 {
        spans.push(Span::styled(
            format!("+{added}"),
            Style::default().fg(palette.added),
        ));
    }
    if deleted > 0 {
        if !spans.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(
            format!("−{deleted}"),
            Style::default().fg(palette.deleted),
        ));
    }
    spans
}

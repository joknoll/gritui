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
use unicode_width::UnicodeWidthChar;

pub(in crate::app) fn prepare_emphasis(diff: &FileDiff) -> Vec<Vec<(usize, usize)>> {
    let mut result = Vec::new();
    for hunk in &diff.hunks {
        let start = result.len();
        result.extend(std::iter::repeat_with(Vec::new).take(hunk.lines.len()));
        let Some(mut slots) = result.get_mut(start..) else {
            break;
        };
        let mut deletions = None;
        // Pair adjacent deletion and addition runs within a hunk, leaving one slot per row.
        for run in hunk.lines.chunk_by(|a, b| a.line_type == b.line_type) {
            let (Some(first), Some(run_ranges)) = (run.first(), slots.split_off_mut(..run.len()))
            else {
                break;
            };
            let entries = run.iter().zip(run_ranges);
            match first.line_type {
                DiffLineType::Delete => deletions = Some(entries),
                DiffLineType::Add => {
                    if let Some(deletions) = deletions.take() {
                        for ((old, deleted), (new, added)) in deletions.zip(entries) {
                            (*deleted, *added) =
                                changed_word_ranges(&old.content, &new.content).unwrap_or_default();
                        }
                    }
                }
                DiffLineType::Header | DiffLineType::None => deletions = None,
            }
        }
    }
    result
}

type WordRanges = Vec<(usize, usize)>;

fn changed_word_ranges(old: &str, new: &str) -> Option<(WordRanges, WordRanges)> {
    const SIMILARITY_DENOMINATOR: usize = 5;
    let diff = TextDiff::configure().diff_words(old, new);
    let (mut deleted, mut added) = (Vec::new(), Vec::new());
    let (mut old_at, mut new_at, mut unchanged) = (0_usize, 0_usize, 0_usize);
    for change in diff.iter_all_changes() {
        let value = change.value();
        match change.tag() {
            ChangeTag::Equal => {
                unchanged = unchanged.checked_add(value.trim().len())?;
                old_at = old_at.checked_add(value.len())?;
                new_at = new_at.checked_add(value.len())?;
            }
            ChangeTag::Delete => {
                let end = old_at.checked_add(value.len())?;
                deleted.push((old_at, end));
                old_at = end;
            }
            ChangeTag::Insert => {
                let end = new_at.checked_add(value.len())?;
                added.push((new_at, end));
                new_at = end;
            }
        }
    }
    let total = old.trim().len().max(new.trim().len());
    if total == 0 || unchanged < total.div_ceil(SIMILARITY_DENOMINATOR) {
        None
    } else {
        Some((deleted, added))
    }
}

fn hunk_header_line(content: &str, width: usize, selected: bool) -> Line<'_> {
    let palette = style::palette();
    let base = Style::default().bg(if selected {
        palette.selection
    } else {
        palette.surface
    });
    let gutter = "           ";
    let mut spans = vec![Span::styled(gutter, base)];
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
    if let Some(room) = width.checked_sub(gutter.len())
        && let Some(padding) =
            room.checked_sub(content.trim_end_matches(['\r', '\n']).chars().count())
        && padding > 0
    {
        spans.push(Span::styled(" ".repeat(padding), base));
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
    let gutter_width = gutter.len();
    let mut spans = vec![Span::styled(gutter, gutter_style)];
    let Some(code_width) = width.checked_sub(gutter_width).filter(|&room| room > 0) else {
        return Line::from(spans);
    };

    let content = line.content.as_ref();
    let mut cuts = vec![0, content.len()];
    cuts.extend(syntax.iter().flat_map(|span| [span.start, span.end]));
    cuts.extend(emphasis.iter().copied().flat_map(<[usize; 2]>::from));
    cuts.retain(|offset| *offset <= content.len() && content.is_char_boundary(*offset));
    cuts.sort_unstable();
    cuts.dedup();
    let content_spans = cuts.array_windows().filter_map(|&[start, end]| {
        let fragment = content.get(start..end)?;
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
                    DiffLineType::Header | DiffLineType::None => background,
                })
                .add_modifier(Modifier::BOLD);
        }
        Some(Span::styled(fragment, style))
    });
    let visible = clip_spans(content_spans, horizontal, code_width);
    let used = visible.iter().map(Span::width).sum::<usize>();
    spans.extend(visible);
    if let Some(padding) = code_width.checked_sub(used)
        && padding > 0
    {
        spans.push(Span::styled(
            " ".repeat(padding),
            Style::default().bg(background),
        ));
    }
    Line::from(spans)
}

fn clip_spans<'a>(
    spans: impl IntoIterator<Item = Span<'a>>,
    mut skip: usize,
    mut remaining: usize,
) -> Vec<Span<'a>> {
    let mut result = Vec::new();
    if remaining == 0 {
        return result;
    }
    for span in spans {
        let mut text = String::new();
        for character in span.content.chars() {
            let columns = UnicodeWidthChar::width(character).unwrap_or(0);
            if let Some(after) = skip.checked_sub(columns) {
                skip = after;
                continue;
            }
            // A wide character intersecting the left edge leaves one styled blank cell.
            let (character, columns) = if skip > 0 {
                skip = 0;
                (' ', 1)
            } else {
                (character, columns)
            };
            let Some(after) = remaining.checked_sub(columns) else {
                break;
            };
            text.push(character);
            remaining = after;
            if remaining == 0 {
                break;
            }
        }
        if !text.is_empty() {
            result.push(Span::styled(text, span.style));
        }
        if remaining == 0 {
            break;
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
                    .and_then(|(_, hunk)| hunk.checked_add(1))
                    .unwrap_or(1);
                position.push(format!("hunk {current} of {hunks}"));
            }
        }
        let inner = pane.right(position.join(" · ")).render(frame, area);
        let (width, height) = (usize::from(inner.width), usize::from(inner.height));
        let rows = if let (Some(loaded), Some(path)) = (loaded, &path) {
            self.annotated_diff_rows(DiffProjection {
                diff: &loaded.file,
                path,
                syntax: &loaded.syntax,
                emphasis: &loaded.emphasis,
                selected: self.diff.selected,
                horizontal: usize::from(self.diff.horizontal),
                visual: self.diff.visual_anchor,
                focused,
                width,
                height,
            })
        } else {
            let mut rows = notes::RowProjection::new(height);
            rows.focus_here(0);
            if let Some(path) = &path {
                for note in self.review.notes() {
                    if matches!(&note.target, Target::File { path: target } if target == path)
                        && self
                            .foreground
                            .note_editor()
                            .is_none_or(|editor| editor.id != Some(note.id))
                    {
                        rows.extend(note_lines(note, width, height));
                    }
                }
                if let Some(editor) = self.foreground.note_editor()
                    && editor.target.diff_path() == Some(path)
                {
                    rows.push_editor(editor, width, height);
                }
            }
            if rows.is_empty() {
                rows.push(widgets::empty_row(match self.diff.preview {
                    DiffPreview::LoadingStatus { .. } => "Loading diff…",
                    DiffPreview::UnavailableStatus(_) => "Diff unavailable",
                    DiffPreview::Empty | DiffPreview::Loaded(_) => {
                        "Select a file to inspect its changes"
                    }
                }));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

/// `+added −deleted` for a diff pane title.
fn change_counts(diff: &FileDiff) -> Vec<Span<'static>> {
    let (mut added, mut deleted) = (0_usize, 0_usize);
    for line in diff.diff_lines() {
        let count = match line.line_type {
            DiffLineType::Add => &mut added,
            DiffLineType::Delete => &mut deleted,
            DiffLineType::None | DiffLineType::Header => continue,
        };
        *count = count
            .checked_add(1)
            .expect("the count fits in the number of lines");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::Hunk;

    fn row(line_type: DiffLineType, content: &str) -> DiffLine {
        DiffLine {
            line_type,
            content: content.into(),
            ..DiffLine::default()
        }
    }

    #[test]
    fn emphasis_pairs_adjacent_runs_within_each_hunk() {
        use DiffLineType::{Add, Delete, Header, None};

        let diff = FileDiff {
            hunks: vec![
                Hunk {
                    header_hash: 0,
                    lines: vec![
                        row(Header, "hunk"),
                        row(Delete, "café = old\r\n"),
                        row(Delete, "café = extra"),
                        row(Add, "café = 新\r\n"),
                        row(None, "context"),
                        row(Delete, "café = last"),
                    ],
                },
                Hunk {
                    header_hash: 1,
                    lines: vec![
                        row(Add, "café = first"),
                        row(Delete, "one two"),
                        row(Add, "新 規"),
                    ],
                },
            ],
            ..FileDiff::default()
        };
        assert_eq!(
            prepare_emphasis(&diff),
            [
                vec![],
                vec![(8, 11)],
                vec![],
                vec![(8, 11)],
                vec![],
                vec![],
                vec![],
                vec![],
                vec![]
            ]
        );
    }

    #[test]
    fn diff_clipping_preserves_the_gutter_and_word_styles() {
        let diff = row(DiffLineType::Add, "界é z\r\n");
        let syntax = [StyledSpan {
            start: 0,
            end: 5,
            style: SyntaxStyle {
                italic: true,
                ..SyntaxStyle::default()
            },
        }];
        let line = diff_line(&diff, &syntax, &[(3, 5)], 15, 1, true);
        let [gutter, clipped, emphasized, plain] = line.spans.as_slice() else {
            panic!("expected a gutter and three visible spans: {line:?}");
        };
        assert_eq!(gutter.content, "           ");
        assert_eq!(clipped.content, " ");
        assert_eq!(clipped.style.bg, Some(style::palette().selection));
        assert_eq!(emphasized.content, "é");
        assert_eq!(emphasized.style.bg, Some(style::palette().added_word));
        assert!(
            emphasized
                .style
                .add_modifier
                .contains(Modifier::BOLD | Modifier::ITALIC)
        );
        assert_eq!(plain.content, " z");
        assert_eq!(
            diff_line(&diff, &syntax, &[], 10, 0, true).spans.as_slice(),
            std::slice::from_ref(gutter)
        );
    }

    #[test]
    fn hunk_header_preserves_crlf_tokens_and_padding() {
        let line = hunk_header_line("@@ -1 +1 @@ 界\r\n", 26, true);
        assert_eq!(
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>(),
            ["           ", "@@ ", "-1 ", "+1 ", "@@ ", "界\r\n", "  "]
        );
    }
}

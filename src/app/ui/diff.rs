use super::notes::{self, DiffProjection, card::note_lines};
use crate::app::diff::DiffPreview;
use crate::app::{
    App, View,
    history::HistoryFocus,
    review::{ReviewPath, Target},
    status::Focus,
    ui::{
        style::Palette,
        widgets::{self, Pane},
    },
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

fn hunk_header_line<'a>(
    content: &'a str,
    width: usize,
    selected: bool,
    palette: &Palette,
) -> Line<'a> {
    let base = Style::default().bg(if selected {
        palette.selection
    } else {
        palette.surface
    });
    let gutter = "           ";
    let mut tokens = Vec::new();
    let mut end = 0_usize;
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
        end = end.saturating_add(token.len());
        tokens.push((end, style));
    }
    let room = width.saturating_sub(gutter.len());
    let visible = widgets::code_spans(content, 0, room, |byte| {
        tokens
            .iter()
            .find(|(end, _)| byte < *end)
            .map_or(base, |&(_, style)| style)
    });
    let used = visible.iter().map(Span::width).sum::<usize>();
    let mut spans = vec![Span::styled(gutter, base)];
    spans.extend(visible);
    if let Some(padding) = room.checked_sub(used)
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
    palette: &Palette,
) -> Line<'a> {
    if line.line_type == DiffLineType::Header {
        return hunk_header_line(&line.content, width, selected, palette);
    }
    let old = line
        .position
        .old_lineno
        .map_or(String::new(), |number| number.to_string());
    let new = line
        .position
        .new_lineno
        .map_or(String::new(), |number| number.to_string());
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

    let style = |byte: usize| {
        let mut style = syntax
            .iter()
            .find(|span| span.start <= byte && byte < span.end)
            .map_or_else(
                || Style::default().bg(background),
                |span| syntax_style(span.style, background, palette),
            );
        if emphasis.iter().any(|&(from, to)| from <= byte && byte < to) {
            style = style
                .bg(match line.line_type {
                    DiffLineType::Add => palette.added_word,
                    DiffLineType::Delete => palette.deleted_word,
                    DiffLineType::Header | DiffLineType::None => background,
                })
                .add_modifier(Modifier::BOLD);
        }
        style
    };
    let visible = widgets::code_spans(&line.content, horizontal, code_width, style);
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

pub(in crate::app) fn syntax_style(
    style: SyntaxStyle,
    background: Color,
    palette: &Palette,
) -> Style {
    let mut out = Style::default().bg(background);
    if let Some(foreground) = style.foreground {
        out = out.fg(palette.syntax(foreground));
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
    pub(in crate::app) fn draw_diff(&self, frame: &mut Frame, area: Rect, palette: &Palette) {
        let focused = self.view == View::History && self.history.detail.focus == HistoryFocus::Diff
            || self.view == View::Status && self.status.focus == Focus::Diff;
        let path = self.diff.review_path();
        let label = path
            .as_ref()
            .map(|path| crate::paths::stored_path_label(path.path()));
        let mut pane = Pane::new(palette, label.as_deref().unwrap_or("Diff"), focused);
        let mut position = Vec::new();
        if let Some(key) = self.diff.status_key() {
            position.push(if key.staged { "staged" } else { "unstaged" }.to_owned());
        } else if let Some(ReviewPath::Commit { id, .. }) = &path {
            position.push(id.chars().take(8).collect());
        }
        let loaded = self.diff.loaded();
        if let Some(loaded) = loaded {
            let diff = &loaded.file;
            pane = pane.detail_spans(change_counts(diff, palette));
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
            self.annotated_diff_rows(
                DiffProjection {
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
                },
                palette,
            )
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
                        rows.extend(note_lines(note, width, height, palette));
                    }
                }
                if let Some(editor) = self.foreground.note_editor()
                    && editor.target.diff_path() == Some(path)
                {
                    rows.push_editor(editor, width, height, palette);
                }
            }
            if rows.is_empty() {
                rows.push(widgets::empty_row(
                    palette,
                    match self.diff.preview {
                        DiffPreview::LoadingStatus { .. } => "Loading diff…",
                        DiffPreview::UnavailableStatus(_) => "Diff unavailable",
                        DiffPreview::Empty | DiffPreview::Loaded(_) => {
                            "Select a file to inspect its changes"
                        }
                    },
                ));
            }
            rows.finish()
        };
        frame.render_widget(Paragraph::new(rows), inner);
    }
}

/// `+added −deleted` for diff pane title.
fn change_counts(diff: &FileDiff, palette: &Palette) -> Vec<Span<'static>> {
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

    fn row(line_type: DiffLineType, content: &str) -> DiffLine {
        DiffLine {
            line_type,
            content: content.into(),
            ..DiffLine::default()
        }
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
        let palette = Palette::for_test();
        let line = diff_line(&diff, &syntax, &[(3, 5)], 15, 1, true, &palette);
        let [gutter, clipped, emphasized, plain] = line.spans.as_slice() else {
            panic!("expected a gutter and three visible spans: {line:?}");
        };
        assert_eq!(gutter.content, "           ");
        assert_eq!(clipped.content, " ");
        assert_eq!(clipped.style.bg, Some(palette.selection));
        assert_eq!(emphasized.content, "é");
        assert_eq!(emphasized.style.bg, Some(palette.added_word));
        assert!(
            emphasized
                .style
                .add_modifier
                .contains(Modifier::BOLD | Modifier::ITALIC)
        );
        assert_eq!(plain.content, " z");
        assert_eq!(
            diff_line(&diff, &syntax, &[], 10, 0, true, &palette)
                .spans
                .as_slice(),
            std::slice::from_ref(gutter)
        );
    }

    /// Line drawn into one-row buffer exactly `width` cells wide.
    fn drawn(line: Line<'_>, width: u16) -> ratatui::buffer::Buffer {
        let area = Rect::new(0, 0, width, 1);
        let mut buffer = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(Paragraph::new(line), area, &mut buffer);
        buffer
    }

    #[test]
    fn diff_lines_expand_tabs_and_drop_control_characters() {
        let palette = Palette::for_test();
        let tabbed = row(DiffLineType::Add, "\tif\u{1b}[2Jx\r\n");
        let spaced = row(DiffLineType::Add, "    if[2Jx\r\n");
        let syntax = [StyledSpan {
            start: 1,
            end: 3,
            style: SyntaxStyle {
                italic: true,
                ..SyntaxStyle::default()
            },
        }];
        for horizontal in 0..6 {
            let text = |line: &DiffLine, syntax| {
                let line = diff_line(line, syntax, &[(7, 8)], 21, horizontal, false, &palette);
                assert_eq!(line.width(), 21, "{line:?}");
                crate::app::tests::buffer_text(&drawn(line, 21))
            };
            assert_eq!(text(&tabbed, &syntax), text(&spaced, &[]), "{horizontal}");
        }
        let line = diff_line(&tabbed, &syntax, &[(7, 8)], 21, 0, false, &palette);
        let style_of = |content: &str| {
            line.spans
                .iter()
                .find(|span| span.content == content)
                .unwrap_or_else(|| panic!("no {content:?} span in {line:?}"))
                .style
        };
        assert!(style_of("if").add_modifier.contains(Modifier::ITALIC));
        assert_eq!(style_of("x").bg, Some(palette.added_word));
        assert!(
            line.spans
                .iter()
                .all(|span| !span.content.contains(['\u{1b}', '\r']))
        );
    }

    #[test]
    fn crlf_diff_lines_fill_their_width() {
        let palette = Palette::for_test();
        let diff = row(DiffLineType::Add, "ab\r\n");
        let line = diff_line(&diff, &[], &[], 15, 0, false, &palette);
        assert_eq!(line.width(), 15, "{line:?}");
        let buffer = drawn(line, 15);
        assert_eq!(crate::app::tests::buffer_text(&buffer), "           ab  ");
        let last = buffer.cell((14, 0)).expect("cell is inside the line");
        assert_eq!(last.bg, palette.added_fill);
    }

    #[test]
    fn hunk_headers_expand_tabs_and_drop_control_characters() {
        let palette = Palette::for_test();
        let line = hunk_header_line("@@ -1 +1 @@\tfn\u{7} main\r\n", 30, false, &palette);
        assert_eq!(line.width(), 30, "{line:?}");
        assert_eq!(
            crate::app::tests::buffer_text(&drawn(line, 30)),
            "           @@ -1 +1 @@ fn main"
        );
        let narrow = hunk_header_line("@@ -1 +1 @@\tfn main", 16, false, &palette);
        assert_eq!(narrow.width(), 16, "{narrow:?}");
    }

    #[test]
    fn hunk_header_fills_its_width_around_wide_characters() {
        let line = hunk_header_line("@@ -1 +1 @@ 界\r\n", 26, true, &Palette::for_test());
        assert_eq!(
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<Vec<_>>(),
            ["           ", "@@ ", "-1 ", "+1 ", "@@ ", "界", " "]
        );
        assert_eq!(line.width(), 26);
    }
}

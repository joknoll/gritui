mod highlighter {
    use arborium::advanced::Span;

    use crate::highlight::{SyntaxStyle, highlighter::*, theme::Theme};

    fn capture(start: u32, end: u32, name: &str, pattern_index: u32) -> Span {
        Span {
            start,
            end,
            capture: name.into(),
            pattern_index,
        }
    }

    #[test]
    fn invalid_arborium_spans_do_not_change_valid_highlighting() {
        let theme = Theme::embedded_dark_plus();
        let spans = [
            capture(1, 7, "variable", 0),
            capture(2, 7, "string", 1), // Start inside é.
            capture(1, 6, "string", 1), // End inside 🦀.
            capture(3, 3, "string", 1),
            capture(7, 1, "string", 1),
            capture(0, 9, "string", 1),
            capture(9, u32::MAX, "string", 1),
        ];
        assert_eq!(
            flatten("aé🦀z", &spans, &theme),
            vec![(1, 7, theme.resolve("variable"))]
        );
    }

    #[test]
    fn overlays_keep_capture_order_and_merge_adjacent_equal_styles() {
        let theme = Theme::embedded_dark_plus();
        let spans = [
            capture(2, 5, "string.regex", 1),
            capture(2, 5, "keyword", 0),
            capture(0, 4, "markup.italic", 0),
            capture(0, 12, "string", 0),
            capture(4, 6, "markup.bold", 0),
            capture(6, 7, "unknown.capture", 0),
        ];
        let string = theme.resolve("string");
        let regex = theme.resolve("string.regexp");
        let italic = |style| SyntaxStyle {
            italic: true,
            ..style
        };
        let bold = |style| SyntaxStyle {
            bold: true,
            ..style
        };
        assert_eq!(
            flatten("éabcde\r\nλ\n", &spans, &theme),
            vec![
                (0, 2, italic(string)),
                (2, 4, italic(regex)),
                (4, 5, bold(regex)),
                (5, 6, bold(string)),
                (6, 12, string),
            ]
        );
    }

    #[test]
    fn converts_byte_ranges_to_lines() {
        let style = SyntaxStyle {
            bold: true,
            ..SyntaxStyle::default()
        };
        for (source, (start, end), count, expected) in [
            ("", (0, 0), 1, vec![]),
            ("ab\ncd", (1, 4), 2, vec![(0, 1, 2), (1, 0, 1)]),
            ("ab\r\ncd", (0, 6), 2, vec![(0, 0, 2), (1, 0, 2)]),
            ("é\r\n\r\n🦀\n", (0, 11), 4, vec![(0, 0, 2), (2, 0, 4)]),
            ("é\r\n🦀", (3, 8), 2, vec![(1, 0, 4)]),
            ("ab\r\ncd", (1, 3), 2, vec![(0, 1, 2)]),
            ("é\rX", (0, 3), 1, vec![(0, 0, 2)]),
            ("é\rX", (0, 4), 1, vec![(0, 0, 4)]),
        ] {
            let lines = to_lines(source, vec![(start, end, style)]);
            assert_eq!(lines.len(), count, "{source:?}");
            let actual: Vec<_> = lines
                .iter()
                .enumerate()
                .flat_map(|(line, spans)| {
                    spans.iter().map(move |span| (line, span.start, span.end))
                })
                .collect();
            assert_eq!(actual, expected, "{source:?}: {start}..{end}");
            assert!(lines.iter().flatten().all(|span| span.style == style));
        }
    }

    #[test]
    fn line_splitting_skips_malformed_ranges_without_losing_valid_ones() {
        let style = SyntaxStyle {
            bold: true,
            ..SyntaxStyle::default()
        };
        let ranges = [(1, 8), (0, 6), (8, 0), (0, usize::MAX), (4, 4), (4, 8)]
            .into_iter()
            .map(|(start, end)| (start, end, style))
            .collect();
        let lines = to_lines("é\r\n🦀", ranges);
        let spans: Vec<Vec<_>> = lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|span| (span.start, span.end, span.style))
                    .collect()
            })
            .collect();
        assert_eq!(spans, vec![vec![], vec![(0, 4, style)]]);
    }
}

mod theme {
    use crate::highlight::{SyntaxStyle, theme::*};

    fn parse_theme(source: &str) -> Theme {
        match toml::from_str(source) {
            Ok(table) => Theme::from_table(&table),
            Err(error) => panic!("invalid test theme: {error}"),
        }
    }

    #[test]
    fn resolution_preserves_foreground_modifiers_and_ignores_background() {
        let theme = parse_theme(
            r##"
    scope = { fg = "base", modifiers = ["italic"] }
    "scope.inner" = { fg = "#010203", bg = "#ffffff", modifiers = ["bold", "dim", "crossed_out", "underlined"] }
    "scope.no-color" = { bg = "red" }
    "périphérie" = "red"
    [palette]
    base = "#040506"
    "##,
        );
        let outer = theme.resolve("scope.other");
        assert_eq!(outer.foreground, Some((4, 5, 6)));
        assert!(outer.italic);
        let inner = theme.resolve("scope.inner.deep");
        assert_eq!(inner.foreground, Some((1, 2, 3)));
        assert!(inner.bold && inner.dim && inner.crossed_out && inner.underline);
        assert_eq!(theme.resolve("scope.no-color"), outer);
        assert_eq!(
            theme.resolve("périphérie.foncé").foreground,
            Some((205, 0, 0))
        );
    }

    #[test]
    fn hex_colors_parse_legacy_channels_without_slicing_unicode() {
        let theme = parse_theme(
            r##"
    short = "#fA0"
    long = "#a10BfF"
    empty = "#"
    wrong_length = "#1234"
    invalid_digit = "#12z456"
    signed = "#+12345"
    multibyte_short = "#éa"
    multibyte_long = "#aébcd"
    invalid_alias = { fg = "invalid", modifiers = ["bold"] }
    [palette]
    invalid = "#abcéz"
    "##,
        );
        assert_eq!(theme.resolve("short").foreground, Some((255, 170, 0)));
        assert_eq!(theme.resolve("long").foreground, Some((161, 11, 255)));
        assert_eq!(theme.resolve("signed").foreground, Some((1, 35, 69)));
        for scope in [
            "empty",
            "wrong_length",
            "invalid_digit",
            "multibyte_short",
            "multibyte_long",
        ] {
            assert_eq!(theme.resolve(scope), SyntaxStyle::default(), "{scope}");
        }
        assert_eq!(
            theme.resolve("invalid_alias"),
            SyntaxStyle {
                bold: true,
                ..SyntaxStyle::default()
            }
        );
    }

    #[test]
    fn embedded_theme_parses_and_keeps_dark_plus_interface_colors() {
        let theme = Theme::embedded_dark_plus();
        assert_eq!(theme.resolve("ui.background"), SyntaxStyle::default());
        assert_eq!(theme.resolve("rainbow"), SyntaxStyle::default());
        let colors = theme.interface_colors();
        assert_eq!(colors.accent, (86, 156, 214));
        assert_eq!(colors.added, (72, 126, 2));
        assert_eq!(colors.deleted, (241, 76, 76));
        assert_eq!(colors.comment, (197, 134, 192));
        assert_eq!(colors.attention, (215, 186, 125));
        assert_eq!(
            colors.lanes,
            [
                (86, 156, 214),
                (106, 153, 85),
                (206, 145, 120),
                (220, 220, 170),
                (197, 134, 192),
                (79, 193, 255)
            ]
        );
    }
}

mod languages {
    use crate::highlight::languages::*;
    use std::path::Path;

    #[test]
    fn detection_uses_extension_then_file_name_then_shebang() {
        for (path, source, expected) in [
            ("src/main.rs", "", Some("rust")),
            ("Makefile", "", Some("make")),
            ("justfile", "", Some("just")),
            ("Dockerfile", "", Some("dockerfile")),
            ("bin/tool", "#!/usr/bin/env -S python3 -u\n", Some("python")),
            ("bin/run", "#!/bin/bash\n", Some("bash")),
            ("notes", "plain text\n", None),
            ("archive.unknown", "", None),
        ] {
            assert_eq!(language_for(Path::new(path), source), expected, "{path}");
        }
    }

    #[test]
    fn query_additions_compile_and_theme_scopes_use_helix_names() {
        let store = grammar_store();
        assert!(store.get("rust").is_some() && store.get("python").is_some());
        assert_eq!(theme_scope("@property"), "variable.other.member");
        assert_eq!(theme_scope("text.title"), "markup.heading");
        assert_eq!(
            theme_scope("keyword.control.import"),
            "keyword.control.import"
        );
    }
}

mod highlighting {
    use crate::highlight::{SyntaxHighlighter, theme::Theme};
    use std::path::Path;

    #[test]
    fn rust_control_flow_and_variables_take_dark_plus_colors() {
        let source = "fn main() {\r\n    let café = 42;\r\n    if café > 1 { return; }\r\n}\r\n";
        let Some(lines) = SyntaxHighlighter::new().highlight_file(Path::new("main.rs"), source)
        else {
            panic!("Rust should highlight");
        };
        assert_eq!(lines.len(), 5);
        for (text, spans) in source.split('\n').zip(&lines) {
            let text = text.strip_suffix('\r').unwrap_or(text);
            for span in spans {
                assert!(span.start < span.end && text.get(span.start..span.end).is_some());
            }
        }
        let theme = Theme::embedded_dark_plus();
        let color = |line: usize, text: &str| {
            let start = source.lines().nth(line)?.find(text)?;
            lines
                .get(line)?
                .iter()
                .find(|span| span.start <= start && start < span.end)
                .and_then(|span| span.style.foreground)
        };
        assert_eq!(color(1, "café"), theme.resolve("variable").foreground);
        assert_eq!(color(1, "42"), theme.resolve("constant.numeric").foreground);
        assert_eq!(color(2, "if"), theme.resolve("keyword.control").foreground);
        assert_eq!(color(0, "fn"), theme.resolve("keyword").foreground);
    }

    #[test]
    fn unknown_files_stay_plain() {
        assert!(
            SyntaxHighlighter::new()
                .highlight_file(Path::new("notes.txt"), "plain")
                .is_none()
        );
    }
}

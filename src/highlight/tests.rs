mod highlighter {
    use crate::highlight::{SyntaxStyle, highlighter::*};

    #[test]
    fn converts_byte_ranges_to_lines() {
        let style = SyntaxStyle {
            bold: true,
            ..SyntaxStyle::default()
        };
        for (source, range, expected) in [
            ("ab\ncd", (1, 4), vec![(0, 1, 2), (1, 0, 1)]),
            ("ab\r\ncd", (0, 6), vec![(0, 0, 2), (1, 0, 2)]),
            ("éx", (0, 3), vec![(0, 0, 3)]),
        ] {
            let lines = to_lines(source, vec![(range.0, range.1, style)]);
            let actual: Vec<_> = lines
                .iter()
                .enumerate()
                .flat_map(|(line, spans)| {
                    spans.iter().map(move |span| (line, span.start, span.end))
                })
                .collect();
            assert_eq!(actual, expected);
            assert!(lines.iter().flatten().all(|span| span.style.bold));
        }
    }
}

mod theme {
    use crate::highlight::{SyntaxStyle, theme::*};
    use toml::Value;

    #[test]
    fn resolution_preserves_foreground_modifiers_and_ignores_background() {
        let value: Value = toml::from_str(r##"
    scope = { fg = "base", modifiers = ["italic"] }
    "scope.inner" = { fg = "#010203", bg = "#ffffff", modifiers = ["bold", "dim", "crossed_out", "underlined"] }
    [palette]
    base = "#040506"
    "##).unwrap();
        let theme = Theme::from_table(value.as_table().unwrap());
        assert_eq!(theme.resolve("scope.other").foreground, Some((4, 5, 6)));
        let inner = theme.resolve("scope.inner.deep");
        assert_eq!(inner.foreground, Some((1, 2, 3)));
        assert!(inner.bold && inner.dim && inner.crossed_out && inner.underline);
        assert_eq!(
            Theme::embedded_dark_plus().resolve("ui.background"),
            SyntaxStyle::default()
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
        let source = "fn main() {\n    let answer = 42;\n    if answer > 1 { return; }\n}\n";
        let lines = SyntaxHighlighter::new()
            .highlight_file(Path::new("main.rs"), source)
            .unwrap()
            .unwrap();
        let theme = Theme::embedded_dark_plus();
        let color = |line: usize, text: &str| {
            let start = source.lines().nth(line).unwrap().find(text).unwrap();
            lines[line]
                .iter()
                .find(|span| span.start <= start && start < span.end)
                .and_then(|span| span.style.foreground)
        };
        assert_eq!(color(1, "answer"), theme.resolve("variable").foreground);
        assert_eq!(color(1, "42"), theme.resolve("constant.numeric").foreground);
        assert_eq!(color(2, "if"), theme.resolve("keyword.control").foreground);
        assert_eq!(color(0, "fn"), theme.resolve("keyword").foreground);
    }

    #[test]
    fn unknown_files_stay_plain() {
        assert!(
            SyntaxHighlighter::new()
                .highlight_file(Path::new("notes.txt"), "plain")
                .unwrap()
                .is_none()
        );
    }
}

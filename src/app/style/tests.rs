use std::{fs, path::Path};

use ratatui::style::Color;

use super::{ColorLevel, Palette, TerminalColors, blend, contrast, nearest_xterm, readable};
use crate::highlight::theme_colors;

#[test]
fn theme_colours_are_lifted_until_they_read_on_the_background() {
    let background = (30, 30, 30);
    let dark_green = (40, 60, 20);
    let lifted = readable(dark_green, (212, 212, 212), background);
    assert!(contrast(lifted, background) >= 3.0);
    let already_readable = (78, 201, 176);
    assert_eq!(
        readable(already_readable, (212, 212, 212), background),
        already_readable
    );
}

#[test]
fn a_light_terminal_gets_light_tints() {
    let palette = Palette::new(
        TerminalColors {
            foreground: Some((20, 20, 20)),
            background: Some((250, 250, 250)),
            level: ColorLevel::TrueColor,
        },
        &theme_colors(),
    );
    let Color::Rgb(r, g, b) = palette.selection else {
        panic!("truecolor selection");
    };
    assert!(r > 200 && g > 200 && b > 200, "{:?}", palette.selection);
    let Color::Rgb(r, g, b) = palette.accent else {
        panic!("truecolor accent");
    };
    assert!(contrast((r, g, b), (250, 250, 250)) >= 3.0);
}

#[test]
fn reduced_terminals_get_palette_colours() {
    assert_eq!(nearest_xterm((255, 0, 0)), 196);
    assert_eq!(nearest_xterm((128, 128, 128)), 244);
    let palette = Palette::new(
        TerminalColors {
            level: ColorLevel::Ansi256,
            ..TerminalColors::default()
        },
        &theme_colors(),
    );
    assert!(matches!(palette.muted, Color::Indexed(_)));
    let palette = Palette::new(
        TerminalColors {
            level: ColorLevel::Ansi16,
            ..TerminalColors::default()
        },
        &theme_colors(),
    );
    assert_eq!(palette.surface, Color::Reset);
}

#[test]
fn colour_level_follows_the_environment() {
    assert_eq!(
        ColorLevel::detect(Some("truecolor"), Some("xterm-256color")),
        ColorLevel::TrueColor
    );
    assert_eq!(
        ColorLevel::detect(None, Some("xterm-256color")),
        ColorLevel::Ansi256
    );
    assert_eq!(ColorLevel::detect(None, Some("xterm")), ColorLevel::Ansi16);
    assert_eq!(blend((200, 100, 0), (0, 0, 0), 500), (100, 50, 0));
}

/// Views name roles; only this module turns them into colours.
#[test]
fn no_view_picks_its_own_colour() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app");
    let mut offenders = Vec::new();
    let mut pending = vec![app];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("listing src/app") {
            let path = entry.expect("reading src/app entry").path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if path.is_dir() {
                if name != "tests" && name != "style" {
                    pending.push(path);
                }
                continue;
            }
            if name == "style.rs"
                || name == "tests.rs"
                || path.extension().is_none_or(|extension| extension != "rs")
            {
                continue;
            }
            let text = fs::read_to_string(&path).expect("reading source");
            for (index, line) in text.lines().enumerate() {
                let literal = line
                    .match_indices("Color::")
                    .any(|(at, _)| !line[at..].starts_with("Color::Reset"));
                if literal {
                    offenders.push(format!("{}:{}", path.display(), index + 1));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "literal colours: {offenders:#?}");
}

use std::{fs, path::Path, time::Duration};

use ratatui::style::{Color, Modifier};

use super::{
    ColorLevel, Palette, TerminalColors, blend, contrast, nearest_xterm, readable, shimmer, spinner,
};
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
    assert_eq!(nearest_xterm((0, 0, 0)), 16);
    assert_eq!(nearest_xterm((255, 255, 255)), 231);
    assert_eq!(nearest_xterm((0, 95, 155)), 24); // lower cube step wins the tie
    assert_eq!(nearest_xterm((12, 12, 12)), 232);
    assert_eq!(nearest_xterm((13, 13, 13)), 233);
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

#[test]
fn blending_rounds_half_up_and_clamps_the_weight() {
    let color = (0, 255, 255);
    let base = (255, 0, 255);
    assert_eq!(blend(color, base, 0), base);
    assert_eq!(blend(color, base, 500), (128, 128, 255));
    assert_eq!(blend(color, base, u32::MAX), color);
}

#[test]
fn spinner_frames_repeat_every_eight_hundred_milliseconds() {
    let palette = Palette::for_test();
    let frames: String = (0..=800)
        .step_by(80)
        .map(|ms| spinner(&palette, Duration::from_millis(ms)).content)
        .collect();
    assert_eq!(frames, "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏⠋");
    assert_eq!(spinner(&palette, Duration::from_millis(79)).content, "⠋");
    assert_eq!(spinner(&palette, Duration::from_millis(799)).content, "⠏");
}

#[test]
fn shimmer_preserves_the_band_across_unicode_text_and_colour_levels() {
    let text = "aé界bc";
    let theme = theme_colors();
    let terminal = TerminalColors::default();
    let palette = Palette::new(terminal, &theme);
    let elapsed = Duration::from_millis(800);
    let spans = shimmer(&palette, text, elapsed);
    assert_eq!(
        spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>(),
        text
    );
    assert_eq!(spans, shimmer(&palette, text, Duration::from_millis(2800)));
    let colors: Vec<_> = spans.iter().map(|span| span.style.fg).collect();
    assert_eq!(
        colors,
        [48, 66, 121, 157, 212].map(|value| Some(Color::Rgb(value, value, value)))
    );
    assert!(
        spans
            .iter()
            .all(|span| span.style.add_modifier == Modifier::BOLD)
    );

    for level in [ColorLevel::Ansi256, ColorLevel::Ansi16] {
        let palette = Palette::new(TerminalColors { level, ..terminal }, &theme);
        let spans = shimmer(&palette, text, elapsed);
        let modifiers: Vec<_> = spans.iter().map(|span| span.style.add_modifier).collect();
        assert_eq!(
            modifiers,
            [
                Modifier::BOLD,
                Modifier::BOLD,
                Modifier::BOLD,
                Modifier::empty(),
                Modifier::DIM
            ]
        );
        assert!(spans.iter().all(|span| span.style.fg.is_none()));
    }
}

/// Views name roles; only this module turns them into colours.
#[test]
fn no_view_picks_its_own_colour() {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/ui");
    let mut offenders = Vec::new();
    let mut pending = vec![ui];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("listing src/app/ui") {
            let path = entry.expect("reading src/app/ui entry").path();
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
                    .split("Color::")
                    .skip(1)
                    .any(|variant| !variant.starts_with("Reset"));
                if literal {
                    offenders.push(format!("{}:{}", path.display(), index + 1));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "literal colours: {offenders:#?}");
}

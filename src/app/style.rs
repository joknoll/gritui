//! Every colour the interface paints. Views name a role; the role's colour comes from the
//! terminal's own foreground and background and from the syntax theme, so the interface
//! follows the terminal and matches the code it shows. No other module picks a colour.

use std::{sync::OnceLock, time::Duration};

use ratatui::{
    style::{Color, Modifier, Style},
    text::Span,
};

use crate::highlight::{Rgb, ThemeColors, theme_colors};

#[cfg(test)]
mod tests;

/// How many colours the terminal can show; blended colours are reduced to fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColorLevel {
    TrueColor,
    Ansi256,
    Ansi16,
}

impl ColorLevel {
    /// Reads the conventional `COLORTERM` and `TERM` values.
    pub(crate) fn detect(colorterm: Option<&str>, term: Option<&str>) -> Self {
        if matches!(colorterm, Some("truecolor" | "24bit")) {
            Self::TrueColor
        } else if term.is_some_and(|term| term.contains("256")) {
            Self::Ansi256
        } else {
            Self::Ansi16
        }
    }
}

/// What the runtime learned about the terminal; unknown colours assume a dark terminal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TerminalColors {
    pub(crate) foreground: Option<Rgb>,
    pub(crate) background: Option<Rgb>,
    pub(crate) level: ColorLevel,
}

impl Default for TerminalColors {
    fn default() -> Self {
        Self {
            foreground: None,
            background: None,
            level: ColorLevel::TrueColor,
        }
    }
}

const DARK_FOREGROUND: Rgb = (212, 212, 212);
const DARK_BACKGROUND: Rgb = (30, 30, 30);
/// Text roles keep at least this contrast with the background, as WCAG asks of large text.
const MIN_CONTRAST: f32 = 3.0;

pub(crate) struct Palette {
    /// Secondary text: details, line numbers, descriptions.
    pub(crate) muted: Color,
    /// Rules and separators.
    pub(crate) faint: Color,
    pub(crate) accent: Color,
    pub(crate) added: Color,
    pub(crate) deleted: Color,
    pub(crate) comment: Color,
    pub(crate) attention: Color,
    /// Background of the selected row.
    pub(crate) selection: Color,
    /// Background of sheets, hunk headers and comment blocks.
    pub(crate) surface: Color,
    pub(crate) added_fill: Color,
    pub(crate) deleted_fill: Color,
    pub(crate) added_word: Color,
    pub(crate) deleted_word: Color,
    pub(crate) lanes: [Color; 6],
    foreground: Rgb,
    background: Rgb,
    level: ColorLevel,
}

impl Palette {
    pub(crate) fn new(terminal: TerminalColors, theme: &ThemeColors) -> Self {
        let foreground = terminal.foreground.unwrap_or(DARK_FOREGROUND);
        let background = terminal.background.unwrap_or(DARK_BACKGROUND);
        let level = terminal.level;
        let light = luminance(background) > 0.5;
        let text = |rgb| reduce(readable(rgb, foreground, background), level);
        let tint = |rgb, alpha| match level {
            ColorLevel::Ansi16 => Color::Reset,
            _ => reduce(blend(rgb, background, alpha), level),
        };
        let (selection, surface) = if light { (100, 45) } else { (160, 70) };
        Self {
            muted: match level {
                ColorLevel::Ansi16 => Color::DarkGray,
                _ => reduce(blend(foreground, background, 580), level),
            },
            faint: match level {
                ColorLevel::Ansi16 => Color::DarkGray,
                _ => reduce(blend(foreground, background, 300), level),
            },
            accent: text(theme.accent),
            added: text(theme.added),
            deleted: text(theme.deleted),
            comment: text(theme.comment),
            attention: text(theme.attention),
            selection: match level {
                ColorLevel::Ansi16 => Color::DarkGray,
                _ => reduce(blend(foreground, background, selection), level),
            },
            surface: tint(foreground, surface),
            added_fill: tint(theme.added, 160),
            deleted_fill: tint(theme.deleted, 160),
            added_word: tint(theme.added, 340),
            deleted_word: tint(theme.deleted, 340),
            lanes: theme.lanes.map(text),
            foreground,
            background,
            level,
        }
    }

    /// A syntax colour, adjusted to stay readable on the terminal background.
    pub(crate) fn syntax(&self, rgb: Rgb) -> Color {
        reduce(readable(rgb, self.foreground, self.background), self.level)
    }

    /// Text drawn on an accent-coloured background.
    pub(crate) fn on_accent(&self) -> Color {
        reduce(self.background, self.level)
    }
}

static PALETTE: OnceLock<Palette> = OnceLock::new();

/// Sets the palette for the rest of the process; the runtime calls it before the first draw.
pub(crate) fn install(terminal: TerminalColors) {
    let _ = PALETTE.set(Palette::new(terminal, &theme_colors()));
}

pub(crate) fn palette() -> &'static Palette {
    PALETTE.get_or_init(|| Palette::new(TerminalColors::default(), &theme_colors()))
}

pub(crate) fn muted() -> Style {
    Style::default().fg(palette().muted)
}

pub(crate) fn faint() -> Style {
    Style::default().fg(palette().faint)
}

pub(crate) fn accent() -> Style {
    Style::default().fg(palette().accent)
}

/// The selected row of a list or of code.
pub(crate) fn selected() -> Style {
    Style::default().bg(palette().selection)
}

pub(crate) fn surface() -> Style {
    Style::default().bg(palette().surface)
}

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
/// One pass of the shimmer band across a label, as in Codex.
const SHIMMER_PERIOD_MS: u128 = 2000;
const SHIMMER_PADDING: usize = 10;
const SHIMMER_HALF_WIDTH: f32 = 5.0;

/// The spinner frame for work that has run for `elapsed`.
pub(crate) fn spinner(elapsed: Duration) -> Span<'static> {
    let frame = (elapsed.as_millis() / 80) % SPINNER.len() as u128;
    Span::styled(
        SPINNER[usize::try_from(frame).unwrap_or(0)].to_string(),
        accent(),
    )
}

/// A bold label with a band that sweeps across it every two seconds while work runs. The band
/// fades the text toward the background; without truecolour it steps through dim and bold.
pub(crate) fn shimmer(text: &str, elapsed: Duration) -> Vec<Span<'static>> {
    let palette = palette();
    let chars: Vec<char> = text.chars().collect();
    let period = chars.len() + SHIMMER_PADDING * 2;
    let phase = elapsed.as_millis() % SHIMMER_PERIOD_MS;
    let position = usize::try_from(phase * period as u128 / SHIMMER_PERIOD_MS).unwrap_or(0);
    chars
        .iter()
        .enumerate()
        .map(|(index, ch)| {
            let distance = (index + SHIMMER_PADDING).abs_diff(position);
            let band = u16::try_from(distance).map_or(0.0, |distance| {
                let distance = f32::from(distance);
                if distance <= SHIMMER_HALF_WIDTH {
                    f32::midpoint(
                        1.0,
                        (std::f32::consts::PI * distance / SHIMMER_HALF_WIDTH).cos(),
                    )
                } else {
                    0.0
                }
            });
            let style = if palette.level == ColorLevel::TrueColor {
                // Up to 90% of the way to the background at the band's centre.
                let fade = (0..=9u16)
                    .rev()
                    .find(|step| f32::from(*step) <= band * 9.0)
                    .map_or(0, |step| u32::from(step) * 100);
                Style::default()
                    .fg(reduce(
                        blend(palette.background, palette.foreground, fade),
                        palette.level,
                    ))
                    .add_modifier(Modifier::BOLD)
            } else if band < 0.2 {
                Style::default().add_modifier(Modifier::DIM)
            } else if band < 0.6 {
                Style::default()
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            Span::styled(ch.to_string(), style)
        })
        .collect()
}

/// Mixes `alpha` permille of `color` into `base`.
pub(super) fn blend(color: Rgb, base: Rgb, alpha: u32) -> Rgb {
    let alpha = alpha.min(1000);
    let mix = |a: u8, b: u8| {
        let value = (u32::from(a) * alpha + u32::from(b) * (1000 - alpha) + 500) / 1000;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    (
        mix(color.0, base.0),
        mix(color.1, base.1),
        mix(color.2, base.2),
    )
}

/// Relative luminance as WCAG defines it.
pub(super) fn luminance((r, g, b): Rgb) -> f32 {
    let channel = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

pub(super) fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Moves `color` toward the foreground until it reads on the background.
pub(super) fn readable(color: Rgb, foreground: Rgb, background: Rgb) -> Rgb {
    (0..=10)
        .map(|step| blend(foreground, color, step * 100))
        .find(|candidate| contrast(*candidate, background) >= MIN_CONTRAST)
        .unwrap_or(foreground)
}

fn reduce(rgb: Rgb, level: ColorLevel) -> Color {
    match level {
        ColorLevel::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
        ColorLevel::Ansi256 => Color::Indexed(nearest_xterm(rgb)),
        ColorLevel::Ansi16 => nearest_ansi(rgb),
    }
}

/// The closest entry of the xterm 6×6×6 cube or grey ramp; the first 16 vary by theme.
pub(super) fn nearest_xterm(rgb: Rgb) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let distance = |a: Rgb, b: Rgb| {
        let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
    };
    let step = |value: u8| {
        (0u8..6)
            .min_by_key(|&index| (i32::from(LEVELS[usize::from(index)]) - i32::from(value)).abs())
            .unwrap_or(0)
    };
    let (r, g, b) = (step(rgb.0), step(rgb.1), step(rgb.2));
    let cube = (
        LEVELS[usize::from(r)],
        LEVELS[usize::from(g)],
        LEVELS[usize::from(b)],
    );
    let cube_index = 16 + 36 * r + 6 * g + b;
    let average = (u16::from(rgb.0) + u16::from(rgb.1) + u16::from(rgb.2)) / 3;
    let grey_step = u8::try_from((average.saturating_sub(3) / 10).min(23)).unwrap_or(23);
    let grey = 8 + 10 * grey_step;
    if distance(rgb, (grey, grey, grey)) < distance(rgb, cube) {
        232 + grey_step
    } else {
        cube_index
    }
}

fn nearest_ansi(rgb: Rgb) -> Color {
    const ANSI: [(Color, Rgb); 16] = [
        (Color::Black, (0, 0, 0)),
        (Color::Red, (205, 0, 0)),
        (Color::Green, (0, 205, 0)),
        (Color::Yellow, (205, 205, 0)),
        (Color::Blue, (0, 0, 238)),
        (Color::Magenta, (205, 0, 205)),
        (Color::Cyan, (0, 205, 205)),
        (Color::Gray, (229, 229, 229)),
        (Color::DarkGray, (127, 127, 127)),
        (Color::LightRed, (255, 0, 0)),
        (Color::LightGreen, (0, 255, 0)),
        (Color::LightYellow, (255, 255, 0)),
        (Color::LightBlue, (92, 92, 255)),
        (Color::LightMagenta, (255, 0, 255)),
        (Color::LightCyan, (0, 255, 255)),
        (Color::White, (255, 255, 255)),
    ];
    let distance = |a: Rgb, b: Rgb| {
        let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
    };
    ANSI.iter()
        .min_by_key(|(_, candidate)| distance(rgb, *candidate))
        .map_or(Color::Reset, |(color, _)| *color)
}

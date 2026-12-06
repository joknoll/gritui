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
        let tint = |rgb, alpha, ansi16| match level {
            ColorLevel::Ansi16 => ansi16,
            ColorLevel::TrueColor | ColorLevel::Ansi256 => {
                reduce(blend(rgb, background, alpha), level)
            }
        };
        let fill = |rgb, alpha| tint(rgb, alpha, Color::Reset);
        let (selection, surface) = if light { (100, 45) } else { (160, 70) };
        Self {
            muted: tint(foreground, 580, Color::DarkGray),
            faint: tint(foreground, 300, Color::DarkGray),
            accent: text(theme.accent),
            added: text(theme.added),
            deleted: text(theme.deleted),
            comment: text(theme.comment),
            attention: text(theme.attention),
            selection: tint(foreground, selection, Color::DarkGray),
            surface: fill(foreground, surface),
            added_fill: fill(theme.added, 160),
            deleted_fill: fill(theme.deleted, 160),
            added_word: fill(theme.added, 340),
            deleted_word: fill(theme.deleted, 340),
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
    PALETTE.get_or_init(|| Palette::new(terminal, &theme_colors()));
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

/// One pass of the shimmer band across a label, as in Codex.
const SHIMMER_PERIOD_MS: u128 = 2000;
const SHIMMER_PADDING: u128 = 10;
const SHIMMER_HALF_WIDTH: f32 = 5.0;

/// The spinner frame for work that has run for `elapsed`.
pub(crate) fn spinner(elapsed: Duration) -> Span<'static> {
    let glyph = match (elapsed.as_millis() / 80) % 10 {
        0 => "⠋",
        1 => "⠙",
        2 => "⠹",
        3 => "⠸",
        4 => "⠼",
        5 => "⠴",
        6 => "⠦",
        7 => "⠧",
        8 => "⠇",
        _ => "⠏",
    };
    Span::styled(glyph, accent())
}

/// A bold label with a band that sweeps across it every two seconds while work runs. The band
/// fades the text toward the background; without truecolour it steps through dim and bold.
pub(crate) fn shimmer(text: &str, elapsed: Duration) -> Vec<Span<'static>> {
    shimmer_spans(text, elapsed, palette())
}

fn shimmer_spans(text: &str, elapsed: Duration, palette: &Palette) -> Vec<Span<'static>> {
    let phase = elapsed.as_millis() % SHIMMER_PERIOD_MS;
    // Keep the phase product wide before dividing, even for long labels.
    let position = u128::try_from(text.chars().count())
        .ok()
        .and_then(|count| count.checked_add(SHIMMER_PADDING * 2))
        .and_then(|period| phase.checked_mul(period))
        .map(|position| position / SHIMMER_PERIOD_MS);
    (SHIMMER_PADDING..)
        .zip(text.chars())
        .map(|(index, ch)| {
            let distance =
                position.and_then(|position| u16::try_from(index.abs_diff(position)).ok());
            let band = distance.map_or(0.0, |distance| {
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
                let fade = (0..=900u16)
                    .step_by(100)
                    .rev()
                    .find(|&fade| f32::from(fade / 100) <= band * 9.0)
                    .map_or(0, u32::from);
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
    let base_weight = 1000_u32.abs_diff(alpha);
    let mix = |a: u8, b: u8| {
        // Both weights sum to 1000, so the carry is zero and the rounded result fits a byte.
        let (base, _) = u32::from(b).carrying_mul_add(base_weight, 500, 0);
        let (total, _) = u32::from(a).carrying_mul_add(alpha, base, 0);
        u8::try_from(total / 1000).unwrap_or(u8::MAX)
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
    (0..=1000)
        .step_by(100)
        .map(|alpha| blend(foreground, color, alpha))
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

fn distance_squared((r, g, b): Rgb, (other_r, other_g, other_b): Rgb) -> u32 {
    [(r, other_r), (g, other_g), (b, other_b)]
        .into_iter()
        .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
        .sum()
}

/// The closest entry of the xterm 6×6×6 cube or grey ramp; the first 16 vary by theme.
pub(super) fn nearest_xterm(rgb: Rgb) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |value: u8, offsets: [u8; 6]| {
        LEVELS
            .into_iter()
            .zip(offsets)
            .min_by_key(|&(level, _)| level.abs_diff(value))
            .unwrap_or_default()
    };
    // Xterm's index is 16 + 36*r + 6*g + b for the chosen cube steps.
    let (r, red_index) = step(rgb.0, [16, 52, 88, 124, 160, 196]);
    let (g, green_index) = step(rgb.1, [0, 6, 12, 18, 24, 30]);
    let (b, blue_index) = step(rgb.2, [0, 1, 2, 3, 4, 5]);
    let cube_index = [red_index, green_index, blue_index].into_iter().sum();

    let average = <[u8; 3]>::from(rgb).into_iter().map(u16::from).sum::<u16>() / 3;
    let thresholds = std::iter::once(0).chain((13..=233).step_by(10));
    let greys = (8..=238).step_by(10).zip(232..=255);
    let (grey, grey_index) = thresholds
        .zip(greys)
        .take_while(|&(minimum, _)| minimum <= average)
        .last()
        .map_or((8, 232), |(_, grey)| grey);
    if distance_squared(rgb, (grey, grey, grey)) < distance_squared(rgb, (r, g, b)) {
        grey_index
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
    ANSI.iter()
        .min_by_key(|(_, candidate)| distance_squared(rgb, *candidate))
        .map_or(Color::Reset, |(color, _)| *color)
}

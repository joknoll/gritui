use std::collections::HashMap;

use toml::{Value, value::Table};

pub(crate) type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SyntaxStyle {
    pub(crate) foreground: Option<Rgb>,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) underline: bool,
    pub(crate) crossed_out: bool,
    pub(crate) dim: bool,
}

pub(super) struct Theme {
    scopes: HashMap<String, SyntaxStyle>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ThemeColors {
    /// Focus, selection markers and refs.
    pub(crate) accent: Rgb,
    pub(crate) added: Rgb,
    pub(crate) deleted: Rgb,
    /// Review comments: theme's control-keyword colour.
    pub(crate) comment: Rgb,
    pub(crate) attention: Rgb,
    /// History graph lanes.
    pub(crate) lanes: [Rgb; 6],
}

impl Theme {
    pub(super) fn embedded_dark_plus() -> Self {
        let table = toml::from_str(include_str!("dark_plus.toml"))
            .expect("embedded Dark+ theme parses as a table; covered by tests");
        Self::from_table(&table)
    }

    pub(super) fn from_table(table: &Table) -> Self {
        let palette: HashMap<&str, &str> = table
            .get("palette")
            .and_then(Value::as_table)
            .into_iter()
            .flatten()
            .filter_map(|(name, value)| value.as_str().map(|color| (name.as_str(), color)))
            .collect();
        let color = |name: &str| parse_color(palette.get(name).copied().unwrap_or(name));
        let scopes = table
            .iter()
            .filter(|(name, _)| *name != "palette")
            .filter_map(|(name, value)| {
                parse_style(value, &color).map(|style| (name.clone(), style))
            })
            .collect();
        Self { scopes }
    }

    pub(super) fn interface_colors(&self) -> ThemeColors {
        let color = |scope: &str, fallback: Rgb| self.resolve(scope).foreground.unwrap_or(fallback);
        let accent = color("ui.text.accent", (86, 156, 214));
        ThemeColors {
            accent,
            added: color("diff.plus", (72, 126, 2)),
            deleted: color("diff.minus", (241, 76, 76)),
            comment: color("keyword.control", (197, 134, 192)),
            attention: color("string.regexp", (215, 186, 125)),
            lanes: [
                accent,
                color("comment", (106, 153, 85)),
                color("string", (206, 145, 120)),
                color("function", (220, 220, 170)),
                color("keyword.control", (197, 134, 192)),
                color("constant", (79, 193, 255)),
            ],
        }
    }

    pub(super) fn resolve(&self, scope: &str) -> SyntaxStyle {
        let mut name = scope;
        loop {
            if let Some(style) = self.scopes.get(name) {
                return *style;
            }
            match name.rsplit_once('.') {
                Some((parent, _)) => name = parent,
                None => return SyntaxStyle::default(),
            }
        }
    }
}

fn parse_style(value: &Value, color: &impl Fn(&str) -> Option<Rgb>) -> Option<SyntaxStyle> {
    let mut style = SyntaxStyle::default();
    match value {
        Value::String(fg) => style.foreground = color(fg),
        Value::Table(table) => {
            style.foreground = table.get("fg").and_then(Value::as_str).and_then(color);
            for modifier in table
                .get("modifiers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                apply_modifier(&mut style, modifier);
            }
            if table.get("underline").is_some() {
                style.underline = true;
            }
        }
        Value::Integer(_)
        | Value::Float(_)
        | Value::Boolean(_)
        | Value::Datetime(_)
        | Value::Array(_) => return None,
    }
    (style != SyntaxStyle::default()).then_some(style)
}

fn apply_modifier(style: &mut SyntaxStyle, modifier: &str) {
    match modifier {
        "bold" => style.bold = true,
        "italic" => style.italic = true,
        "underlined" => style.underline = true,
        "crossed_out" => style.crossed_out = true,
        "dim" => style.dim = true,
        _ => {}
    }
}

/// Only `#rrggbb`; anything else leaves scope uncoloured.
fn parse_color(value: &str) -> Option<Rgb> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    Some((
        u8::from_str_radix(hex.get(..2)?, 16).ok()?,
        u8::from_str_radix(hex.get(2..4)?, 16).ok()?,
        u8::from_str_radix(hex.get(4..6)?, 16).ok()?,
    ))
}

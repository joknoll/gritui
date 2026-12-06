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

/// Theme colours used by the interface.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThemeColors {
    /// Focus, selection markers and refs.
    pub(crate) accent: Rgb,
    pub(crate) added: Rgb,
    pub(crate) deleted: Rgb,
    /// Review comments: the theme's control-keyword colour.
    pub(crate) comment: Rgb,
    pub(crate) attention: Rgb,
    /// History graph lanes, in lane order.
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
            .filter(|(name, _)| *name != "palette" && *name != "inherits")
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

fn hex_digit(byte: u8) -> Option<u8> {
    u8::try_from(char::from(byte).to_digit(16)?).ok()
}

fn parse_hex(hex: &str) -> Option<Rgb> {
    let expand = |digit| {
        let digit = hex_digit(digit)?;
        Some((digit << 4) | digit)
    };
    match *hex.as_bytes() {
        [r, g, b] => Some((expand(r)?, expand(g)?, expand(b)?)),
        [_, _, _, _, _, _] => Some((
            u8::from_str_radix(hex.get(..2)?, 16).ok()?,
            u8::from_str_radix(hex.get(2..4)?, 16).ok()?,
            u8::from_str_radix(hex.get(4..6)?, 16).ok()?,
        )),
        _ => None,
    }
}

fn parse_color(value: &str) -> Option<Rgb> {
    if let Some(hex) = value.strip_prefix('#') {
        return parse_hex(hex);
    }
    Some(match value {
        "black" => (0, 0, 0),
        "red" => (205, 0, 0),
        "green" => (0, 205, 0),
        "yellow" => (205, 205, 0),
        "blue" => (0, 0, 238),
        "magenta" => (205, 0, 205),
        "cyan" => (0, 205, 205),
        "white" | "gray" | "grey" => (229, 229, 229),
        "light-gray" | "light-grey" => (127, 127, 127),
        "light-red" => (255, 0, 0),
        "light-green" => (0, 255, 0),
        "light-yellow" => (255, 255, 0),
        "light-blue" => (92, 92, 255),
        "light-magenta" => (255, 0, 255),
        "light-cyan" => (0, 255, 255),
        "light-white" => (255, 255, 255),
        _ => return None,
    })
}

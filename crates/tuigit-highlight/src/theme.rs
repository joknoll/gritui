use std::collections::HashMap;

use toml::{Value, value::Table};

use crate::SyntaxStyle;

pub struct Theme {
    scopes: HashMap<String, SyntaxStyle>,
}

impl Theme {
    pub fn embedded_dark_plus() -> Self {
        let value: Value = toml::from_str(include_str!("../assets/dark_plus.toml"))
            .expect("embedded Dark+ theme parses");
        Self::from_table(value.as_table().expect("embedded Dark+ theme is a table"))
    }

    fn from_table(table: &Table) -> Self {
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

    pub fn resolve(&self, scope: &str) -> SyntaxStyle {
        let mut name = scope;
        loop {
            if let Some(style) = self.scopes.get(name) {
                return *style;
            }
            match name.rfind('.') {
                Some(index) => name = &name[..index],
                None => return SyntaxStyle::default(),
            }
        }
    }
}

fn parse_style(
    value: &Value,
    color: &impl Fn(&str) -> Option<(u8, u8, u8)>,
) -> Option<SyntaxStyle> {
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
        _ => return None,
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

fn parse_color(value: &str) -> Option<(u8, u8, u8)> {
    if let Some(hex) = value.strip_prefix('#') {
        return match hex.len() {
            3 => {
                let mut chars = hex
                    .chars()
                    .map(|c| c.to_digit(16).and_then(|n| u8::try_from(n).ok()));
                Some((
                    chars.next()?? * 17,
                    chars.next()?? * 17,
                    chars.next()?? * 17,
                ))
            }
            6 => Some((
                u8::from_str_radix(&hex[0..2], 16).ok()?,
                u8::from_str_radix(&hex[2..4], 16).ok()?,
                u8::from_str_radix(&hex[4..6], 16).ok()?,
            )),
            _ => None,
        };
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

#[cfg(test)]
mod tests {
    use super::*;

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

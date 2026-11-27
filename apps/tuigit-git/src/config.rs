use rootcause::{Report, prelude::ResultExt};
use serde::Deserialize;
use std::{fs, path::PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub(crate) struct SettingsError(pub(crate) &'static str);

pub(crate) type SettingsResult<T> = Result<T, Report<SettingsError>>;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub syntax_palette: String,
    pub status_pane_percent: u16,
    pub worktrunk: String,
    pub editor: Option<String>,
    pub clipboard: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            syntax_palette: "default".into(),
            status_pane_percent: 30,
            worktrunk: "wt".into(),
            editor: std::env::var("VISUAL")
                .ok()
                .or_else(|| std::env::var("EDITOR").ok()),
            clipboard: None,
        }
    }
}

impl Config {
    pub fn load() -> SettingsResult<Self> {
        let Some(path) = config_path() else {
            return Ok(Self::default());
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(error)
                    .context(SettingsError("reading configuration"))
                    .attach_with(|| path.display().to_string());
            }
        };
        let mut config: Self = toml::from_str(&text)
            .context(SettingsError("parsing configuration"))
            .attach_with(|| path.display().to_string())?;
        config.status_pane_percent = config.status_pane_percent.clamp(20, 45);
        Ok(config)
    }
}

fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|path| path.join("tuigit-git/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_ratio_matches_product_default() {
        assert_eq!(Config::default().status_pane_percent, 30);
    }
}

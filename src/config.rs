use rootcause::{Report, prelude::ResultExt};
use serde::{Deserialize, de::DeserializeOwned};
use std::{fs, io, ops::RangeInclusive, path::Path};
use thiserror::Error;

/// The Status file panes take this share of the screen width; the diff takes the rest.
pub(crate) const STATUS_PANE_PERCENT: RangeInclusive<u16> = 20..=45;
pub(crate) const DEFAULT_STATUS_PANE_PERCENT: u16 = 30;
/// The command that receives exported review text when the config names none.
pub(crate) const DEFAULT_CLIPBOARD: &str = "wl-copy";

#[derive(Debug, Error)]
pub(crate) enum SettingsError {
    #[error("{0}")]
    Operation(&'static str),
}

pub(crate) type SettingsResult<T> = Result<T, Report<SettingsError>>;

/// `~/.config/gritui/config.toml`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    // CONTRACT: Older config files may still set these keys; they are accepted and ignored.
    #[serde(rename = "theme")]
    _theme: String,
    #[serde(rename = "syntax_palette")]
    _syntax_palette: String,
    #[serde(rename = "worktrunk")]
    _worktrunk: String,
    pub(crate) status_pane_percent: u16,
    pub(crate) editor: Option<String>,
    pub(crate) clipboard: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            _theme: String::new(),
            _syntax_palette: String::new(),
            _worktrunk: String::new(),
            status_pane_percent: DEFAULT_STATUS_PANE_PERCENT,
            editor: std::env::var("VISUAL")
                .ok()
                .or_else(|| std::env::var("EDITOR").ok()),
            clipboard: None,
        }
    }
}

impl Config {
    pub(crate) fn load() -> SettingsResult<Self> {
        let Some(path) = dirs::config_dir().map(|path| path.join("gritui/config.toml")) else {
            return Ok(Self::default());
        };
        let Some(mut config) = read_toml::<Self>(&path)? else {
            return Ok(Self::default());
        };
        config.status_pane_percent = clamp_status_pane(config.status_pane_percent);
        Ok(config)
    }
}

pub(crate) fn clamp_status_pane(percent: u16) -> u16 {
    percent.clamp(*STATUS_PANE_PERCENT.start(), *STATUS_PANE_PERCENT.end())
}

/// Reads a settings file; a missing file is `None` so the caller can use its default.
pub(crate) fn read_toml<T: DeserializeOwned>(path: &Path) -> SettingsResult<Option<T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .context(SettingsError::Operation("reading settings file"))
                .attach_with(|| path.display().to_string());
        }
    };
    toml::from_str(&text)
        .map(Some)
        .context(SettingsError::Operation("parsing settings file"))
        .attach_with(|| path.display().to_string())
}

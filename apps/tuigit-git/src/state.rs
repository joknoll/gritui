use rootcause::prelude::ResultExt;

use crate::config::{SettingsError, SettingsResult};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

use crate::app::View;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiState {
    pub status_pane_percent: u16,
    pub view: View,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            status_pane_percent: 30,
            view: View::Status,
        }
    }
}

impl UiState {
    pub fn load(default_ratio: u16) -> SettingsResult<Self> {
        let Some(path) = state_path() else {
            return Ok(Self {
                status_pane_percent: default_ratio,
                ..Self::default()
            });
        };
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    status_pane_percent: default_ratio,
                    ..Self::default()
                });
            }
            Err(error) => {
                return Err(error)
                    .context(SettingsError("reading UI state"))
                    .attach_with(|| path.display().to_string());
            }
        };
        let mut state: Self = toml::from_str(&text)
            .context(SettingsError("parsing UI state"))
            .attach_with(|| path.display().to_string())?;
        state.status_pane_percent = state.status_pane_percent.clamp(20, 45);
        state.view = state.view.available();
        Ok(state)
    }

    pub fn save(&self) -> SettingsResult<()> {
        let Some(path) = state_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .context(SettingsError("creating state directory"))
                .attach_with(|| parent.display().to_string())?;
        }
        let text = toml::to_string(self).context(SettingsError("serializing UI state"))?;
        fs::write(&path, text)
            .context(SettingsError("writing UI state"))
            .attach_with(|| path.display().to_string())
    }
}

fn state_path() -> Option<PathBuf> {
    dirs::state_dir().map(|path| path.join("tuigit-git/ui.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_opens_status() {
        let state = UiState::default();
        assert_eq!(state.view, View::Status);
        assert_eq!(state.status_pane_percent, 30);
    }
}

use rootcause::prelude::ResultExt;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

use crate::{
    app::View,
    config::{
        DEFAULT_STATUS_PANE_PERCENT, SettingsError, SettingsResult, clamp_status_pane, read_toml,
    },
};

/// `~/.local/state/gritui/ui.toml`: what the last session left open.
#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct UiState {
    pub(crate) status_pane_percent: u16,
    pub(crate) view: View,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            status_pane_percent: DEFAULT_STATUS_PANE_PERCENT,
            view: View::Status,
        }
    }
}

impl UiState {
    /// Without a saved state, the configured pane width applies.
    pub(crate) fn load(configured_pane_percent: u16) -> SettingsResult<Self> {
        let first_run = Self {
            status_pane_percent: configured_pane_percent,
            ..Self::default()
        };
        let Some(path) = state_path() else {
            return Ok(first_run);
        };
        let Some(mut state) = read_toml::<Self>(&path)? else {
            return Ok(first_run);
        };
        state.status_pane_percent = clamp_status_pane(state.status_pane_percent);
        Ok(state)
    }

    pub(crate) fn save(&self) -> SettingsResult<()> {
        let Some(path) = state_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .context(SettingsError::Operation("creating state directory"))
                .attach_with(|| parent.display().to_string())?;
        }
        let text =
            toml::to_string(self).context(SettingsError::Operation("serializing UI state"))?;
        fs::write(&path, text)
            .context(SettingsError::Operation("writing UI state"))
            .attach_with(|| path.display().to_string())
    }
}

fn state_path() -> Option<PathBuf> {
    dirs::state_dir().map(|path| path.join("gritui/ui.toml"))
}

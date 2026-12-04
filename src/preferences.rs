use rootcause::prelude::ResultExt;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

use crate::{
    app::View,
    config::{SettingsError, SettingsResult, clamp_status_pane, read_toml},
};

/// `~/.local/state/gritui/ui.toml`: what the last session left open.
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
    /// Unset until a session saves it; the configured width applies until then.
    pub(crate) status_pane_percent: Option<u16>,
    pub(crate) view: View,
}

impl Preferences {
    pub(crate) fn load() -> SettingsResult<Self> {
        let Some(path) = state_path() else {
            return Ok(Self::default());
        };
        let mut state = read_toml::<Self>(&path)?.unwrap_or_default();
        state.status_pane_percent = state.status_pane_percent.map(clamp_status_pane);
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

use rootcause::prelude::ResultExt;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

use crate::{
    app::View,
    config::{SettingsError, SettingsResult, clamp_status_pane, read_toml},
};

/// `~/.local/state/gritui/ui.toml`: what last session left open.
#[derive(Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
    /// Unset until session saves it; configured width applies until then.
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

    /// What to save after session that opened pane at `started` percent and left it at `ended`.
    /// Unresized pane keeps loaded value, so configured width still applies while unset.
    pub(crate) const fn after_session(self, started: u16, ended: u16, view: View) -> Self {
        Self {
            status_pane_percent: if ended == started {
                self.status_pane_percent
            } else {
                Some(ended)
            },
            view,
        }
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

#[cfg(test)]
mod tests {
    use super::Preferences;
    use crate::app::View;

    #[test]
    fn unresized_pane_keeps_configured_width() {
        let saved = Preferences::default().after_session(40, 40, View::History);
        assert_eq!(saved.status_pane_percent, None);
        assert_eq!(saved.view, View::History);

        let loaded = Preferences {
            status_pane_percent: Some(55),
            view: View::Status,
        };
        assert_eq!(
            loaded
                .after_session(55, 55, View::Status)
                .status_pane_percent,
            Some(55)
        );
    }

    #[test]
    fn resized_pane_saves_its_width() {
        let saved = Preferences::default().after_session(40, 45, View::Status);
        assert_eq!(saved.status_pane_percent, Some(45));
    }
}

use anyhow::{Context, Result};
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
    pub fn load(default_ratio: u16) -> Result<Self> {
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
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        };
        let mut state: Self =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        state.status_pane_percent = state.status_pane_percent.clamp(20, 45);
        state.view = state.view.available();
        Ok(state)
    }

    pub fn save(&self) -> Result<()> {
        let Some(path) = state_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = toml::to_string(self).context("serializing UI state")?;
        fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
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

// SPDX-License-Identifier: AGPL-3.0-or-later

//! Persist the last open page (section, active sub-tab and sidebar collapse
//! state) across restarts. Never stores secrets; written atomically with mode
//! `0600` under the user's state directory.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiState {
    #[serde(default)]
    pub section: String,
    #[serde(default)]
    pub sub: usize,
    #[serde(default)]
    pub sidebar_collapsed: bool,
}

/// Resolve the UI state file path:
/// `TEMPER_UI_STATE_FILE` -> `$XDG_STATE_HOME/temper/ui-state.json` ->
/// `$HOME/.local/state/temper/ui-state.json` -> `/tmp/temper-ui-state-<uid>.json`.
pub fn ui_state_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("TEMPER_UI_STATE_FILE") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("temper").join("ui-state.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("temper")
                .join("ui-state.json");
        }
    }
    let uid = fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
    PathBuf::from(format!("/tmp/temper-ui-state-{}.json", uid))
}

pub fn load_from(path: &Path) -> Option<UiState> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn load() -> Option<UiState> {
    load_from(&ui_state_path())
}

pub fn save_to(path: &Path, state: &UiState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let body = serde_json::to_string_pretty(state).map_err(std::io::Error::other)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ui-state"),
        std::process::id()
    ));
    {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save(state: &UiState) -> std::io::Result<()> {
    save_to(&ui_state_path(), state)
}

pub fn clear() {
    let _ = fs::remove_file(ui_state_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_state_round_trips_through_explicit_file() {
        let dir = std::env::temp_dir().join(format!("temper-uistate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("ui-state.json");
        let state = UiState {
            section: "storage".into(),
            sub: 2,
            sidebar_collapsed: true,
        };
        save_to(&path, &state).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, state);
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}

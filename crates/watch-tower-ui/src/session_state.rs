/*
 * watch-tower
 * Copyright (C) 2026 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */

use gpui_kit::{Bounds, Pixels, point, px, size};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tracing::{debug, warn};

pub const MAX_RECENT_FILES: usize = 10;
const STATE_FILE: &str = "session.toml";
/// The format version written to the state file. Raise it when the format
/// changes in a way older files can't be read as, and convert or discard the
/// older versions in [`SessionState::parse`].
const STATE_VERSION: u32 = 1;

#[derive(Deserialize)]
struct VersionProbe {
    #[serde(default = "current_version")]
    version: u32,
}

const fn current_version() -> u32 {
    STATE_VERSION
}

#[derive(Serialize)]
struct VersionedState<'a> {
    version: u32,
    #[serde(flatten)]
    state: &'a SessionState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

impl From<Bounds<Pixels>> for WindowGeometry {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            maximized: false,
        }
    }
}

impl WindowGeometry {
    #[must_use]
    pub fn bounds(self) -> Bounds<Pixels> {
        Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width), px(self.height)),
        )
    }

    #[must_use]
    pub fn remembered(self, previous: Option<Self>, fallback: Self) -> Self {
        if self.maximized {
            Self {
                maximized: true,
                ..previous.unwrap_or(fallback)
            }
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFile {
    pub path: PathBuf,
    pub exists: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default)]
    pub recent_files: Vec<PathBuf>,
    #[serde(default)]
    pub window: Option<WindowGeometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_pane_height: Option<f32>,
}

impl SessionState {
    fn file_in(dir: &Path) -> PathBuf {
        dir.join(STATE_FILE)
    }

    #[must_use]
    pub fn load_from(dir: &Path) -> Self {
        let path = Self::file_in(dir);
        std::fs::read_to_string(&path).map_or_else(
            |_| Self::default(),
            |text| {
                Self::parse(&text).unwrap_or_else(|err| {
                    warn!(path = %path.display(), error = %err, "Ignoring unreadable session state");
                    Self::default()
                })
            },
        )
    }

    fn parse(text: &str) -> Result<Self, String> {
        let probe: VersionProbe = toml::from_str(text).map_err(|err| err.to_string())?;
        match probe.version {
            STATE_VERSION => toml::from_str(text).map_err(|err| err.to_string()),
            version => Err(format!("unsupported session state version {version}")),
        }
    }

    pub fn save_to(&self, dir: &Path) {
        let path = Self::file_in(dir);
        let versioned = VersionedState {
            version: STATE_VERSION,
            state: self,
        };
        let result = toml::to_string(&versioned)
            .map_err(std::io::Error::other)
            .and_then(|text| {
                watch_tower_config::path_resolver::create_private_dir_all(dir)?;
                let tmp = path.with_extension("toml.tmp");
                std::fs::write(&tmp, text)?;
                std::fs::rename(&tmp, &path)
            });
        match result {
            Ok(()) => debug!(path = %path.display(), "Saved session state"),
            Err(err) => warn!(path = %path.display(), error = %err, "Failed to save session state"),
        }
    }

    #[must_use]
    pub fn load() -> Self {
        watch_tower_config::app_dirs().map_or_else(|_| Self::default(), |dirs| Self::load_from(&dirs.state_dir))
    }

    pub fn save(&self) {
        match watch_tower_config::app_dirs() {
            Ok(dirs) => self.save_to(&dirs.state_dir),
            Err(err) => warn!(error = %err, "Failed to save session state"),
        }
    }

    pub fn add_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    pub fn clear_recent_files(&mut self) {
        self.recent_files.clear();
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| p != path);
    }

    #[must_use]
    pub fn recent_entries(&self, exists: impl Fn(&Path) -> bool) -> Vec<RecentFile> {
        self.recent_files
            .iter()
            .map(|p| RecentFile {
                path: p.clone(),
                exists: exists(p),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_are_unique_newest_first_and_capped() {
        let mut state = SessionState::default();
        for ix in 0..12 {
            state.add_recent(Path::new(&format!("/logs/{ix}.log")));
        }
        state.add_recent(Path::new("/logs/5.log"));
        assert_eq!(state.recent_files.len(), MAX_RECENT_FILES);
        assert_eq!(state.recent_files[0], PathBuf::from("/logs/5.log"));
        assert_eq!(
            state
                .recent_files
                .iter()
                .filter(|p| p.ends_with("5.log"))
                .count(),
            1
        );
    }

    #[test]
    fn clear_recent_files_empties_the_list() {
        let mut state = SessionState::default();
        state.add_recent(Path::new("/logs/a.log"));
        state.add_recent(Path::new("/logs/b.log"));
        state.clear_recent_files();
        assert_eq!(state.recent_files, Vec::<PathBuf>::new());
    }

    #[test]
    fn recent_entries_keep_missing_files_and_mark_them() {
        let dir = std::env::temp_dir().join(format!("wt-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let present = dir.join("present.log");
        std::fs::write(&present, "x").unwrap();
        let missing = dir.join("missing.log");
        let mut state = SessionState::default();
        state.add_recent(&missing);
        state.add_recent(&present);
        let entries = state.recent_entries(Path::is_file);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            entries,
            [
                RecentFile {
                    path: present,
                    exists: true
                },
                RecentFile {
                    path: missing.clone(),
                    exists: false
                },
            ]
        );
        state.remove_recent(&missing);
        assert_eq!(state.recent_files.len(), 1);
    }

    const fn geometry(x: f32, width: f32, maximized: bool) -> WindowGeometry {
        WindowGeometry {
            x,
            y: 20.0,
            width,
            height: 800.0,
            maximized,
        }
    }

    #[test]
    fn maximized_window_keeps_its_unmaximized_bounds() {
        let windowed = geometry(10.0, 1200.0, false);
        let zoomed = geometry(0.0, 2056.0, true);
        let fallback = geometry(100.0, 900.0, false);
        assert_eq!(
            zoomed.clone().remembered(Some(windowed), fallback.clone()),
            geometry(10.0, 1200.0, true)
        );
        assert_eq!(
            zoomed.clone().remembered(None, fallback.clone()),
            geometry(100.0, 900.0, true)
        );
        let moved = geometry(30.0, 1000.0, false);
        assert_eq!(moved.clone().remembered(Some(zoomed), fallback), moved);
    }

    #[test]
    fn state_round_trips_through_its_file() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let dir = tmp.path().join("state");
        let mut state = SessionState::default();
        state.add_recent(Path::new("/logs/app.log"));
        state.window = Some(WindowGeometry {
            x: 10.0,
            y: 20.0,
            width: 1200.0,
            height: 800.0,
            maximized: false,
        });
        state.search_pane_height = Some(310.0);
        state.save_to(&dir);
        let text = std::fs::read_to_string(dir.join(STATE_FILE)).unwrap();
        assert!(text.starts_with("version = 1\n"), "{text}");
        assert_eq!(SessionState::load_from(&dir), state);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(SessionState::load_from(&dir), SessionState::default());
    }

    #[test]
    fn state_file_versions_are_checked() {
        let recent = "recent_files = [\"/logs/app.log\"]\n";
        let expected = SessionState {
            recent_files: vec![PathBuf::from("/logs/app.log")],
            window: None,
            search_pane_height: None,
        };
        assert_eq!(
            SessionState::parse(&format!("version = 1\n{recent}")),
            Ok(expected.clone())
        );
        assert_eq!(SessionState::parse(recent), Ok(expected));
        assert!(SessionState::parse(&format!("version = 2\n{recent}")).is_err());
        assert!(SessionState::parse("version = \"one\"").is_err());
    }
}

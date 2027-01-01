/*
 * watch-tower
 * Copyright (C) 2026-2027 Chris Tisdale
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

use crate::log_read::is_file;
use crate::search::pane::SavedSearch;
use crate::state::AppState;
use gpui_kit::component::dock::DockAreaState;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, Entity, Global, Pixels, point, px, size};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tracing::{debug, trace, warn};
use watch_tower_config::DEFAULT_RECENT_FILES_LIMIT;
use watch_tower_config::error_field;

const STATE_FILE: &str = "session.toml";
const STATE_VERSION: u32 = 1;

#[derive(Deserialize)]
struct VersionProbe {
    version: u32,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowKey(u64);

impl std::fmt::Display for WindowKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    #[serde(skip)]
    pub key: WindowKey,
    /// The UUID of the display it is on. On macOS `geometry` is relative to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<WindowGeometry>,
    /// Its tabs and how they are split. `None` if it never had any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<DockAreaState>,
    /// The search across its files, if that is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_files: Option<SavedSearch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFile {
    pub path: PathBuf,
    pub exists: bool,
}

/// TOML and JSON can't hold a path that isn't Unicode, and one of them would
/// keep everything else from being saved.
mod paths_as_text {
    use serde::{Deserialize as _, Deserializer, Serializer};
    use std::path::PathBuf;
    use watch_tower_ipc::{from_text, to_text};

    pub fn serialize<S: Serializer>(paths: &[PathBuf], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(paths.iter().map(|path| to_text(path)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<PathBuf>, D::Error> {
        let texts = Vec::<String>::deserialize(deserializer)?;
        Ok(texts.iter().map(|text| from_text(text)).collect())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default, with = "paths_as_text")]
    pub recent_files: Vec<PathBuf>,
    #[serde(default)]
    pub window: Option<WindowGeometry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_pane_height: Option<f32>,
    /// The open windows, the most recently active last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<SavedWindow>,
}

impl SessionState {
    fn file_in(dir: &Path) -> PathBuf {
        dir.join(STATE_FILE)
    }

    #[must_use]
    pub fn load_from(dir: &Path) -> Self {
        let path = Self::file_in(dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                debug!(path = %path.display(), "No saved session state");
                return Self::default();
            }
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = error_field(&err),
                    "Can't read the saved session state; starting without it"
                );

                return Self::default();
            }
        };

        Self::parse(&text).unwrap_or_else(|err| {
            warn!(path = %path.display(), error = %err, "Ignoring unreadable session state");
            Self::default()
        })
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
                watch_tower_paths::create_private_dir_all(dir)?;
                let tmp = path.with_extension("toml.tmp");
                std::fs::write(&tmp, text)?;
                std::fs::rename(&tmp, &path)
            });

        match result {
            Ok(()) => trace!(path = %path.display(), "Saved session state"),
            Err(err) => warn!(
                path = %path.display(),
                error = error_field(&err),
                "Couldn't save the session state"
            ),
        }
    }

    /// Puts `path` first, keeping at most `limit` files. A limit of zero
    /// remembers nothing.
    pub fn add_recent(&mut self, path: &Path, limit: usize) {
        self.recent_files.retain(|p| p != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(limit);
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

/// The session state of the process. All windows share this one copy, so none
/// overwrites what another saved. It notifies when the recent files change.
#[derive(Debug)]
pub struct SessionStore {
    state: SessionState,
    /// Where the state is saved, if there is such a folder.
    dir: Option<PathBuf>,
    last_key: u64,
    /// Whether this process's windows are the ones saved. A standalone
    /// process keeps the list the running Watch Tower saved instead.
    saves_windows: bool,
}

#[derive(Debug)]
struct GlobalSessionStore(Entity<SessionStore>);

impl Global for GlobalSessionStore {}

impl SessionStore {
    pub fn init(cx: &mut App) {
        let dir = watch_tower_directories::app_dirs()
            .inspect_err(|err| {
                debug!(
                    error = error_field(err),
                    "The session state can't be loaded or saved"
                );
            })
            .ok()
            .map(|dirs| dirs.state_dir.clone());

        Self::set_global(dir, cx);
    }

    #[cfg(test)]
    pub fn init_in(dir: PathBuf, cx: &mut App) {
        Self::set_global(Some(dir), cx);
    }

    fn set_global(dir: Option<PathBuf>, cx: &mut App) {
        let state = dir
            .as_deref()
            .map_or_else(SessionState::default, SessionState::load_from);

        let store = cx.new(|_| Self {
            state,
            dir,
            last_key: 0,
            saves_windows: true,
        });

        cx.set_global(GlobalSessionStore(store));
    }

    #[must_use]
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalSessionStore>().0.clone()
    }

    #[must_use]
    pub const fn state(&self) -> &SessionState {
        &self.state
    }

    fn save(&self) {
        let Some(dir) = &self.dir else {
            return;
        };

        if self.saves_windows {
            self.state.save_to(dir);
        } else {
            let state = SessionState {
                windows: SessionState::load_from(dir).windows,
                ..self.state.clone()
            };

            state.save_to(dir);
        }
    }

    /// Leaves the saved windows to the running Watch Tower: this process's
    /// own windows are neither restored nor saved.
    pub fn leave_windows_to_server(&mut self) {
        self.saves_windows = false;
        self.state.windows.clear();
    }

    /// The windows to open again. They are no longer saved until each is added.
    pub fn take_windows(&mut self) -> Vec<SavedWindow> {
        std::mem::take(&mut self.state.windows)
    }

    pub fn add_window(&mut self, window: SavedWindow) -> WindowKey {
        self.last_key += 1;
        let key = WindowKey(self.last_key);
        self.state.windows.push(SavedWindow { key, ..window });
        self.save();
        key
    }

    pub fn remove_window(&mut self, key: WindowKey) {
        let before = self.state.windows.len();
        self.state.windows.retain(|window| window.key != key);
        if self.state.windows.len() != before {
            self.save();
        }
    }

    /// Notes that a window is the one in use, so it opens in front again.
    pub fn raise_window(&mut self, key: WindowKey) {
        let windows = &mut self.state.windows;
        if let Some(ix) = windows.iter().position(|window| window.key == key)
            && ix + 1 != windows.len()
        {
            windows[ix..].rotate_left(1);
            self.save();
        }
    }

    pub fn set_layout(&mut self, key: WindowKey, layout: DockAreaState, all_files: Option<SavedSearch>) {
        if let Some(window) = self.window_mut(key)
            && (window.layout.as_ref() != Some(&layout) || window.all_files != all_files)
        {
            window.layout = Some(layout);
            window.all_files = all_files;
            self.save();
        }
    }

    #[must_use]
    pub fn window(&self, key: WindowKey) -> Option<&SavedWindow> {
        self.state.windows.iter().find(|window| window.key == key)
    }

    fn window_mut(&mut self, key: WindowKey) -> Option<&mut SavedWindow> {
        self.state
            .windows
            .iter_mut()
            .find(|window| window.key == key)
    }

    pub fn add_recent(&mut self, path: &Path, cx: &mut Context<Self>) {
        let limit = recent_files_kept(cx);
        if limit == 0 && self.state.recent_files.is_empty() {
            return;
        }

        self.state.add_recent(path, limit);
        self.save();
        cx.notify();
    }

    /// Drops the files past the number the settings keep, all of them when
    /// recent files aren't remembered.
    pub fn apply_recent_limit(&mut self, cx: &mut Context<Self>) {
        let limit = recent_files_kept(cx);
        if self.state.recent_files.len() > limit {
            self.state.recent_files.truncate(limit);
            self.save();
            cx.notify();
        }
    }

    /// Takes the recent files that no longer exist out of the list. Whether
    /// each exists is checked away from the main thread.
    pub fn remove_missing_recent(cx: &App) {
        let store = Self::global(cx);
        let paths = store.read(cx).state.recent_files.clone();
        if paths.is_empty() {
            return;
        }

        // One at a time would have a dead network share hold up the rest.
        let checks: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let executor = cx.background_executor().clone();
                cx.background_executor()
                    .spawn(async move { (is_file(&path, &executor).await == Ok(false)).then_some(path) })
            })
            .collect();

        cx.spawn(async move |cx| {
            let mut missing = Vec::new();
            for check in checks {
                missing.extend(check.await);
            }

            if missing.is_empty() {
                return;
            }

            store.update(cx, |store, cx| {
                debug!(count = missing.len(), "Removing missing recent files");
                store
                    .state
                    .recent_files
                    .retain(|path| !missing.contains(path));

                store.save();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn remove_recent(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.state.remove_recent(path);
        self.save();
        cx.notify();
    }

    pub fn clear_recent_files(&mut self, cx: &mut Context<Self>) {
        self.state.clear_recent_files();
        self.save();
        cx.notify();
    }

    /// Saves where a window is. The next new window opens there too when no
    /// other is open.
    pub fn set_geometry(&mut self, key: WindowKey, geometry: WindowGeometry, display: Option<String>) {
        if let Some(window) = self.window_mut(key) {
            window.geometry = Some(geometry.clone());
            window.display = display;
        }

        self.state.window = Some(geometry);
        self.save();
    }

    pub fn set_search_pane_height(&mut self, height: Pixels) {
        self.state.search_pane_height = Some(f32::from(height));
        self.save();
    }
}

/// How many recent files the settings keep.
fn recent_files_kept(cx: &App) -> usize {
    if cx.has_global::<AppState>() {
        AppState::config(cx).recent_files.kept()
    } else {
        DEFAULT_RECENT_FILES_LIMIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_are_unique_newest_first_and_capped() {
        let mut state = SessionState::default();
        for ix in 0..12 {
            state.add_recent(
                Path::new(&format!("/logs/{ix}.log")),
                DEFAULT_RECENT_FILES_LIMIT,
            );
        }

        state.add_recent(Path::new("/logs/5.log"), DEFAULT_RECENT_FILES_LIMIT);
        assert_eq!(state.recent_files.len(), DEFAULT_RECENT_FILES_LIMIT);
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
    fn a_limit_of_zero_remembers_nothing() {
        let mut state = SessionState::default();
        state.add_recent(Path::new("/logs/a.log"), 0);
        assert_eq!(state.recent_files, Vec::<PathBuf>::new());
    }

    #[test]
    fn clear_recent_files_empties_the_list() {
        let mut state = SessionState::default();
        state.add_recent(Path::new("/logs/a.log"), DEFAULT_RECENT_FILES_LIMIT);
        state.add_recent(Path::new("/logs/b.log"), DEFAULT_RECENT_FILES_LIMIT);
        state.clear_recent_files();
        assert_eq!(state.recent_files, Vec::<PathBuf>::new());
    }

    #[test]
    fn recent_entries_keep_missing_files_and_mark_them() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let present = tmp.path().join("present.log");
        std::fs::write(&present, "x").unwrap();
        let missing = tmp.path().join("missing.log");
        let mut state = SessionState::default();
        state.add_recent(&missing, DEFAULT_RECENT_FILES_LIMIT);
        state.add_recent(&present, DEFAULT_RECENT_FILES_LIMIT);
        let entries = state.recent_entries(Path::is_file);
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
        state.add_recent(Path::new("/logs/app.log"), DEFAULT_RECENT_FILES_LIMIT);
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

    #[cfg(unix)]
    #[test]
    fn a_recent_file_that_is_not_unicode_is_saved_with_the_others() {
        use std::os::unix::ffi::OsStrExt as _;

        let tmp = tempfile::tempdir().expect("create temporary folder");
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/var/log/\xe9.log"));
        let mut state = SessionState::default();
        state.add_recent(Path::new("/var/log/a.log"), 10);
        state.add_recent(odd, 10);
        state.save_to(tmp.path());
        assert_eq!(SessionState::load_from(tmp.path()), state);
    }

    #[test]
    fn state_file_versions_are_checked() {
        let recent = "recent_files = [\"/logs/app.log\"]\n";
        let expected = SessionState {
            recent_files: vec![PathBuf::from("/logs/app.log")],
            window: None,
            search_pane_height: None,
            windows: Vec::new(),
        };

        assert_eq!(
            SessionState::parse(&format!("version = 1\n{recent}")),
            Ok(expected)
        );
        assert!(SessionState::parse(recent).is_err());
        assert!(SessionState::parse(&format!("version = 2\n{recent}")).is_err());
        assert!(SessionState::parse("version = \"one\"").is_err());
    }
}

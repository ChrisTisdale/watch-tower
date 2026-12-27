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

use crate::commands::accelerator::{Accelerator, ShortcutOs};
use crate::commands::conflicts::{BlockReason, Verdict, Warning};
use crate::commands::registry::{ShortcutDef, effective_shortcuts, find, is_default};
use crate::commands::shortcuts;
use crate::state::{AppState, Changed};
use gpui_kit::{AnyWindowHandle, App, Global, KeystrokeEvent, Subscription, Window};
use tracing::debug;
use watch_tower_config::ShortcutsConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Replace(usize),
    Add,
}

impl std::fmt::Display for CaptureMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Replace(index) => write!(f, "replacing key {}", index + 1),
            Self::Add => f.write_str("adding a key"),
        }
    }
}

#[derive(Debug, Clone)]
struct Recording {
    window: AnyWindowHandle,
    def: &'static ShortcutDef,
    mode: CaptureMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Feedback {
    Blocked(BlockReason, Accelerator),
    Conflict {
        other: &'static ShortcutDef,
        accel: Accelerator,
        mode: CaptureMode,
    },
    Warn(Warning, Accelerator),
}

#[derive(Debug)]
pub struct ShortcutRecorder {
    recording: Option<Recording>,
    feedback: Option<(&'static str, Feedback)>,
    _interceptor: Subscription,
}

impl Global for ShortcutRecorder {}

#[must_use]
pub fn with_key(mut current: Vec<Accelerator>, accel: Accelerator, mode: CaptureMode) -> Vec<Accelerator> {
    match mode {
        CaptureMode::Replace(index) if index < current.len() => current[index] = accel,
        CaptureMode::Replace(_) | CaptureMode::Add => current.push(accel),
    }

    current
}

pub fn store(config: &mut ShortcutsConfig, def: &ShortcutDef, accelerators: &[Accelerator], os: ShortcutOs) {
    config.set(
        def.id,
        accelerators.iter().map(ToString::to_string).collect(),
        is_default(def, accelerators, os),
    );
}

fn current_keys(config: &ShortcutsConfig, def: &ShortcutDef, os: ShortcutOs) -> Vec<Accelerator> {
    effective_shortcuts(config, os)
        .into_iter()
        .find(|s| s.def.id == def.id)
        .map_or_else(Vec::new, |s| s.accelerators)
}

fn shortcuts_config(cx: &App) -> &ShortcutsConfig {
    &AppState::config(cx).shortcuts
}

impl ShortcutRecorder {
    pub fn init(cx: &mut App) {
        let interceptor = cx.intercept_keystrokes(Self::on_keystroke);
        cx.set_global(Self {
            recording: None,
            feedback: None,
            _interceptor: interceptor,
        });
    }

    pub fn start(def: &'static ShortcutDef, mode: CaptureMode, window: &Window, cx: &mut App) {
        if Self::is_recording(def.id, mode, cx) {
            Self::stop(cx);
            return;
        }

        debug!(id = def.id, %mode, "Recording keys for a shortcut");
        let recorder = cx.global_mut::<Self>();
        recorder.recording = Some(Recording {
            window: window.window_handle(),
            def,
            mode,
        });

        recorder.feedback = None;
        cx.refresh_windows();
    }

    pub fn stop(cx: &mut App) {
        let idle = cx
            .try_global::<Self>()
            .is_none_or(|r| r.recording.is_none() && r.feedback.is_none());

        if idle {
            return;
        }

        let recorder = cx.global_mut::<Self>();
        recorder.recording = None;
        recorder.feedback = None;
        cx.refresh_windows();
    }

    #[must_use]
    pub fn is_recording(id: &str, mode: CaptureMode, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|r| r.recording.as_ref())
            .is_some_and(|r| r.def.id == id && r.mode == mode)
    }

    #[must_use]
    pub fn is_recording_any(id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .and_then(|r| r.recording.as_ref())
            .is_some_and(|r| r.def.id == id)
    }

    #[must_use]
    pub fn feedback(id: &str, cx: &App) -> Option<Feedback> {
        cx.try_global::<Self>()
            .and_then(|r| r.feedback.as_ref())
            .filter(|(target, _)| *target == id)
            .map(|(_, feedback)| feedback.clone())
    }

    fn on_keystroke(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) {
        let Some(recording) = cx.try_global::<Self>().and_then(|r| r.recording.as_ref()) else {
            return;
        };

        let target_window = recording.window;
        let def = recording.def;
        let mode = recording.mode;
        if !cx.windows().contains(&target_window) {
            Self::stop(cx);
            return;
        }

        if window.window_handle() != target_window {
            return;
        }

        cx.stop_propagation();
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" && !keystroke.modifiers.modified() {
            Self::stop(cx);
            return;
        }

        let os = ShortcutOs::current();
        let Some(accel) = Accelerator::from_keystroke(keystroke, os) else {
            return;
        };

        Self::offer(def, mode, accel, os, cx);
    }

    fn offer(def: &'static ShortcutDef, mode: CaptureMode, accel: Accelerator, os: ShortcutOs, cx: &mut App) {
        let effective = effective_shortcuts(shortcuts_config(cx), os);
        let text_field_keys = shortcuts::text_field_keys(cx, os);
        let verdict = crate::commands::registry::check(&accel, def, &effective, &text_field_keys, os);
        debug!(id = def.id, keys = %accel, %verdict, "Checked recorded keys");
        let (keep_recording, feedback) = match verdict {
            Verdict::AlreadyAssigned => (false, None),
            Verdict::Ok => {
                Self::commit(def, mode, accel, os, cx);
                (false, None)
            }
            Verdict::Warn(warning) => {
                Self::commit(def, mode, accel.clone(), os, cx);
                (false, Some(Feedback::Warn(warning, accel)))
            }
            Verdict::Blocked(reason) => (true, Some(Feedback::Blocked(reason, accel))),
            Verdict::Conflict(other) => (false, Some(Feedback::Conflict { other, accel, mode })),
        };

        let recorder = cx.global_mut::<Self>();
        if !keep_recording {
            recorder.recording = None;
        }

        recorder.feedback = feedback.map(|feedback| (def.id, feedback));
        cx.refresh_windows();
    }

    fn commit(def: &'static ShortcutDef, mode: CaptureMode, accel: Accelerator, os: ShortcutOs, cx: &mut App) {
        debug!(id = def.id, keys = %accel, "Changing a keyboard shortcut");
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            let config = &mut config.shortcuts;
            let keys = with_key(current_keys(config, def, os), accel, mode);
            store(config, def, &keys, os);
        });
    }

    pub fn use_here(id: &str, cx: &mut App) {
        let Some(Feedback::Conflict { other, accel, mode }) = Self::feedback(id, cx) else {
            return;
        };

        let Some(def) = find(id) else {
            return;
        };

        let os = ShortcutOs::current();
        debug!(id, from = other.id, keys = %accel, "Moving a keyboard shortcut");
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            let config = &mut config.shortcuts;
            let others: Vec<Accelerator> = current_keys(config, other, os)
                .into_iter()
                .filter(|k| !k.same_keys(&accel, os))
                .collect();

            store(config, other, &others, os);
            let keys = with_key(current_keys(config, def, os), accel, mode);
            store(config, def, &keys, os);
        });

        Self::stop(cx);
    }

    pub fn remove(def: &'static ShortcutDef, index: usize, cx: &mut App) {
        let os = ShortcutOs::current();
        Self::stop(cx);
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            let config = &mut config.shortcuts;
            let mut keys = current_keys(config, def, os);
            if index < keys.len() {
                keys.remove(index);
            }

            store(config, def, &keys, os);
        });
    }

    pub fn reset(def: &'static ShortcutDef, cx: &mut App) {
        Self::stop(cx);
        AppState::update(cx, Changed::SHORTCUTS, |config| {
            config.shortcuts.reset(def.id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &[&str]) -> Vec<Accelerator> {
        list.iter().map(|k| k.parse().unwrap()).collect()
    }

    #[test]
    fn replaces_or_adds_keys() {
        let k: Accelerator = "Mod+K".parse().unwrap();
        assert_eq!(
            with_key(keys(&["Mod+F", "F3"]), k.clone(), CaptureMode::Replace(1)),
            keys(&["Mod+F", "Mod+K"])
        );
        assert_eq!(
            with_key(keys(&["Mod+F"]), k.clone(), CaptureMode::Add),
            keys(&["Mod+F", "Mod+K"])
        );
        assert_eq!(
            with_key(Vec::new(), k, CaptureMode::Replace(0)),
            keys(&["Mod+K"])
        );
    }

    #[test]
    fn storing_defaults_removes_the_override() {
        let def = find("follow.toggle").unwrap();
        let mut config = ShortcutsConfig::default();
        store(&mut config, def, &keys(&["Mod+K"]), ShortcutOs::Mac);
        assert_eq!(config.get("follow.toggle"), Some(&["Mod+K".to_owned()][..]));
        store(&mut config, def, &keys(&["Mod+Shift+F"]), ShortcutOs::Mac);
        assert!(config.has_no_overrides());
        store(&mut config, def, &[], ShortcutOs::Mac);
        assert_eq!(config.get("follow.toggle"), Some(&[][..]));
    }
}

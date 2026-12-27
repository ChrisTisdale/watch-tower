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

use crate::controls::display_file_name;
use crate::notice::Notice;
use crate::state::AppState;
use gpui_kit::{App, Window};
use std::future::Future;
use std::path::{Path, PathBuf};
use tracing::{debug, info, warn};
use watch_tower_config::error_field;
use watch_tower_localization::{isolate, translate};
use watch_tower_platform::editor::OpenError;

pub fn open(path: PathBuf, window: &Window, cx: &App) {
    let program = AppState::config(cx).editor.program.clone();
    info!(path = %path.display(), program, "Opening a file in a text editor");
    let started = start(path.clone(), program, cx);
    window
        .spawn(cx, async move |cx| {
            let Err(err) = started.await else {
                return;
            };

            warn!(path = %path.display(), error = error_field(&err), "Couldn't open a file in a text editor");
            if cx
                .update(|window, cx| notify_failure(&path, &err, window, cx))
                .is_err()
            {
                debug!("The window closed before it could tell that the text editor didn't start");
            }
        })
        .detach();
}

fn notify_failure(path: &Path, err: &OpenError, window: &mut Window, cx: &mut App) {
    Notice::error(message(err))
        .with_title(translate!("text-editor-failed-title", {
            "name" => isolate(&display_file_name(path))
        }))
        .show(window, cx);
}

fn message(err: &OpenError) -> String {
    match err {
        OpenError::Missing => translate!("text-editor-missing"),
        OpenError::NotRegularFile => translate!("file-not-regular"),
        OpenError::PermissionDenied => translate!("file-error-permission"),
        OpenError::OpensInWatchTower => translate!("text-editor-is-watch-tower"),
        OpenError::NotStarted { program } => {
            translate!("text-editor-not-started", { "program" => isolate(program) })
        }
        OpenError::Other(error) => error.clone(),
    }
}

#[cfg(not(test))]
fn start(path: PathBuf, program: String, _: &App) -> impl Future<Output = Result<(), OpenError>> + use<> {
    let result = watch_tower_platform::editor::open(path, program);
    async move {
        result.recv().await.unwrap_or_else(|_| {
            debug!("The text editor's thread ended without a result");
            Ok(())
        })
    }
}

#[cfg(test)]
fn start(path: PathBuf, program: String, cx: &App) -> impl Future<Output = Result<(), OpenError>> + use<> {
    std::future::ready(stand_in::start(path, program, cx))
}

#[cfg(test)]
pub mod stand_in {
    use super::{App, OpenError, PathBuf};
    use gpui_kit::Global;
    use std::cell::RefCell;

    #[derive(Default)]
    struct StandIn {
        opened: RefCell<Vec<(PathBuf, String)>>,
        fails_with: Option<OpenError>,
    }

    impl Global for StandIn {}

    pub fn install(fails_with: Option<OpenError>, cx: &mut App) {
        cx.set_global(StandIn {
            opened: RefCell::default(),
            fails_with,
        });
    }

    pub fn opened(cx: &App) -> Vec<(PathBuf, String)> {
        cx.global::<StandIn>().opened.borrow().clone()
    }

    pub(super) fn start(path: PathBuf, program: String, cx: &App) -> Result<(), OpenError> {
        let stand_in = cx.global::<StandIn>();
        stand_in.opened.borrow_mut().push((path, program));
        stand_in.fails_with.clone().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_has_a_message() {
        let not_started = message(&OpenError::NotStarted {
            program: "code".to_owned(),
        });

        assert!(not_started.contains("code"), "{not_started}");
        assert_eq!(
            message(&OpenError::Other("xdg-open: exit status: 3".to_owned())),
            "xdg-open: exit status: 3"
        );

        let mut messages: Vec<String> = [
            OpenError::Missing,
            OpenError::NotRegularFile,
            OpenError::PermissionDenied,
            OpenError::OpensInWatchTower,
        ]
        .iter()
        .map(message)
        .collect();

        messages.push(not_started);
        messages.sort();
        messages.dedup();
        assert_eq!(messages.len(), 5, "{messages:?}");
    }
}

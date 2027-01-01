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

use crate::app::application::StartupFiles;
use crate::app::{main_windows, requests};
use crate::commands::actions::register_global_actions;
use crate::commands::recorder::ShortcutRecorder;
use crate::commands::shortcuts;
use crate::controls::watch_keyboard_navigation;
use crate::locale;
use crate::natural_sort;
use crate::session_state::SessionStore;
use crate::state::AppState;
use crate::theme;
use gpui_kit::{App, QuitMode};
use std::path::PathBuf;
use std::thread;
use tracing::{debug, error, info, trace, warn};
use watch_tower_config::{AppConfig, error_field, finish_logging};
use watch_tower_ipc::MAX_FOLDER_FILES;
use watch_tower_ipc::client::OpenFiles;
use watch_tower_ipc::server::{Requests, Server};
use watch_tower_paths::{folders, path_from_file_url};
use watch_tower_platform as app_icon;

/// How this process gets the files for its windows.
#[derive(Debug)]
pub enum Mode {
    /// This process is the server: clients send it their files, and its own
    /// arrive the same way.
    Server(Server, Requests),
    /// A window of its own for these files, which no client finds.
    Standalone(Vec<PathBuf>),
}

fn on_run(config: AppConfig, mode: Mode, cx: &mut App) {
    debug!("Starting the user interface");
    theme::init_gpui_kit(cx);
    cx.set_global(AppState::new(config));
    AppState::flush_on_quit(cx);
    // On macOS, quitting doesn't return to `main`. The future runs after every
    // quit handler is called, so what those log is still written.
    cx.on_app_quit(|_| async { finish_logging() }).detach();

    theme::init_and_watch(cx);

    app_icon::install();
    cx.activate(true);
    trace!("Registering global action handlers");
    register_global_actions(cx);
    shortcuts::apply(cx);
    watch_keyboard_navigation(cx);
    ShortcutRecorder::init(cx);

    SessionStore::init(cx);
    main_windows::init(cx);
    match mode {
        Mode::Server(server, requests) => requests::init(server, requests, cx),
        Mode::Standalone(mut files) => {
            files.sort_by(|a, b| natural_sort::natural_path_cmp(a, b));
            let files = StartupFiles::new(files, cx);
            debug!(%files, "Opening a window of its own");
            main_windows::open_standalone(files, cx);
        }
    }
}

/// The files that `urls` stand for, with folders replaced by their files.
fn files_of_urls(urls: &[String]) -> OpenFiles {
    let paths = urls
        .iter()
        .filter_map(|url| path_from_file_url(url))
        .collect();

    match folders::expand(paths, MAX_FOLDER_FILES, None) {
        Ok(expanded) => {
            for problem in &expanded.problems {
                warn!(%problem, "Skipped a folder");
            }

            OpenFiles {
                paths: expanded.files,
                ..OpenFiles::default()
            }
        }
        Err(err) => OpenFiles {
            too_many_files: Some(err.count),
            ..OpenFiles::default()
        },
    }
}

/// Opens files chosen in Finder or dropped on the Dock icon, which macOS sends
/// as URLs, possibly before the application has started. A thread of its own
/// reads them, as the background executor isn't available yet.
fn open_urls(server: Server, urls: Vec<String>) {
    info!(urls = urls.len(), "Asked to open files");
    let reader = move || {
        let files = files_of_urls(&urls);
        if !files.paths.is_empty() || files.too_many_files.is_some() {
            server.open_own_files(files);
        }
    };

    if let Err(err) = thread::Builder::new()
        .name("open-urls".to_owned())
        .spawn(reader)
    {
        error!(error = error_field(&err), "Couldn't open the files");
    }
}

/// Starts the application and opens its windows. Returns when the
/// application quits.
pub fn run(app_config: AppConfig, mode: Mode) {
    locale::apply(&app_config.config().locale);

    let application = gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        // `main_windows` quits when the last window closes.
        .with_quit_mode(QuitMode::Explicit);

    // Clicking the Dock icon of an application kept running without windows.
    application.on_reopen(main_windows::reopen);
    if let Mode::Server(server, _) = &mode {
        let server = server.clone();
        application.on_open_urls(move |urls| open_urls(server.clone(), urls));
    }

    application.run(|cx: &mut App| on_run(app_config, mode, cx));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn url_of(path: &Path) -> String {
        format!("file://{}", path.display()).replace(' ', "%20")
    }

    #[test]
    fn urls_open_files_and_the_files_of_folders() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (named, folder) = (tmp.path().join("my app.log"), tmp.path().join("logs"));
        let inside = folder.join("a.log");
        fs::create_dir(&folder).expect("create the folder");
        fs::write(&inside, "").expect("write the log");
        let urls = [url_of(&named), url_of(&folder), "https://example.com".to_owned()];
        assert_eq!(files_of_urls(&urls).paths, [named, inside]);
    }

    #[test]
    fn urls_of_folders_with_too_many_files_open_none() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        for ix in 0..=MAX_FOLDER_FILES {
            fs::write(tmp.path().join(ix.to_string()), "").expect("write the log");
        }

        let files = files_of_urls(&[url_of(tmp.path())]);
        assert_eq!(files.too_many_files, Some(MAX_FOLDER_FILES + 1));
        assert_eq!(files.paths, Vec::<PathBuf>::new());
    }
}

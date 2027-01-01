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

use crate::notice::Notice;
use gpui_kit::{App, Window};
use std::future::Future;
use tracing::{debug, info, warn};
use watch_tower_config::error_field;
use watch_tower_localization::translate;
use watch_tower_platform::command_line::{InstallError, LINK};

pub fn install(window: &mut Window, cx: &mut App) {
    info!(link = LINK, "Installing the command line tool");
    let installed = start(translate!("install-command-prompt"), cx);
    window
        .spawn(cx, async move |cx| {
            let result = installed.await;
            if let Err(err) = &result {
                warn!(
                    error = error_field(err),
                    "Couldn't install the command line tool"
                );
            }

            let Some(notice) = notice(result) else {
                return;
            };

            if cx.update(|window, cx| notice.show(window, cx)).is_err() {
                debug!("The window closed before it could tell about the command line tool");
            }
        })
        .detach();
}

fn notice(result: Result<(), InstallError>) -> Option<Notice> {
    let message = match result {
        Ok(()) => return Some(Notice::success(translate!("install-command-done"))),
        Err(InstallError::Cancelled) => return None,
        Err(InstallError::NotInstalled) => translate!("install-command-not-installed"),
        Err(InstallError::Taken) => translate!("install-command-taken", { "path" => LINK }),
        Err(InstallError::Other(error)) => error,
    };

    Some(Notice::error(message).with_title(translate!("install-command-failed-title")))
}

#[cfg(not(test))]
fn start(message: String, _: &App) -> impl Future<Output = Result<(), InstallError>> + use<> {
    let result = watch_tower_platform::command_line::install(message);
    async move {
        result
            .recv()
            .await
            .unwrap_or_else(|err| Err(InstallError::Other(err.to_string())))
    }
}

#[cfg(test)]
fn start(_: String, cx: &App) -> impl Future<Output = Result<(), InstallError>> + use<> {
    std::future::ready(cx.global::<tests::StandIn>().0.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::{Root, WindowExt as _};
    use gpui_kit::prelude::*;
    use gpui_kit::{Global, TestAppContext, div};

    pub(super) struct StandIn(pub(super) Result<(), InstallError>);

    impl Global for StandIn {}

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn every_result_but_cancelling_is_shown(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| Blank);
            Root::new(view, window, cx)
        });

        let mut shown = 0;
        for (result, is_shown) in [
            (Ok(()), true),
            (Err(InstallError::Cancelled), false),
            (Err(InstallError::NotInstalled), true),
            (Err(InstallError::Taken), true),
            (Err(InstallError::Other("no space".to_owned())), true),
        ] {
            let case = format!("{result:?}");
            cx.update(|window, cx| {
                cx.set_global(StandIn(result));
                install(window, cx);
            });

            cx.run_until_parked();
            shown += usize::from(is_shown);
            let count = cx.update(|window, cx| window.notifications(cx).len());
            assert_eq!(count, shown, "{case}");
        }
    }
}

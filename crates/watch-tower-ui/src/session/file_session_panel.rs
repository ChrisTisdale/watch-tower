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

use crate::controls::{display_file_name, display_path};
use crate::highlight_engine::{MIN_TEXT_CONTRAST, ensure_contrast};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window, div,
};
use std::path::{Path, PathBuf};
use tracing::{info, trace};

/// One open file, shown in a tab. Tailing isn't ported yet, so the tab shows
/// the file's path in place of its log view.
#[derive(Debug)]
pub struct FileSessionPanel {
    path: PathBuf,
    title: SharedString,
    focus_handle: FocusHandle,
}

impl FileSessionPanel {
    pub fn new(path: PathBuf, cx: &Context<Self>) -> Self {
        info!(path = %path.display(), "Creating FileSessionPanel");
        let title: SharedString = display_file_name(&path).into();
        Self {
            path,
            title,
            focus_handle: cx.focus_handle(),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl EventEmitter<PanelEvent> for FileSessionPanel {}

impl Focusable for FileSessionPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for FileSessionPanel {
    fn panel_name(&self) -> &'static str {
        "FileSessionPanel"
    }

    fn closable(&self, _cx: &App) -> bool {
        true
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        trace!(path = %self.path.display(), active, "FileSessionPanel set_active");
        cx.notify();
    }
}

impl Panel for FileSessionPanel {
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.title.clone()
    }

    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    fn title_bar(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for FileSessionPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = ensure_contrast(theme.muted_foreground, theme.background, MIN_TEXT_CONTRAST);
        v_flex()
            .id("file-session-panel")
            .track_focus(&self.focus_handle)
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .bg(theme.background)
            .child(div().text_lg().child(self.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(display_path(&self.path)),
            )
    }
}

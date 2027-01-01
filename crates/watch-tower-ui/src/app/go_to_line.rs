/*
 * watch-tower
 * Copyright (C) 2027 Chris Tisdale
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

use crate::controls::readable;
use crate::pointer_exit::RestingPointer;
use crate::session::file_session_panel::FileSessionPanel;
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Rems, TestSupportExt as _, Window, div, rems, text};
use tracing::debug;
use watch_tower_localization::{parse_line_number, translate};

/// In text sizes, so the messages fit whatever the size is.
const DIALOG_WIDTH: Rems = rems(20.0);
const EXAMPLE_LINE: u32 = 48_210;

struct LinePrompt {
    session: Entity<FileSessionPanel>,
    input: Entity<InputState>,
    invalid: bool,
}

impl LinePrompt {
    fn new(session: Entity<FileSessionPanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.invalid = false;
                cx.notify();
            }
        })
        .detach();

        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self {
            session,
            input,
            invalid: false,
        }
    }

    fn submit(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(line) = parse_line_number(&self.input.read(cx).value()) else {
            debug!("The text typed isn't a line number");
            self.invalid = true;
            cx.notify();
            return false;
        };

        let session = self.session.clone();
        if session.read(cx).line_count(cx) == 0 && !session.read(cx).is_indexing(cx) {
            debug!(line, "The log has no lines to go to");
            return false;
        }

        session.update(cx, |session, cx| session.jump_to_line(line - 1, cx));
        // The open dialog keeps the focus inside it.
        window.defer(cx, move |window, cx| {
            session.update(cx, |session, cx| session.focus_log(window, cx));
        });

        true
    }

    fn message(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let session = self.session.read(cx);
        let line = div()
            .id("go-to-line-message")
            .test_support()
            .self_start()
            .text_xs()
            .whitespace_nowrap();

        if self.invalid {
            let message = translate!("go-to-line-invalid", { "example" => EXAMPLE_LINE });
            return line
                .text_color(readable(theme.danger, cx))
                .child(LiveRegion::new("go-to-line-invalid", message).assertive());
        }

        let hint = if session.is_indexing(cx) {
            translate!("go-to-line-indexing")
        } else {
            translate!("go-to-line-range", { "last" => session.line_count(cx) })
        };

        line.text_color(readable(theme.muted_foreground, cx))
            .child(text!(hint))
    }
}

impl Render for LinePrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Input::new(&self.input)
                            .small()
                            .focus_bordered(false)
                            .aria_label(translate!("go-to-line-field"))
                            .when(self.invalid, |input| input.border_color(danger)),
                    )
                    .child(
                        Button::new("go-to-line-confirm")
                            .small()
                            .primary()
                            .label(translate!("go-to-line-confirm"))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(Confirm { secondary: false }), cx);
                            }),
                    ),
            )
            .child(self.message(cx))
    }
}

pub fn open(session: &Entity<FileSessionPanel>, pointer: &RestingPointer, window: &mut Window, cx: &mut App) {
    debug!("Asking for a line to go to");
    let prompt = cx.new(|cx| LinePrompt::new(session.clone(), window, cx));
    let pointer = pointer.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let prompt = prompt.clone();
        let pointer = pointer.clone();
        dialog
            .w(DIALOG_WIDTH.to_pixels(window.rem_size()))
            .p_3()
            .title(translate!("go-to-line-title"))
            .child(prompt.clone())
            .on_ok(move |_, window, cx| prompt.update(cx, |prompt, cx| prompt.submit(window, cx)))
            .on_close(move |_, window, cx| pointer.rest(window, cx))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_read::held;
    use crate::style::SEARCH_PANE_HEIGHT;
    use crate::test_support::{app_state, assert_controls_are_named, settle};
    use gpui_kit::component::{Root, Theme};
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt};
    use gpui_kit::{Bounds, Focusable as _, Pixels, Role, TestAppContext, VisualTestContext, px};
    use std::path::Path;

    const LINES: usize = 1_500;

    fn show_log<'a>(cx: &'a mut TestAppContext, path: &Path) -> (Entity<FileSessionPanel>, &'a mut VisualTestContext) {
        let dir = path.parent().expect("the log is in a folder");
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(app_state(dir));
        });

        let mut panel = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| FileSessionPanel::new(path.to_path_buf(), SEARCH_PANE_HEIGHT, window, cx));
            panel = Some(view.clone());
            Root::new(view, window, cx)
        });

        cx.simulate_accessibility_activation();
        cx.update(|window, _| window.activate_window());
        settle(cx);
        (panel.expect("the window was built"), cx)
    }

    fn open_prompt<'a>(
        cx: &'a mut TestAppContext,
        dir: &Path,
        lines: usize,
    ) -> (Entity<FileSessionPanel>, &'a mut VisualTestContext) {
        let path = dir.join("app.log");
        std::fs::write(&path, "line\n".repeat(lines)).expect("write the log");
        let (panel, cx) = show_log(cx, &path);
        ask(&panel, cx);
        (panel, cx)
    }

    fn ask(panel: &Entity<FileSessionPanel>, cx: &mut VisualTestContext) {
        cx.update(|window, cx| open(panel, &RestingPointer::default(), window, cx));
        draw(cx);
    }

    fn draw(cx: &mut VisualTestContext) {
        settle(cx);
        cx.update(TestWindowExt::render_frame);
    }

    fn enter(cx: &mut VisualTestContext, text: &str) {
        cx.update(|window, cx| window.input(text, cx));
        cx.simulate_keystrokes("enter");
        draw(cx);
    }

    fn is_open(cx: &mut VisualTestContext) -> bool {
        cx.update(WindowExt::has_active_dialog)
    }

    fn says(cx: &mut VisualTestContext, message: &str) -> bool {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window
                .debug_a11y_tree_json()
                .expect("accessibility is active")
                .contains(message)
        })
    }

    fn selected(panel: &Entity<FileSessionPanel>, cx: &VisualTestContext) -> Vec<usize> {
        panel.read_with(cx, |panel, cx| panel.log_view().read(cx).position().1)
    }

    #[gpui_kit::test]
    fn a_number_shows_its_line_and_stops_following(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        assert!(says(
            cx,
            &translate!("go-to-line-range", { "last" => LINES })
        ));

        let log = panel.read_with(cx, |panel, _| panel.log_view().clone());
        log.update(cx, |log, cx| log.set_follow_tail(true, cx));
        enter(cx, "1,234");
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), [1_233]);
        assert!(!log.read_with(cx, |log, _| log.is_following()));
        assert!(cx.update(|window, _| window.try_find(("log-row", 1_233_usize)).is_some()));
        assert!(cx.update(|window, cx| log.focus_handle(cx).is_focused(window)));

        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        cx.simulate_keystrokes("down");
        assert_eq!(selected(&panel, cx), [1_234], "the keys go on from there");
    }

    #[gpui_kit::test]
    fn the_keys_move_from_the_line_in_a_window_that_is_not_active(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        cx.deactivate_window();
        enter(cx, "1,234");
        cx.update(|_, cx| crate::commands::shortcuts::apply(cx));
        cx.simulate_keystrokes("down");
        assert_eq!(selected(&panel, cx), [1_234]);
    }

    #[gpui_kit::test]
    fn a_number_past_the_end_shows_the_last_line(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        enter(cx, "99999999999999999999999");
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), [LINES - 1]);
    }

    #[gpui_kit::test]
    fn text_that_is_no_line_number_is_reported_until_it_changes(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        let invalid = translate!("go-to-line-invalid", { "example" => EXAMPLE_LINE });
        assert!(!says(cx, &invalid));
        enter(cx, "0");
        assert!(is_open(cx));
        assert!(says(cx, &invalid));
        assert_eq!(selected(&panel, cx), Vec::<usize>::new());

        cx.simulate_keystrokes("backspace");
        draw(cx);
        assert!(!says(cx, &invalid));
        enter(cx, "7");
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), [6]);
    }

    fn message_in_dialog(cx: &mut VisualTestContext) -> (Bounds<Pixels>, Bounds<Pixels>) {
        cx.update(|window, cx| {
            window.render_frame(cx);
            (
                window.find("go-to-line-message").bounds(),
                window.find("surface").bounds(),
            )
        })
    }

    fn check_messages_fit(cx: &mut TestAppContext, text_size: Pixels) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "line\n".repeat(LINES)).expect("write the log");
        held::stop_responding(&path);
        let (panel, cx) = show_log(cx, &path);
        cx.update(|_, cx| Theme::global_mut(cx).font_size = text_size);
        ask(&panel, cx);
        assert!(says(cx, &translate!("go-to-line-indexing")));
        let indexing = message_in_dialog(cx);

        enter(cx, "0");
        let invalid = message_in_dialog(cx);

        held::respond(&path);
        settle(cx);
        cx.simulate_keystrokes("backspace");
        draw(cx);
        assert!(says(
            cx,
            &translate!("go-to-line-range", { "last" => LINES })
        ));
        let range = message_in_dialog(cx);

        for (message, dialog) in [indexing, invalid, range] {
            assert_eq!(dialog, range.1);
            assert!(message.size.width > px(0.0));
            assert!(
                message.right() < dialog.right() - text_size * 0.75,
                "{message:?}"
            );
            assert!(message.bottom() < dialog.bottom(), "{message:?}");
        }
    }

    #[gpui_kit::test]
    fn every_message_fits_without_resizing_the_dialog(cx: &mut TestAppContext) {
        check_messages_fit(cx, px(16.0));
    }

    #[gpui_kit::test]
    fn every_message_fits_at_a_large_text_size(cx: &mut TestAppContext) {
        check_messages_fit(cx, px(24.0));
    }

    #[gpui_kit::test]
    fn the_buttons_are_named_and_work(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        cx.update(assert_controls_are_named);
        let dialog = cx.update(|window, _| {
            window.find_all_by_role(Role::Dialog)[0]
                .label()
                .map(str::to_owned)
        });
        assert_eq!(dialog, Some(translate!("go-to-line-title")));
        assert!(says(cx, &translate!("go-to-line-field")));

        cx.update(|window, cx| window.input("20", cx));
        cx.update(|window, cx| window.within("surface").click("close", cx));
        draw(cx);
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), Vec::<usize>::new());

        ask(&panel, cx);
        cx.update(|window, cx| window.input("20", cx));
        cx.update(|window, cx| window.click("go-to-line-confirm", cx));
        draw(cx);
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), [19]);
    }

    #[gpui_kit::test]
    fn escape_closes_the_prompt(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (panel, cx) = open_prompt(cx, tmp.path(), LINES);
        cx.update(|window, cx| window.input("20", cx));
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), Vec::<usize>::new());
    }

    #[gpui_kit::test]
    fn an_empty_log_has_no_line_to_go_to(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let (_panel, cx) = open_prompt(cx, tmp.path(), 0);
        let empty = translate!("go-to-line-range", { "last" => 0_usize });
        assert!(says(cx, &empty));
        enter(cx, "1");
        assert!(is_open(cx));
        assert!(says(cx, &empty));
    }

    #[gpui_kit::test]
    fn a_line_asked_for_while_the_log_is_indexed_is_shown_after_it(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("app.log");
        std::fs::write(&path, "line\n".repeat(LINES)).expect("write the log");
        held::stop_responding(&path);
        let (panel, cx) = show_log(cx, &path);
        ask(&panel, cx);
        assert!(says(cx, &translate!("go-to-line-indexing")));
        enter(cx, "1234");
        assert!(!is_open(cx));
        assert_eq!(selected(&panel, cx), Vec::<usize>::new());

        held::respond(&path);
        settle(cx);
        settle(cx);
        assert_eq!(selected(&panel, cx), [1_233]);
    }
}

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

use crate::style::{NOTICE_WIDTH, STATUS_BAR_HEIGHT};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, Theme, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, Window, div, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use watch_tower_localization::translate;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTimeout {
    After(Duration),
    Never,
}

impl Default for NoticeTimeout {
    fn default() -> Self {
        Self::After(Duration::from_secs(5))
    }
}

type ActionHandler = Rc<dyn Fn(&mut Window, &mut App)>;

struct NoticeAction {
    id: &'static str,
    label: SharedString,
    closes: bool,
    run: ActionHandler,
}
pub struct Notice {
    kind: Option<NotificationType>,
    title: Option<SharedString>,
    message: SharedString,
    details: Option<SharedString>,
    timeout: NoticeTimeout,
    actions: Vec<NoticeAction>,
}

struct NoticeId;

impl gpui_kit::prelude::FluentBuilder for Notice {}

impl Notice {
    pub fn plain(message: impl Into<SharedString>) -> Self {
        Self {
            kind: None,
            title: None,
            message: message.into(),
            details: None,
            timeout: NoticeTimeout::default(),
            actions: Vec::new(),
        }
    }

    pub fn warning(message: impl Into<SharedString>) -> Self {
        Self {
            kind: Some(NotificationType::Warning),
            ..Self::plain(message)
        }
    }

    pub fn error(message: impl Into<SharedString>) -> Self {
        Self {
            kind: Some(NotificationType::Error),
            ..Self::plain(message)
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    #[must_use]
    pub fn with_details(mut self, details: impl Into<SharedString>) -> Self {
        self.details = Some(details.into());
        self
    }

    #[must_use]
    pub const fn with_timeout(mut self, timeout: NoticeTimeout) -> Self {
        self.timeout = timeout;
        self
    }
    #[must_use]
    pub fn with_action(
        self,
        id: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.push_action(id, label.into(), false, Rc::new(run))
    }
    #[must_use]
    pub fn with_closing_action(
        self,
        id: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.push_action(id, label.into(), true, Rc::new(run))
    }

    fn push_action(mut self, id: &'static str, label: SharedString, closes: bool, run: ActionHandler) -> Self {
        self.actions.push(NoticeAction {
            id,
            label,
            closes,
            run,
        });
        self
    }

    pub fn show(self, window: &mut Window, cx: &mut App) {
        static NEXT_KEY: AtomicU64 = AtomicU64::new(0);
        let key = SharedString::from(NEXT_KEY.fetch_add(1, Ordering::Relaxed).to_string());

        let layout = &mut Theme::global_mut(cx).notification;
        layout.width = NOTICE_WIDTH;
        layout.margins.bottom = STATUS_BAR_HEIGHT + px(12.0);

        let Self {
            kind,
            title,
            message,
            details,
            timeout,
            actions,
        } = self;
        let details_open = Rc::new(Cell::new(false));
        let notification = Notification::new()
            .id1::<NoticeId>(key.clone())
            .message(message)
            .placement(Anchor::BottomRight)
            .autohide(false)
            .when_some(kind, Notification::with_type)
            .when_some(title, Notification::title)
            .content(move |_, _, cx| render_buttons(&actions, details.as_ref(), &details_open, cx));
        window.push_notification(notification, cx);

        if let NoticeTimeout::After(timeout) = timeout {
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(timeout).await;
                    cx.update(|window, cx| window.remove_notification1::<NoticeId>(key, cx))
                        .ok();
                })
                .detach();
        }
    }
}

fn render_buttons(
    actions: &[NoticeAction],
    details: Option<&SharedString>,
    details_open: &Rc<Cell<bool>>,
    cx: &Context<Notification>,
) -> AnyElement {
    let open = details_open.get();
    let buttons = actions.iter().map(|action| {
        let run = Rc::clone(&action.run);
        let closes = action.closes;
        Button::new(action.id)
            .small()
            .outline()
            .label(action.label.clone())
            .on_click(cx.listener(move |notification, _, window, cx| {
                run(window, cx);
                if closes {
                    notification.dismiss(window, cx);
                }
            }))
    });
    v_flex()
        .gap_2()
        .pt_2()
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(buttons)
                .when(details.is_some(), |this| {
                    let details_open = Rc::clone(details_open);
                    this.child(
                        Button::new("notice-details")
                            .small()
                            .ghost()
                            .label(translate!("notice-details"))
                            .selected(open)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                details_open.set(!details_open.get());
                                cx.notify();
                            })),
                    )
                })
                .child(
                    Button::new("notice-dismiss")
                        .small()
                        .ghost()
                        .label(translate!("notice-dismiss"))
                        .on_click(cx.listener(|notification, _, window, cx| notification.dismiss(window, cx))),
                ),
        )
        .when_some(details.filter(|_| open), |this, details| {
            this.child(
                div()
                    .id("notice-details-text")
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(details.clone()),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Notice, NoticeTimeout};
    use crate::test_support::assert_controls_are_named;
    use gpui_kit::component::{Root, WindowExt as _};
    use gpui_kit::{AppContext as _, Context, IntoElement, Render, TestAppContext, VisualTestContext, Window, div};
    use std::time::Duration;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn window(cx: &mut TestAppContext) -> &mut VisualTestContext {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| Blank);
            Root::new(view, window, cx)
        });
        cx
    }

    fn shown(cx: &mut VisualTestContext) -> usize {
        cx.update(|window, cx| window.notifications(cx).len())
    }

    fn wait(cx: &VisualTestContext, time: Duration) {
        cx.background_executor.advance_clock(time);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn a_notice_closes_after_its_own_timeout(cx: &mut TestAppContext) {
        let cx = window(cx);
        cx.update(|window, cx| {
            Notice::warning("first")
                .with_timeout(NoticeTimeout::After(Duration::from_secs(30)))
                .show(window, cx);
        });
        wait(cx, Duration::from_secs(20));
        cx.update(|window, cx| {
            Notice::warning("second")
                .with_timeout(NoticeTimeout::After(Duration::from_secs(30)))
                .show(window, cx);
        });
        wait(cx, Duration::from_secs(9));
        assert_eq!(shown(cx), 2);

        wait(cx, Duration::from_secs(1));
        wait(cx, Duration::from_secs(1));
        assert_eq!(shown(cx), 1);

        wait(cx, Duration::from_secs(20));
        wait(cx, Duration::from_secs(1));
        assert_eq!(shown(cx), 0);
    }

    #[gpui_kit::test]
    fn a_notice_closes_by_default(cx: &mut TestAppContext) {
        let cx = window(cx);
        cx.update(|window, cx| Notice::plain("brief").show(window, cx));
        wait(cx, Duration::from_secs(4));
        assert_eq!(shown(cx), 1);

        wait(cx, Duration::from_secs(1));
        wait(cx, Duration::from_secs(1));
        assert_eq!(shown(cx), 0);
    }

    #[gpui_kit::test]
    fn a_notice_without_a_timeout_stays_until_dismissed(cx: &mut TestAppContext) {
        let cx = window(cx);
        cx.update(|window, cx| {
            Notice::plain("kept")
                .with_timeout(NoticeTimeout::Never)
                .show(window, cx);
        });
        wait(cx, Duration::from_secs(3600));
        assert_eq!(shown(cx), 1);

        cx.update(|window, cx| {
            let notices = window.notifications(cx);
            let notice = notices.first().expect("the notice is shown").clone();
            notice.update(cx, |notice, cx| notice.dismiss(window, cx));
        });
        cx.run_until_parked();
        wait(cx, Duration::from_secs(1));
        assert_eq!(shown(cx), 0);
    }

    #[gpui_kit::test]
    fn a_notice_names_its_buttons(cx: &mut TestAppContext) {
        let cx = window(cx);
        cx.update(|window, cx| {
            Notice::error("failed")
                .with_details("why")
                .with_action("open", "Open", |_, _| {})
                .with_timeout(NoticeTimeout::Never)
                .show(window, cx);
        });
        cx.run_until_parked();
        assert!(cx.update(assert_controls_are_named) >= 3);
    }
}

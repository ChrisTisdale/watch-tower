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

//! Platform integration: the application ID, the application icon at
//! runtime, [detaching](launch) from the terminal, the [endpoint](ipc) through
//! which later launches reach the running process, bringing a window to the
//! front for a later launch on Wayland, finding the window at the pointer on
//! macOS, opening a file in a text [editor], [cancelling](blocked_io) the I/O
//! of a blocked thread, and the look of the
//! [KDE Plasma](plasma) desktop.
//!
//! Each platform takes the icon differently:
//!
//! - macOS shows the icon of the application bundle in the Dock. When the
//!   executable runs outside a bundle, as it does under `cargo run`, the icon
//!   is set on the running application instead.
//! - Windows reads the icon from the executable's resources, which the build
//!   script embeds.
//! - On Linux and FreeBSD, Wayland compositors don't take an icon from the
//!   window. They match the window's application ID, [`APP_ID`], to an
//!   installed desktop entry of the same name and show that entry's themed
//!   icon; `resources/linux/install.sh` installs both. Builds with the `x11`
//!   feature also run under X11, where the ID becomes the window class and
//!   the icon is set on each window as well.

pub mod blocked_io;
#[cfg(target_os = "macos")]
pub mod command_line;
pub mod editor;
pub mod ipc;
pub mod launch;
pub mod plasma;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod wayland;

/// Asks the system to bring `window` to the front with the activation token
/// of a later launch. Only Wayland takes such a token; elsewhere this sends
/// nothing and returns `false`.
///
/// # Errors
///
/// Talking to the compositor failed.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub use wayland::activate_with_token;

/// Asks the system to bring `window` to the front with the activation token
/// of a later launch. Only Wayland takes such a token; elsewhere this sends
/// nothing and returns `false`.
///
/// # Errors
///
/// Never on this platform.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub const fn activate_with_token(
    _window: &(impl raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle),
    _token: &str,
) -> std::io::Result<bool> {
    Ok(false)
}

/// The application ID: the Wayland `app_id`, the X11 window class, and the
/// name of the desktop entry and themed icon under `resources/linux/`.
pub const APP_ID: &str = "io.github.christisdale.WatchTower";

#[cfg(target_os = "macos")]
pub use macos::set_dock_icon as install;

#[cfg(target_os = "macos")]
pub use macos::{WindowFrame, own_window_at_pointer};

/// Sets the application icon for platforms that take it from the running process.
#[cfg(not(target_os = "macos"))]
pub fn install() {
    tracing::trace!("The application icon is not set on the running process on this platform");
}

/// The icon to set on each window, where the platform takes one.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[must_use]
pub fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    const PNG: &[u8] = include_bytes!("../../../resources/icons/watch-tower.png");
    match image::load_from_memory_with_format(PNG, image::ImageFormat::Png) {
        Ok(icon) => Some(std::sync::Arc::new(icon.into_rgba8())),
        Err(err) => {
            tracing::warn!(
                error = error_field(&err),
                "Failed to decode the window icon"
            );

            None
        }
    }
}

/// The icon to set on each window, where the platform takes one.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
#[must_use]
pub const fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    None
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::AllocAnyThread as _;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSImage, NSWindow};
    use objc2_foundation::NSData;

    const ICNS: &[u8] = include_bytes!("../../../resources/icons/watch-tower.icns");

    /// Where a window is, from the top-left corner of its display.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct WindowFrame {
        /// The distance from the display's left edge.
        pub x: f64,
        /// The distance from the display's top edge.
        pub y: f64,
        /// The window's width.
        pub width: f64,
        /// The window's height, with its title bar.
        pub height: f64,
    }

    /// Finds this application's window at the pointer. `None` if another
    /// application's window is in front there, or no window at all.
    #[must_use]
    pub fn own_window_at_pointer() -> Option<WindowFrame> {
        let mtm = MainThreadMarker::new()?;
        let pointer = NSEvent::mouseLocation();
        let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(pointer, 0, mtm);
        let window = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number)?;
        let frame = window.frame();
        let screen = window.screen()?.frame();
        let top = (screen.origin.y + screen.size.height) - (frame.origin.y + frame.size.height);
        Some(WindowFrame {
            x: frame.origin.x - screen.origin.x,
            y: top,
            width: frame.size.width,
            height: frame.size.height,
        })
    }

    /// Sets the Dock icon of the running application.
    pub fn set_dock_icon() {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("The Dock icon can only be set from the main thread");
            return;
        };

        let data = NSData::with_bytes(ICNS);
        let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
            tracing::warn!("Failed to decode the Dock icon");
            return;
        };

        let app = NSApplication::sharedApplication(mtm);

        #[expect(
            unsafe_code,
            reason = "AppKit's icon setter is unsafe; it is the only unsafe call"
        )]
        // SAFETY: called on the main thread with a valid, retained image.
        unsafe {
            app.setApplicationIconImage(Some(&image));
        }
    }
}

/// An error as a log field, with its sources.
#[must_use]
pub fn error_field<'a>(error: &'a (dyn std::error::Error + 'static)) -> &'a (dyn std::error::Error + 'static) {
    error
}

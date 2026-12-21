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

//! The color scheme and fonts set in KDE Plasma's System Settings.
//!
//! KDE applications read them from `kdeglobals`, a set of INI files in which
//! the user's own file overrides the desktop theme's defaults and those
//! override the system's. When none of the files has the colors themselves,
//! they name a color scheme file that does.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const GLOBALS_FILE: &str = "kdeglobals";
const DEFAULT_FONT: &str = "Noto Sans";
const DEFAULT_FIXED_FONT: &str = "Hack";

/// An opaque color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    /// The red channel.
    pub red: u8,
    /// The green channel.
    pub green: u8,
    /// The blue channel.
    pub blue: u8,
}

impl Rgb {
    /// Parses a color as KDE writes it: `r,g,b`, with an optional alpha that
    /// is ignored, or `#rrggbb`.
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some(hex) = text.strip_prefix('#') {
            let channel = |range| u8::from_str_radix(hex.get(range)?, 16).ok();
            return (hex.len() == 6)
                .then(|| {
                    Some(Self {
                        red: channel(0..2)?,
                        green: channel(2..4)?,
                        blue: channel(4..6)?,
                    })
                })
                .flatten();
        }
        let mut channels = text.split(',').map(|channel| channel.trim().parse().ok());
        Some(Self {
            red: channels.next()??,
            green: channels.next()??,
            blue: channels.next()??,
        })
    }

    /// This color with `percent` of `other` mixed into it.
    #[must_use]
    pub fn mix(self, other: Self, percent: u8) -> Self {
        let percent = u16::from(percent.min(100));
        let channel = |from: u8, to: u8| {
            let mixed = (u16::from(from) * (100 - percent) + u16::from(to) * percent) / 100;
            u8::try_from(mixed).unwrap_or(u8::MAX)
        };
        Self {
            red: channel(self.red, other.red),
            green: channel(self.green, other.green),
            blue: channel(self.blue, other.blue),
        }
    }

    /// Whether light text belongs on this color.
    #[must_use]
    pub fn is_dark(self) -> bool {
        let luma = u32::from(self.red) * 299 + u32::from(self.green) * 587 + u32::from(self.blue) * 114;
        luma < 128 * 1000
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.red, self.green, self.blue)
    }
}

/// The colors Plasma gives one kind of surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    /// The surface itself.
    pub background: Rgb,
    /// Text on the surface.
    pub foreground: Rgb,
}

impl std::fmt::Display for Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} on {}", self.foreground, self.background)
    }
}

/// The parts of a Plasma color scheme, and the fonts, an application's look
/// is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlasmaLook {
    /// Window backgrounds, toolbars and status bars.
    pub window: Surface,
    /// Content such as lists and text.
    pub view: Surface,
    /// The background of every other row of a list.
    pub view_alternate: Rgb,
    /// Buttons.
    pub button: Surface,
    /// The title bar area, with the menu bar.
    pub header: Surface,
    /// Selected items, in the accent color.
    pub selection: Surface,
    /// Secondary text.
    pub inactive: Rgb,
    /// Links.
    pub link: Rgb,
    /// Errors.
    pub negative: Rgb,
    /// Warnings.
    pub neutral: Rgb,
    /// Success.
    pub positive: Rgb,
    /// The outline of the control with the keyboard focus.
    pub focus: Rgb,
    /// The highlight of the control under the pointer.
    pub hover: Rgb,
    /// The family of the general font.
    pub font: String,
    /// The family of the fixed width font.
    pub fixed_font: String,
}

impl std::fmt::Display for PlasmaLook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "window {}, view {}, alternate rows {}, button {}, header {}, selection {}, \
             inactive {}, link {}, negative {}, neutral {}, positive {}, focus {}, hover {}, \
             font {}, fixed font {}",
            self.window,
            self.view,
            self.view_alternate,
            self.button,
            self.header,
            self.selection,
            self.inactive,
            self.link,
            self.negative,
            self.neutral,
            self.positive,
            self.focus,
            self.hover,
            self.font,
            self.fixed_font
        )
    }
}

/// Merged `kdeglobals` files: values by group and key.
#[derive(Debug, Default)]
struct Globals(HashMap<(String, String), String>);

impl Globals {
    /// Adds the values of an INI file, over those already there.
    fn merge(&mut self, text: &str) {
        let mut group = String::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(header) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                // A nested group, `[Colors:Header][Inactive]`, keeps its
                // inner brackets and so stays apart from its parent.
                header.clone_into(&mut group);
            } else if let Some((key, value)) = line.split_once('=') {
                // A key may carry flags: `font[$i]`.
                let key = key.split('[').next().unwrap_or(key).trim();
                self.0
                    .insert((group.clone(), key.to_owned()), value.trim().to_owned());
            }
        }
    }

    fn get(&self, group: &str, key: &str) -> Option<&str> {
        self.0
            .get(&(group.to_owned(), key.to_owned()))
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    fn color(&self, group: &str, key: &str) -> Option<Rgb> {
        self.get(&format!("Colors:{group}"), key)
            .and_then(Rgb::parse)
    }

    fn surface(&self, group: &str) -> Option<Surface> {
        Some(Surface {
            background: self.color(group, "BackgroundNormal")?,
            foreground: self.color(group, "ForegroundNormal")?,
        })
    }

    /// The family of a font, which is saved as `family,size,...`.
    fn font_family(&self, key: &str, default: &str) -> String {
        self.get("General", key)
            .and_then(|font| font.split(',').next())
            .map(str::trim)
            .filter(|family| !family.is_empty())
            .unwrap_or(default)
            .to_owned()
    }

    fn look(&self) -> Option<PlasmaLook> {
        let window = self.surface("Window")?;
        let view = self.surface("View")?;
        let selection = self.surface("Selection")?;
        let view_color = |key, fallback| self.color("View", key).unwrap_or(fallback);
        Some(PlasmaLook {
            window,
            view,
            view_alternate: view_color("BackgroundAlternate", view.background),
            button: self.surface("Button").unwrap_or(window),
            // Schemes older than Plasma 5.21 have no header colors.
            header: self.surface("Header").unwrap_or(window),
            selection,
            inactive: view_color("ForegroundInactive", view.foreground),
            link: view_color("ForegroundLink", selection.background),
            negative: self.color("View", "ForegroundNegative")?,
            neutral: self.color("View", "ForegroundNeutral")?,
            positive: self.color("View", "ForegroundPositive")?,
            focus: view_color("DecorationFocus", selection.background),
            hover: view_color("DecorationHover", selection.background),
            font: self.font_family("font", DEFAULT_FONT),
            fixed_font: self.font_family("fixed", DEFAULT_FIXED_FONT),
        })
    }
}

/// The folders KDE reads settings and color schemes from, the ones that take
/// precedence first.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Directories {
    config: Vec<PathBuf>,
    data: Vec<PathBuf>,
}

impl Directories {
    fn from_env(home: &Path, get: impl Fn(&str) -> Option<OsString>) -> Self {
        // The XDG Base Directory specification says to ignore relative paths.
        let dir = |var: &str, default: &str| {
            get(var)
                .map(PathBuf::from)
                .filter(|dir| dir.is_absolute())
                .unwrap_or_else(|| home.join(default))
        };
        let dirs = |var: &str, default: &str| -> Vec<PathBuf> {
            let value = get(var)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.into());
            std::env::split_paths(&value)
                .filter(|dir| dir.is_absolute())
                .collect()
        };
        let user_config = dir("XDG_CONFIG_HOME", ".config");
        // Plasma puts the desktop theme's defaults in `kdedefaults` and adds
        // it to XDG_CONFIG_DIRS, which not every way to start an application
        // passes on.
        let defaults = user_config.join("kdedefaults");
        let mut config = vec![user_config, defaults.clone()];
        config.extend(
            dirs("XDG_CONFIG_DIRS", "/etc/xdg")
                .into_iter()
                .filter(|dir| *dir != defaults),
        );
        let mut data = vec![dir("XDG_DATA_HOME", ".local/share")];
        data.extend(dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
        Self { config, data }
    }

    fn current() -> Option<Self> {
        Some(Self::from_env(&std::env::home_dir()?, |var| {
            std::env::var_os(var)
        }))
    }

    fn scheme(&self, name: &str) -> Option<String> {
        if name.contains('/') {
            return None;
        }
        let file = Path::new("color-schemes").join(format!("{name}.colors"));
        self.data
            .iter()
            .find_map(|dir| std::fs::read_to_string(dir.join(&file)).ok())
    }

    fn look(&self) -> Option<PlasmaLook> {
        let files: Vec<String> = self
            .config
            .iter()
            .rev()
            .filter_map(|dir| std::fs::read_to_string(dir.join(GLOBALS_FILE)).ok())
            .collect();
        let mut globals = Globals::default();
        for file in &files {
            globals.merge(file);
        }
        if let Some(scheme) = globals
            .get("General", "ColorScheme")
            .and_then(|name| self.scheme(name))
        {
            // The scheme's colors go below any set in the files themselves.
            globals = Globals::default();
            globals.merge(&scheme);
            for file in &files {
                globals.merge(file);
            }
        }
        globals.look()
    }
}

fn names_plasma(current_desktop: &str) -> bool {
    current_desktop
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("KDE"))
}

/// Whether the application runs in a KDE Plasma session.
#[must_use]
pub fn is_plasma() -> bool {
    cfg!(any(target_os = "linux", target_os = "freebsd"))
        && std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| names_plasma(&desktop))
}

/// Reads the look set in System Settings, or `None` outside Plasma and when
/// there is no usable color scheme.
#[must_use]
pub fn look() -> Option<PlasmaLook> {
    if !is_plasma() {
        return None;
    }
    let directories = Directories::current()?;
    let look = directories.look();
    if look.is_none() {
        // A fresh install has no scheme in kdeglobals; the bundled theme is
        // used instead.
        let files: Vec<PathBuf> = directories
            .config
            .iter()
            .map(|dir| dir.join(GLOBALS_FILE))
            .collect();
        tracing::info!(
            ?files,
            "Found no usable Plasma color scheme; using the bundled theme"
        );
    }
    look
}

/// The files that change when the look is changed in System Settings. Empty
/// outside Plasma.
#[must_use]
pub fn settings_files() -> Vec<PathBuf> {
    if !is_plasma() {
        return Vec::new();
    }
    Directories::current().map_or_else(Vec::new, |dirs| {
        // The user's file and the desktop theme's defaults; the rest belong
        // to the system.
        dirs.config
            .iter()
            .take(2)
            .filter(|dir| dir.is_dir())
            .map(|dir| dir.join(GLOBALS_FILE))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEME: &str = "
[Colors:Header]
BackgroundNormal=41,44,48
ForegroundNormal=252,252,252

[Colors:Header][Inactive]
BackgroundNormal=1,2,3

[Colors:Selection]
BackgroundNormal=61,174,233
ForegroundNormal=252,252,252

[Colors:View]
BackgroundNormal=20,22,24
ForegroundNegative=218,68,83
ForegroundNeutral=246,116,0
ForegroundNormal=252,252,252
ForegroundPositive=39,174,96

[Colors:Window]
BackgroundNormal=32,35,38
ForegroundNormal=252,252,252
";

    const fn rgb(red: u8, green: u8, blue: u8) -> Rgb {
        Rgb { red, green, blue }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn directories(root: &Path) -> Directories {
        Directories {
            config: vec![root.join("user"), root.join("defaults")],
            data: vec![root.join("data")],
        }
    }

    #[test]
    fn colors_are_parsed_as_kde_writes_them() {
        assert_eq!(Rgb::parse("61,174,233"), Some(rgb(61, 174, 233)));
        assert_eq!(Rgb::parse(" 61, 174, 233, 128 "), Some(rgb(61, 174, 233)));
        assert_eq!(Rgb::parse("#3daee9"), Some(rgb(61, 174, 233)));
        for invalid in ["", "61,174", "300,0,0", "#3daee", "#3dae\u{e9}", "blue"] {
            assert_eq!(Rgb::parse(invalid), None, "{invalid}");
        }
        assert_eq!(rgb(61, 174, 233).to_string(), "#3daee9");
    }

    #[test]
    fn mixing_moves_toward_the_other_color() {
        let (black, white) = (rgb(0, 0, 0), rgb(255, 255, 255));
        assert_eq!(black.mix(white, 0), black);
        assert_eq!(black.mix(white, 20), rgb(51, 51, 51));
        assert_eq!(black.mix(white, 200), white);
        assert!(black.is_dark() && !white.is_dark());
    }

    #[test]
    fn a_scheme_gives_its_colors_and_the_default_fonts() {
        let mut globals = Globals::default();
        globals.merge(SCHEME);
        let look = globals.look().unwrap();
        assert_eq!(look.view.background, rgb(20, 22, 24));
        assert_eq!(
            look.header.background,
            rgb(41, 44, 48),
            "not the inactive header"
        );
        assert_eq!(look.button, look.window, "missing groups use the window's");
        assert_eq!(look.focus, rgb(61, 174, 233));
        assert_eq!(look.font, DEFAULT_FONT);
        assert_eq!(look.fixed_font, DEFAULT_FIXED_FONT);
    }

    #[test]
    fn settings_without_colors_have_no_look() {
        let mut globals = Globals::default();
        globals.merge("[General]\nfont=Inter,10");
        assert_eq!(globals.look(), None);
    }

    #[test]
    fn the_users_settings_override_the_defaults_and_the_scheme() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("data/color-schemes/Mine.colors"), SCHEME);
        write(
            &root.join("defaults/kdeglobals"),
            "[General]\nColorScheme=Mine\nfont=Cantarell,11,-1,5\nfixed=Iosevka,10",
        );
        let dirs = directories(root);
        let look = dirs.look().unwrap();
        assert_eq!(look.window.background, rgb(32, 35, 38));
        assert_eq!(look.font, "Cantarell");

        write(
            &root.join("user/kdeglobals"),
            "[General]\nfont[$i]=Inter,10\n[Colors:Window]\nBackgroundNormal=9,9,9",
        );
        let look = dirs.look().unwrap();
        assert_eq!(look.window.background, rgb(9, 9, 9));
        assert_eq!(look.window.foreground, rgb(252, 252, 252));
        assert_eq!(look.font, "Inter");
        assert_eq!(look.fixed_font, "Iosevka");
    }

    #[test]
    fn directories_follow_the_xdg_variables() {
        let root = std::env::temp_dir();
        let home = root.join("home");
        let dirs = Directories::from_env(&home, |_| None);
        assert_eq!(
            dirs.config[..2],
            [home.join(".config"), home.join(".config/kdedefaults")]
        );
        assert_eq!(
            dirs.config.contains(&PathBuf::from("/etc/xdg")),
            cfg!(unix),
            "the default is only absolute on Unix"
        );

        let (user, system) = (root.join("cfg"), root.join("sys"));
        let defaults = user.join("kdedefaults");
        let search_path = std::env::join_paths([&defaults, Path::new("relative"), &system]).unwrap();
        let dirs = Directories::from_env(&home, |var| match var {
            "XDG_CONFIG_HOME" => Some(user.clone().into_os_string()),
            "XDG_CONFIG_DIRS" => Some(search_path.clone()),
            "XDG_DATA_HOME" => Some("relative".into()),
            _ => None,
        });
        assert_eq!(dirs.config, [user, defaults, system]);
        assert_eq!(dirs.data[0], home.join(".local/share"));
    }

    #[test]
    fn plasma_is_found_among_the_desktop_names() {
        assert!(names_plasma("KDE"));
        assert!(names_plasma("Custom:KDE"));
        assert!(!names_plasma("GNOME"));
        assert!(!names_plasma(""));
    }
}

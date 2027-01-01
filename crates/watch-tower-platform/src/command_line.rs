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

//! Linking the `watch-tower` command into a folder on `PATH`. The packages and
//! installers of other systems do that themselves, but a macOS application is
//! only copied into place.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The link, in the only folder of `PATH` on every Mac that isn't the system's.
pub const LINK: &str = "/usr/local/bin/watch-tower";

const LINK_AS_ADMINISTRATOR: &str = r#"on run {exe, folder, link, message}
    do shell script "mkdir -p " & quoted form of folder & " && ln -sfn " & quoted form of exe & " " & quoted form of link with prompt message with administrator privileges
end run"#;

/// What `osascript` ends its error with when the user cancels.
const CANCELLED: &str = "(-128)";

/// Why the command couldn't be installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// This process isn't an application bundle that stays where it is.
    NotInstalled,
    /// Something other than a link has the command's place.
    Taken,
    /// The user didn't give permission.
    Cancelled,
    /// Anything else, as the system describes it.
    Other(String),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("not running from an installed application"),
            Self::Taken => write!(f, "{LINK} exists and isn't a link"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Other(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<io::Error> for InstallError {
    fn from(err: io::Error) -> Self {
        Self::Other(err.to_string())
    }
}

/// Links [`LINK`] to this executable, replacing an earlier link. If that takes
/// an administrator, the system asks for one and shows `message`.
#[must_use]
pub fn install(message: String) -> async_channel::Receiver<Result<(), InstallError>> {
    let (sender, receiver) = async_channel::bounded(1);
    let report = |sender: &async_channel::Sender<_>, result| {
        if sender.try_send(result).is_err() {
            tracing::debug!("Nothing waits for the command to be installed any more");
        }
    };

    let from_thread = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("install-command".to_owned())
        .spawn(move || {
            let result = bundled_executable().and_then(|exe| {
                link(&exe, Path::new(LINK), |exe, link| {
                    link_as_administrator(exe, link, &message)
                })
            });

            report(&from_thread, result);
        });

    if let Err(err) = spawned {
        report(&sender, Err(err.into()));
    }

    receiver
}

fn bundled_executable() -> Result<PathBuf, InstallError> {
    let exe = std::env::current_exe()?.canonicalize()?;
    if stays_in_place(&exe) {
        Ok(exe)
    } else {
        Err(InstallError::NotInstalled)
    }
}

/// Whether `exe` is in an application bundle, and not in the temporary copy
/// that macOS runs a downloaded application from until it is moved, or on a
/// disk image.
fn stays_in_place(exe: &Path) -> bool {
    let is_bundled = exe.parent().is_some_and(|folder| {
        folder.ends_with("Contents/MacOS")
            && folder
                .ancestors()
                .nth(2)
                .and_then(Path::extension)
                .is_some_and(|extension| extension == "app")
    });

    is_bundled
        && !exe.starts_with("/Volumes")
        && !exe
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
}

fn link(
    exe: &Path,
    link: &Path,
    as_administrator: impl FnOnce(&Path, &Path) -> Result<(), InstallError>,
) -> Result<(), InstallError> {
    match fs::symlink_metadata(link) {
        Ok(metadata) if !metadata.is_symlink() => return Err(InstallError::Taken),
        Ok(_) if fs::read_link(link)? == exe => return Ok(()),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }

    match replace_link(exe, link) {
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            tracing::debug!("Linking the command takes an administrator");
            as_administrator(exe, link)
        }
        result => Ok(result?),
    }
}

fn replace_link(exe: &Path, link: &Path) -> io::Result<()> {
    if let Some(folder) = link.parent() {
        fs::create_dir_all(folder)?;
    }

    match fs::remove_file(link) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }

    std::os::unix::fs::symlink(exe, link)
}

fn link_as_administrator(exe: &Path, link: &Path, message: &str) -> Result<(), InstallError> {
    let folder = link.parent().unwrap_or_else(|| Path::new("/"));
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", LINK_AS_ADMINISTRATOR])
        .args([exe, folder, link])
        .arg(message)
        .output()?;

    if output.status.success() {
        return Ok(());
    }

    let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if error.ends_with(CANCELLED) {
        Err(InstallError::Cancelled)
    } else {
        Err(InstallError::Other(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn never(_: &Path, _: &Path) -> Result<(), InstallError> {
        panic!("asked for an administrator")
    }

    #[test]
    fn only_a_bundle_that_stays_in_place_is_linked() {
        for (exe, expected) in [
            (
                "/Applications/Watch Tower.app/Contents/MacOS/watch-tower",
                true,
            ),
            (
                "/Users/me/Applications/Watch Tower.app/Contents/MacOS/watch-tower",
                true,
            ),
            ("/Users/me/watch-tower/target/release/watch-tower", false),
            ("/tmp/Contents/MacOS/watch-tower", false),
            (
                "/Volumes/Watch Tower/Watch Tower.app/Contents/MacOS/watch-tower",
                false,
            ),
            (
                "/private/var/folders/a/b/T/AppTranslocation/C/d/Watch Tower.app/Contents/MacOS/watch-tower",
                false,
            ),
        ] {
            assert_eq!(stays_in_place(Path::new(exe)), expected, "{exe}");
        }
    }

    #[test]
    fn the_link_and_its_folder_are_created() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("local/bin/watch-tower");
        assert_eq!(link(Path::new("/new"), &path, never), Ok(()));
        assert_eq!(fs::read_link(&path).unwrap(), Path::new("/new"));
    }

    #[test]
    fn an_earlier_link_is_replaced_but_a_file_is_kept() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("watch-tower");
        symlink("/missing", &path).unwrap();
        assert_eq!(link(Path::new("/new"), &path, never), Ok(()));
        assert_eq!(fs::read_link(&path).unwrap(), Path::new("/new"));

        fs::remove_file(&path).unwrap();
        fs::write(&path, "mine").unwrap();
        assert_eq!(
            link(Path::new("/new"), &path, never),
            Err(InstallError::Taken)
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    }

    #[test]
    fn an_administrator_is_asked_only_for_a_change_that_needs_one() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let path = tmp.path().join("watch-tower");
        symlink("/old", &path).unwrap();
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let unchanged = link(Path::new("/old"), &path, never);
        let changed = link(Path::new("/new"), &path, |_, _| {
            Err(InstallError::Cancelled)
        });

        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(unchanged, Ok(()));
        assert_eq!(changed, Err(InstallError::Cancelled));
    }

    #[test]
    fn the_administrators_script_handles_any_path() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let exe = tmp.path().join("It's a \"$HOME\" app");
        let folder = tmp.path().join("local bin");
        let path = folder.join("watch-tower");
        let script = LINK_AS_ADMINISTRATOR.replace(" with prompt message with administrator privileges", "");
        let status = Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .args([&exe, &folder, &path])
            .arg("message")
            .status()
            .unwrap();

        assert!(status.success());
        assert_eq!(fs::read_link(&path).unwrap(), exe);
    }
}

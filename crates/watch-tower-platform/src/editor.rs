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
//! Opening a file in a text editor: the one the settings name, or the
//! system's choice.

use crate::{APP_ID, launch};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const START_GRACE: Duration = Duration::from_secs(5);
const START_POLL: Duration = Duration::from_millis(50);

/// Why a file couldn't be opened in a text editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The file doesn't exist.
    Missing,
    /// It is a folder, or something else that isn't a regular file.
    NotRegularFile,
    /// The system doesn't let this process reach the file.
    PermissionDenied,
    /// The system would open the file in Watch Tower.
    OpensInWatchTower,
    /// The program couldn't be started, or failed at once.
    NotStarted {
        /// The program, as the settings name it.
        program: String,
    },
    /// Anything else, as the system describes it.
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("the file doesn't exist"),
            Self::NotRegularFile => f.write_str("not a regular file"),
            Self::PermissionDenied => f.write_str("permission denied"),
            Self::OpensInWatchTower => f.write_str("Watch Tower is the default application for the file"),
            Self::NotStarted { program } => write!(f, "couldn't start {program}"),
            Self::Other(error) => f.write_str(error),
        }
    }
}

impl std::error::Error for OpenError {}

/// Opens `path` in `program`, or in the system's text editor if that is empty.
#[must_use]
pub fn open(path: PathBuf, program: String) -> async_channel::Receiver<Result<(), OpenError>> {
    let (sender, receiver) = async_channel::bounded(1);
    let report = move |sender: &async_channel::Sender<_>, result| {
        if sender.try_send(result).is_err() {
            tracing::debug!("Nothing waits for the text editor to start any more");
        }
    };

    let from_thread = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("text-editor".to_owned())
        .spawn(move || match start(&path, &program) {
            Ok((child, launch)) => follow(child, &launch, START_GRACE, |result| {
                report(&from_thread, result);
            }),
            Err(err) => report(&from_thread, Err(err)),
        });

    if let Err(err) = spawned {
        report(&sender, Err(OpenError::Other(err.to_string())));
    }

    receiver
}

fn start(path: &Path, program: &str) -> Result<(Child, Launch), OpenError> {
    let path = check_file(path)?;
    let system = System::current();
    let launch = Launch::new(system, &path, program, std::env::var_os("SystemRoot"))?;
    if system == System::Linux && !launch.is_named && opens_in_watch_tower(&path, OsStr::new("xdg-mime")) {
        return Err(OpenError::OpensInWatchTower);
    }

    let child = launch.spawn()?;
    tracing::debug!(
        pid = child.id(),
        program = launch.name,
        "Started a text editor"
    );

    Ok((child, launch))
}

fn check_file(path: &Path) -> Result<PathBuf, OpenError> {
    let metadata = std::fs::metadata(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => OpenError::Missing,
        io::ErrorKind::PermissionDenied => OpenError::PermissionDenied,
        _ => OpenError::Other(err.to_string()),
    })?;

    if !metadata.is_file() {
        return Err(OpenError::NotRegularFile);
    }

    std::path::absolute(path).map_err(|err| OpenError::Other(err.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum System {
    Mac,
    Windows,
    Linux,
}

impl System {
    const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Launch {
    program: OsString,
    args: Vec<OsString>,
    name: String,
    is_editor: bool,
    is_named: bool,
}

impl Launch {
    fn new(system: System, path: &Path, program: &str, system_root: Option<OsString>) -> Result<Self, OpenError> {
        let named = program.trim();
        let is_named = !named.is_empty();
        let file = path.as_os_str().to_owned();
        let (program, args, name) = match (system, is_named) {
            (System::Mac, false) => (
                "/usr/bin/open".into(),
                vec!["-t".into(), file],
                "open".to_owned(),
            ),
            (System::Mac, true) => (
                "/usr/bin/open".into(),
                vec!["-a".into(), named.into(), file],
                named.to_owned(),
            ),
            (System::Windows, false) => {
                let mut notepad = system_root.unwrap_or_else(|| r"C:\Windows".into());
                notepad.push(r"\System32\notepad.exe");
                (notepad, vec![file], "Notepad".to_owned())
            }
            (System::Linux, false) => ("xdg-open".into(), vec![file], "xdg-open".to_owned()),
            (System::Windows, true) if is_batch_file(named) => {
                return Err(OpenError::NotStarted {
                    program: named.to_owned(),
                });
            }
            (System::Windows | System::Linux, true) => (named.into(), vec![file], named.to_owned()),
        };

        Ok(Self {
            program,
            args,
            name,
            is_editor: is_named || system == System::Windows,
            is_named,
        })
    }

    fn spawn(&self) -> Result<Child, OpenError> {
        let mut command = Command::new(&self.program);
        command.args(&self.args);
        launch::detach(&mut command);
        command
            .spawn()
            .map_err(|err| self.failure(&err.to_string()))
    }

    fn ended(&self, status: ExitStatus) -> Result<(), OpenError> {
        if status.success() {
            Ok(())
        } else {
            Err(self.failure(&status.to_string()))
        }
    }

    fn failure(&self, error: &str) -> OpenError {
        tracing::debug!(program = self.name, error, "The text editor didn't start");
        if self.is_editor {
            OpenError::NotStarted {
                program: self.name.clone(),
            }
        } else {
            OpenError::Other(format!("{}: {error}", self.name))
        }
    }
}

/// Batch files run through `cmd.exe`, which reads its command line in its own
/// way. Windows ignores dots and spaces at the end of a file's name.
fn is_batch_file(program: &str) -> bool {
    Path::new(program.trim_end_matches(['.', ' ']))
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
}

/// `xdg-mime` looks up only the file's exact type, while desktops may fall
/// back from it to plain text, so that is asked for as well.
fn opens_in_watch_tower(path: &Path, xdg_mime: &OsStr) -> bool {
    let query = |what: &str, about: &OsStr| -> Option<String> {
        let output = Command::new(xdg_mime)
            .args([OsStr::new("query"), OsStr::new(what), about])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .inspect_err(|err| tracing::debug!(error = %err, "Couldn't ask for the default application"))
            .ok()?;

        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };

    let entry = format!("{APP_ID}.desktop");
    let is_default = |mime_type: &str| query("default", OsStr::new(mime_type)).is_some_and(|default| default == entry);
    query("filetype", path.as_os_str()).is_some_and(|mime_type| is_default(&mime_type)) || is_default("text/plain")
}

fn follow(mut child: Child, launch: &Launch, grace: Duration, report: impl FnOnce(Result<(), OpenError>)) {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return report(launch.ended(status)),
            Ok(None) if started.elapsed() < grace => std::thread::sleep(START_POLL),
            Ok(None) => break,
            Err(err) => return report(Err(launch.failure(&err.to_string()))),
        }
    }

    report(Ok(()));
    match child.wait() {
        Ok(status) => tracing::debug!(program = launch.name, %status, "The text editor ended"),
        Err(err) => tracing::debug!(program = launch.name, error = %err, "Lost track of the text editor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::in_time;

    fn launch(system: System, path: &str, program: &str) -> Launch {
        Launch::new(system, Path::new(path), program, Some(r"D:\Windows".into())).expect("the program is usable")
    }

    fn command(system: System, path: &str, program: &str) -> Vec<String> {
        let launch = launch(system, path, program);
        std::iter::once(&launch.program)
            .chain(&launch.args)
            .map(|part| part.to_string_lossy().into_owned())
            .collect()
    }

    const NAMES: [&str; 5] = [
        "/logs/app.log",
        "/logs/with space.log",
        "/logs/\"quoted\" 'name'.log",
        "/logs/-n",
        "/logs/журнал-ログ.log",
    ];

    #[test]
    fn without_a_program_the_system_chooses_the_editor() {
        for name in NAMES {
            assert_eq!(
                command(System::Mac, name, ""),
                ["/usr/bin/open", "-t", name]
            );
            assert_eq!(command(System::Linux, name, "  "), ["xdg-open", name]);
            assert_eq!(
                command(System::Windows, name, ""),
                [r"D:\Windows\System32\notepad.exe", name]
            );
        }

        let without_root = Launch::new(System::Windows, Path::new("a"), "", None).expect("usable");
        assert_eq!(without_root.program, r"C:\Windows\System32\notepad.exe");
    }

    #[test]
    fn a_named_program_gets_the_file_as_one_argument() {
        for name in NAMES {
            assert_eq!(
                command(System::Mac, name, " Visual Studio Code "),
                ["/usr/bin/open", "-a", "Visual Studio Code", name]
            );
            assert_eq!(
                command(System::Linux, name, "/opt/my editor/run"),
                ["/opt/my editor/run", name]
            );
            assert_eq!(
                command(System::Windows, name, r"C:\Program Files\Editor\Code.exe"),
                [r"C:\Program Files\Editor\Code.exe", name]
            );
        }
    }

    #[test]
    fn batch_files_are_refused_on_windows_only() {
        for program in ["code.cmd", r"C:\bin\Edit.BAT", "edit.bat. ."] {
            let refused = Launch::new(System::Windows, Path::new("a.log"), program, None);
            assert_eq!(
                refused,
                Err(OpenError::NotStarted {
                    program: program.to_owned()
                })
            );
            assert_eq!(command(System::Linux, "/a.log", program)[0], program);
        }
    }

    #[test]
    fn a_failure_names_the_program_if_the_settings_can_change_it() {
        let not_started = |program: &str| OpenError::NotStarted {
            program: program.to_owned(),
        };

        let failure = |system, program| launch(system, "/a.log", program).failure("exit status: 1");
        assert_eq!(failure(System::Mac, "Zed"), not_started("Zed"));
        assert_eq!(failure(System::Linux, "gedit"), not_started("gedit"));
        assert_eq!(failure(System::Windows, ""), not_started("Notepad"));
        assert_eq!(
            failure(System::Linux, ""),
            OpenError::Other("xdg-open: exit status: 1".to_owned())
        );
    }

    #[test]
    fn only_existing_regular_files_are_opened() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let file = tmp.path().join("app.log");
        std::fs::write(&file, "line\n").expect("write the log");
        assert_eq!(check_file(&file), Ok(file));
        assert_eq!(check_file(tmp.path()), Err(OpenError::NotRegularFile));
        assert_eq!(
            check_file(&tmp.path().join("missing.log")),
            Err(OpenError::Missing)
        );

        let relative = check_file(Path::new("Cargo.toml")).expect("the crate has one");
        assert!(relative.is_absolute(), "{}", relative.display());
    }

    #[test]
    fn a_missing_file_is_reported_without_starting_anything() {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        let result = open(tmp.path().join("missing.log"), String::new());
        assert_eq!(
            in_time(move || result.recv_blocking()),
            Ok(Ok(Err(OpenError::Missing)))
        );
    }

    #[cfg(unix)]
    mod programs {
        use super::*;
        use crate::test_support::{TIME_LIMIT, no_other_processes};
        use std::sync::mpsc;

        fn shell(script: &str) -> Launch {
            Launch {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), script.into()],
                name: "stand-in".to_owned(),
                is_editor: true,
                is_named: true,
            }
        }

        fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
            use std::os::unix::fs::PermissionsExt as _;
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).expect("write the script");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("make it executable");
            path
        }

        fn result_of(script: &str, grace: Duration) -> (Result<(), OpenError>, Duration) {
            let launch = shell(script);
            let child = launch.spawn().expect("start the shell");
            let started = Instant::now();
            let (sender, receiver) = mpsc::channel();
            std::thread::spawn(move || {
                follow(child, &launch, grace, |result| {
                    sender
                        .send((result, started.elapsed()))
                        .expect("send the result");
                });
            });

            receiver.recv_timeout(TIME_LIMIT).expect("a result in time")
        }

        #[test]
        fn a_failure_counts_only_while_the_editor_is_starting() {
            let _guard = no_other_processes();
            let not_started = Err(OpenError::NotStarted {
                program: "stand-in".to_owned(),
            });

            let long = Duration::from_secs(60);
            assert_eq!(result_of("exit 0", long).0, Ok(()));
            assert_eq!(result_of("exit 3", long).0, not_started);

            let (result, after) = result_of("sleep 1; exit 3", Duration::from_millis(100));
            assert_eq!(result, Ok(()), "it failed later");
            assert!(
                after < Duration::from_secs(1),
                "it is reported while the editor runs: {after:?}"
            );
        }

        #[test]
        fn a_program_that_isnt_there_is_reported() {
            let _guard = no_other_processes();
            let missing = launch(System::Linux, "/a.log", "/no/such/editor");
            assert_eq!(
                missing.spawn().map(|child| child.id()),
                Err(OpenError::NotStarted {
                    program: "/no/such/editor".to_owned()
                })
            );
        }

        fn is_handler(file_type: &str, defaults: &str) -> bool {
            let tmp = tempfile::tempdir().expect("create temporary folder");
            let xdg_mime = script(
                tmp.path(),
                "xdg-mime",
                &format!("case \"$2:$3\" in\nfiletype:*) echo {file_type};;\n{defaults}\nesac"),
            );

            in_time(move || opens_in_watch_tower(Path::new("/logs/app.log"), xdg_mime.as_os_str()))
                .expect("an answer in time")
        }

        #[test]
        fn watch_tower_is_found_as_the_default_for_the_type_or_for_plain_text() {
            let _guard = no_other_processes();
            let own = format!("{APP_ID}.desktop");
            assert!(is_handler(
                "text/x-log",
                &format!("default:text/x-log) echo {own};;")
            ));
            assert!(
                is_handler(
                    "application/x-troff-man",
                    &format!("default:text/plain) echo {own};;")
                ),
                "a subtype of plain text can fall back to it"
            );
            assert!(!is_handler("text/x-log", "default:*) echo gedit.desktop;;"));
            assert!(!is_handler("text/x-log", ""), "there is no default");
        }

        #[test]
        fn without_xdg_mime_the_file_is_tried() {
            let _guard = no_other_processes();
            assert!(!opens_in_watch_tower(
                Path::new("/logs/app.log"),
                OsStr::new("/no/such/xdg-mime")
            ));
        }
    }
}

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

//! Folders to open: each stands for the files directly in it.

use snafu::{ResultExt as _, Snafu, ensure};
use std::ffi::OsStr;
use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};
use tracing::debug;

/// Why a folder's files can't be opened.
#[derive(Debug, Snafu)]
pub enum FolderError {
    /// The folder couldn't be read.
    #[snafu(display("couldn't read the folder {}: {source}", folder.display()))]
    Read {
        /// The folder.
        folder: PathBuf,
        /// The underlying I/O error.
        source: io::Error,
    },
    /// The folder has no files, or only hidden ones.
    #[snafu(display("no files to open in the folder {}", folder.display()))]
    Empty {
        /// The folder.
        folder: PathBuf,
    },
    /// The filter leaves out all of the folder's files.
    #[snafu(display("no files match the filter in the folder {}", folder.display()))]
    NoMatch {
        /// The folder.
        folder: PathBuf,
    },
}

impl FolderError {
    /// The folder none of whose files can be opened.
    #[must_use]
    pub fn folder(&self) -> &Path {
        match self {
            Self::Read { folder, .. } | Self::Empty { folder } | Self::NoMatch { folder } => folder,
        }
    }
}

/// The folders hold more files than can be opened at once.
#[derive(Debug, PartialEq, Eq, Snafu)]
#[snafu(display(
    "The folders have {count} files, and at most {limit} can be opened at once. \
     Choose some of them with a pattern, such as --filter '*.log'"
))]
pub struct TooManyFiles {
    /// How many files they have.
    pub count: usize,
    /// The most that can be opened.
    pub limit: usize,
}

/// The files to open, and the folders that gave none.
#[derive(Debug, Default)]
pub struct Expanded {
    /// The files to open.
    pub files: Vec<PathBuf>,
    /// The folders that gave none.
    pub problems: Vec<FolderError>,
}

/// Replaces each folder in `paths` with the files directly in it, without
/// hidden ones. If there is a `filter`, it has to accept a file's name. Other
/// paths are kept, even if nothing is there yet.
///
/// # Errors
/// Returns [`TooManyFiles`] if the folders have more than `limit` files.
pub fn expand(
    paths: Vec<PathBuf>,
    limit: usize,
    filter: Option<&dyn Fn(&OsStr) -> bool>,
) -> Result<Expanded, TooManyFiles> {
    let mut expanded = Expanded::default();
    let mut count = 0;
    for path in paths {
        if !path.is_dir() {
            expanded.files.push(path);
            continue;
        }

        match files_in(&path, filter) {
            Ok(files) => {
                debug!(folder = %path.display(), files = files.len(), "Opening the files of a folder");
                count += files.len();
                expanded.files.extend(files);
            }
            Err(problem) => expanded.problems.push(problem),
        }
    }

    ensure!(count <= limit, TooManyFilesSnafu { count, limit });
    Ok(expanded)
}

fn files_in(folder: &Path, filter: Option<&dyn Fn(&OsStr) -> bool>) -> Result<Vec<PathBuf>, FolderError> {
    let entries: Vec<DirEntry> = fs::read_dir(folder)
        .and_then(Iterator::collect)
        .context(ReadSnafu { folder })?;

    let mut files: Vec<PathBuf> = entries
        .iter()
        .filter(|entry| !is_hidden(entry))
        .map(DirEntry::path)
        .filter(|path| path.is_file())
        .collect();

    ensure!(!files.is_empty(), EmptySnafu { folder });
    if let Some(filter) = filter {
        files.retain(|path| path.file_name().is_some_and(filter));
        ensure!(!files.is_empty(), NoMatchSnafu { folder });
    }

    Ok(files)
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry.file_name().as_encoded_bytes().starts_with(b".") || has_hidden_attribute(entry)
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    entry
        .metadata()
        .is_ok_and(|metadata| metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
const fn has_hidden_attribute(_: &DirEntry) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 20;

    fn folder_with(names: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("create temporary folder");
        for name in names {
            fs::write(tmp.path().join(name), "line\n").unwrap();
        }

        tmp
    }

    fn folder_of(count: usize) -> tempfile::TempDir {
        let names: Vec<_> = (0..count).map(|ix| format!("{ix}.log")).collect();
        folder_with(&names.iter().map(String::as_str).collect::<Vec<_>>())
    }

    #[test]
    fn a_folder_gives_its_own_visible_files() {
        let tmp = folder_with(&["a.log", "b", ".hidden"]);
        let nested = tmp.path().join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("c.log"), "line\n").unwrap();

        let mut expanded = expand(vec![tmp.path().to_path_buf()], LIMIT, None).unwrap();
        expanded.files.sort();
        assert_eq!(
            expanded.files,
            [tmp.path().join("a.log"), tmp.path().join("b")]
        );
        assert!(expanded.problems.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_to_files_are_opened_and_links_to_folders_are_not() {
        use std::os::unix::fs::symlink;

        let target = folder_with(&["a.log"]);
        let tmp = folder_with(&[]);
        let link = tmp.path().join("link.log");
        symlink(target.path().join("a.log"), &link).unwrap();
        symlink(target.path(), tmp.path().join("folder")).unwrap();

        let expanded = expand(vec![tmp.path().to_path_buf()], LIMIT, None).unwrap();
        assert_eq!(expanded.files, [link]);
    }

    #[test]
    fn named_files_are_kept_even_if_hidden_or_missing() {
        let tmp = folder_with(&[".hidden"]);
        let paths = vec![tmp.path().join(".hidden"), tmp.path().join("later.log")];
        let expanded = expand(paths.clone(), LIMIT, None).unwrap();
        assert_eq!(expanded.files, paths);
        assert!(expanded.problems.is_empty());
    }

    #[test]
    fn a_folder_without_files_is_a_problem_and_the_rest_still_opens() {
        let empty = folder_with(&[]);
        let tmp = folder_with(&["a.log"]);
        let expanded = expand(
            vec![empty.path().to_path_buf(), tmp.path().to_path_buf()],
            LIMIT,
            None,
        )
        .unwrap();
        assert_eq!(expanded.files, [tmp.path().join("a.log")]);
        assert!(matches!(
            expanded.problems.as_slice(),
            [FolderError::Empty { folder }] if folder == empty.path()
        ));
    }

    #[test]
    fn a_folder_that_cannot_be_read_is_a_problem() {
        let tmp = folder_with(&[]);
        assert!(matches!(
            files_in(&tmp.path().join("missing"), None),
            Err(FolderError::Read { .. })
        ));
    }

    #[test]
    fn only_files_from_folders_count_towards_the_limit() {
        let full = folder_of(LIMIT);
        let named = PathBuf::from("named.log");
        let expanded = expand(vec![full.path().to_path_buf(), named.clone()], LIMIT, None).unwrap();
        assert_eq!(expanded.files.len(), LIMIT + 1);

        let one_more = folder_with(&["a.log"]);
        assert_eq!(
            expand(
                vec![full.path().to_path_buf(), one_more.path().to_path_buf()],
                LIMIT,
                None
            )
            .unwrap_err(),
            TooManyFiles {
                count: LIMIT + 1,
                limit: LIMIT,
            }
        );
        assert!(expand(vec![named; LIMIT + 1], LIMIT, None).is_ok());
    }

    #[test]
    fn a_filter_chooses_the_files_of_folders_only() {
        let tmp = folder_with(&["a.log", "b.txt", "c.gz", ".d.log"]);
        let named = PathBuf::from("named.gz");
        let filter = |name: &OsStr| name == "a.log" || name == "b.txt";
        let mut expanded = expand(
            vec![tmp.path().to_path_buf(), named.clone()],
            LIMIT,
            Some(&filter),
        )
        .unwrap();
        expanded.files.sort();
        let mut expected = [tmp.path().join("a.log"), tmp.path().join("b.txt"), named];
        expected.sort();
        assert_eq!(expanded.files, expected);

        let none = expand(vec![tmp.path().to_path_buf()], LIMIT, Some(&|_| false)).unwrap();
        assert_eq!(none.files, Vec::<PathBuf>::new());
        assert!(matches!(
            none.problems.as_slice(),
            [FolderError::NoMatch { .. }]
        ));
    }

    #[test]
    fn only_matching_files_count_towards_the_limit() {
        let tmp = folder_of(LIMIT + 1);
        let filter = |name: &OsStr| name == "1.log";
        let expanded = expand(vec![tmp.path().to_path_buf()], LIMIT, Some(&filter)).unwrap();
        assert_eq!(expanded.files.len(), 1);
    }
}

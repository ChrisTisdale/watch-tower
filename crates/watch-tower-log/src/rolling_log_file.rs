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

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The size at which Watch Tower starts the next log file.
pub const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;

const SUFFIX: &str = ".log";

/// Writes to the highest numbered of the files `prefix.1.log`,
/// `prefix.2.log` and so on, starting the next one when it is full.
///
/// Several processes can write to the same files: each checks the real size
/// of its file before a message, and nothing is renamed.
#[derive(Debug)]
pub struct RollingLogFile {
    dir: PathBuf,
    prefix: String,
    max_bytes: u64,
    max_files: usize,
    file: File,
}

impl RollingLogFile {
    /// Opens the newest file in `dir`, or the next one if it is full, and
    /// deletes all but the newest `max_files`.
    ///
    /// # Errors
    /// Returns an error if the folder can't be read or the file can't be
    /// opened.
    pub fn open(dir: &Path, prefix: &str, max_bytes: u64, max_files: usize) -> io::Result<Self> {
        Ok(Self {
            dir: dir.to_owned(),
            prefix: prefix.to_owned(),
            max_bytes,
            max_files,
            file: open_newest(dir, prefix, max_bytes, max_files)?,
        })
    }
}

impl Write for RollingLogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // A full file is better than a lost message.
        if is_full(&self.file, self.max_bytes)
            && let Ok(file) = open_newest(&self.dir, &self.prefix, self.max_bytes, self.max_files)
        {
            self.file = file;
        }
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn is_full(file: &File, max_bytes: u64) -> bool {
    file.metadata()
        .is_ok_and(|metadata| metadata.len() >= max_bytes)
}

fn open_newest(dir: &Path, prefix: &str, max_bytes: u64, max_files: usize) -> io::Result<File> {
    let mut numbers = existing_numbers(dir, prefix)?;
    let newest = numbers.last().copied().unwrap_or(1);
    let mut file = append_to(&path_of(dir, prefix, newest))?;
    if numbers.is_empty() {
        numbers.push(newest);
    }
    if is_full(&file, max_bytes) {
        let next = newest.saturating_add(1);
        file = append_to(&path_of(dir, prefix, next))?;
        numbers.push(next);
    }
    let excess = numbers.len().saturating_sub(max_files.max(1));
    for &number in &numbers[..excess] {
        // Another process may have deleted it already.
        let _ = fs::remove_file(path_of(dir, prefix, number));
    }
    Ok(file)
}

fn append_to(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

fn path_of(dir: &Path, prefix: &str, number: u64) -> PathBuf {
    dir.join(format!("{prefix}.{number}{SUFFIX}"))
}

fn existing_numbers(dir: &Path, prefix: &str) -> io::Result<Vec<u64>> {
    let mut numbers = Vec::new();
    for entry in fs::read_dir(dir)? {
        if let Some(number) = entry?
            .file_name()
            .to_str()
            .and_then(|name| number_in(name, prefix))
        {
            numbers.push(number);
        }
    }
    numbers.sort_unstable();
    Ok(numbers)
}

fn number_in(name: &str, prefix: &str) -> Option<u64> {
    let digits = name
        .strip_prefix(prefix)?
        .strip_prefix('.')?
        .strip_suffix(SUFFIX)?;
    let number = digits.parse::<u64>().ok()?;
    (number.to_string() == digits).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn open(dir: &Path, max_files: usize) -> RollingLogFile {
        RollingLogFile::open(dir, "app", 10, max_files).unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn read(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    fn a_full_file_is_followed_by_the_next_without_splitting_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = open(tmp.path(), 5);
        for message in ["first\n", "second\n", "third\n"] {
            log.write_all(message.as_bytes()).unwrap();
        }
        assert_eq!(names(tmp.path()), ["app.1.log", "app.2.log"]);
        assert_eq!(read(tmp.path(), "app.1.log"), "first\nsecond\n");
        assert_eq!(read(tmp.path(), "app.2.log"), "third\n");
    }

    #[test]
    fn reopening_continues_the_newest_file_by_number() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("app.9.log"), "full enough\n").unwrap();
        fs::write(tmp.path().join("app.10.log"), "old\n").unwrap();
        open(tmp.path(), 5).write_all(b"new\n").unwrap();
        assert_eq!(read(tmp.path(), "app.10.log"), "old\nnew\n");
    }

    #[test]
    fn only_the_newest_files_are_kept_and_others_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let unrelated = [
            "app.2026-12-23.log",
            "app.01.log",
            "app.log",
            "app.1.txt",
            "apple.1.log",
        ];
        for name in unrelated {
            fs::write(tmp.path().join(name), "keep").unwrap();
        }
        let mut log = open(tmp.path(), 2);
        for _ in 0..4 {
            log.write_all(b"0123456789\n").unwrap();
        }
        let mut expected = [&unrelated[..], &["app.3.log", "app.4.log"]].concat();
        expected.sort_unstable();
        assert_eq!(names(tmp.path()), expected);
    }

    #[test]
    fn a_lower_limit_applies_when_opening() {
        let tmp = tempfile::tempdir().unwrap();
        for number in 1..=4 {
            fs::write(path_of(tmp.path(), "app", number), "x").unwrap();
        }
        let _log = open(tmp.path(), 0);
        assert_eq!(names(tmp.path()), ["app.4.log"]);
    }

    #[test]
    fn writers_sharing_the_files_move_on_together() {
        let tmp = tempfile::tempdir().unwrap();
        let mut one = open(tmp.path(), 5);
        let mut two = open(tmp.path(), 5);
        one.write_all(b"one fills it\n").unwrap();
        two.write_all(b"two\n").unwrap();
        one.write_all(b"one\n").unwrap();
        assert_eq!(names(tmp.path()), ["app.1.log", "app.2.log"]);
        assert_eq!(read(tmp.path(), "app.2.log"), "two\none\n");
    }

    #[test]
    fn messages_stay_in_the_full_file_when_the_next_cannot_be_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = open(tmp.path(), 5);
        log.write_all(b"0123456789\n").unwrap();
        fs::create_dir(tmp.path().join("app.2.log")).unwrap();
        log.write_all(b"kept\n").unwrap();
        assert_eq!(read(tmp.path(), "app.1.log"), "0123456789\nkept\n");
    }

    #[rstest]
    #[case("app.12.log", Some(12))]
    #[case("app.+1.log", None)]
    #[case("app..log", None)]
    #[case("other.1.log", None)]
    fn only_numbered_files_of_the_prefix_count(#[case] name: &str, #[case] number: Option<u64>) {
        assert_eq!(number_in(name, "app"), number);
    }
}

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

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::Offset;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SUFFIX: &str = ".log";

/// When the next log file is started. Days are in UTC, and sizes in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    /// Each day.
    Daily,
    /// When the file reaches this size.
    Size(u64),
    /// Each day, and when the file reaches this size.
    SizeAndDaily(u64),
}

impl Rotation {
    const fn is_daily(self) -> bool {
        match self {
            Self::Daily | Self::SizeAndDaily(_) => true,
            Self::Size(_) => false,
        }
    }

    const fn max_bytes(self) -> Option<u64> {
        match self {
            Self::Daily => None,
            Self::Size(bytes) | Self::SizeAndDaily(bytes) => Some(bytes),
        }
    }

    fn is_full(self, file: &File) -> bool {
        self.max_bytes().is_some_and(|max_bytes| {
            file.metadata()
                .is_ok_and(|metadata| metadata.len() >= max_bytes)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct FileId {
    date: Date,
    number: u64,
}

impl FileId {
    const fn first_of(date: Date) -> Self {
        Self { date, number: 0 }
    }

    fn next(self, today: Date) -> Self {
        if self.date < today {
            Self::first_of(today)
        } else {
            Self {
                date: self.date,
                number: self.number.saturating_add(1),
            }
        }
    }

    fn file_name(self, prefix: &str) -> String {
        let Self { date, number } = self;
        if number == 0 {
            format!("{prefix}.{date}{SUFFIX}")
        } else {
            format!("{prefix}.{date}.{number}{SUFFIX}")
        }
    }

    fn parse(name: &str, prefix: &str) -> Option<Self> {
        let id = name
            .strip_prefix(prefix)?
            .strip_prefix('.')?
            .strip_suffix(SUFFIX)?;

        let (date, number) = id.split_once('.').unwrap_or((id, "0"));
        let id = Self {
            date: date.parse().ok()?,
            number: number.parse().ok()?,
        };

        (id.file_name(prefix) == name).then_some(id)
    }
}

/// Writes to the newest of the files `prefix.2026-12-24.log`,
/// `prefix.2026-12-24.1.log` and so on, starting the next one when the
/// rotation asks for it.
///
/// Several processes can write to the same files: each checks the real size
/// of its file before a message, and nothing is renamed.
#[derive(Debug)]
pub struct RollingLogFile {
    dir: PathBuf,
    prefix: String,
    rotation: Rotation,
    max_files: usize,
    id: FileId,
    file: File,
}

impl RollingLogFile {
    /// Opens the newest file in `dir`, or the next one if the rotation asks
    /// for it, and deletes all but the newest `max_files`.
    ///
    /// # Errors
    /// Returns an error if the folder can't be read or the file can't be
    /// opened.
    pub fn open(dir: &Path, prefix: &str, rotation: Rotation, max_files: usize) -> io::Result<Self> {
        Self::open_on(utc_today(), dir, prefix, rotation, max_files)
    }

    fn open_on(today: Date, dir: &Path, prefix: &str, rotation: Rotation, max_files: usize) -> io::Result<Self> {
        let (id, file) = open_newest(today, dir, prefix, rotation, max_files)?;
        Ok(Self {
            dir: dir.to_owned(),
            prefix: prefix.to_owned(),
            rotation,
            max_files,
            id,
            file,
        })
    }

    fn write_on(&mut self, today: Date, buf: &[u8]) -> io::Result<()> {
        let is_done = (self.rotation.is_daily() && self.id.date < today) || self.rotation.is_full(&self.file);
        // A file that should have ended is better than a lost message.
        if is_done
            && let Ok((id, file)) = open_newest(
                today,
                &self.dir,
                &self.prefix,
                self.rotation,
                self.max_files,
            )
        {
            self.id = id;
            self.file = file;
        }

        self.file.write_all(buf)
    }
}

impl Write for RollingLogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_on(utc_today(), buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn utc_today() -> Date {
    Offset::UTC.to_datetime(Timestamp::now()).date()
}

fn open_newest(
    today: Date,
    dir: &Path,
    prefix: &str,
    rotation: Rotation,
    max_files: usize,
) -> io::Result<(FileId, File)> {
    let mut ids = existing_files(dir, prefix)?;
    let first = FileId::first_of(today);
    let mut id = match ids.last().copied() {
        Some(newest) if rotation.is_daily() => newest.max(first),
        Some(newest) => newest,
        None => first,
    };

    let mut file = append_to(&dir.join(id.file_name(prefix)))?;
    if rotation.is_full(&file) {
        id = id.next(today);
        file = append_to(&dir.join(id.file_name(prefix)))?;
    }

    if ids.last() != Some(&id) {
        ids.push(id);
    }

    let excess = ids.len().saturating_sub(max_files.max(1));
    for old in &ids[..excess] {
        // Another process may have deleted it already.
        let _ = fs::remove_file(dir.join(old.file_name(prefix)));
    }

    Ok((id, file))
}

fn append_to(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

fn existing_files(dir: &Path, prefix: &str) -> io::Result<Vec<FileId>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(dir)? {
        if let Some(id) = entry?
            .file_name()
            .to_str()
            .and_then(|name| FileId::parse(name, prefix))
        {
            ids.push(id);
        }
    }

    ids.sort_unstable();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use rstest::rstest;

    const MONDAY: Date = date(2026, 12, 21);
    const TUESDAY: Date = date(2026, 12, 22);
    const FULL: &[u8] = b"0123456789\n";

    fn open(dir: &Path, rotation: Rotation, max_files: usize) -> RollingLogFile {
        RollingLogFile::open_on(MONDAY, dir, "app", rotation, max_files).unwrap()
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

    #[rstest]
    #[case(Rotation::Daily, &["app.2026-12-21.log", "app.2026-12-22.log"])]
    #[case(Rotation::Size(10), &["app.2026-12-21.1.log", "app.2026-12-21.log", "app.2026-12-22.log"])]
    #[case(
        Rotation::SizeAndDaily(10),
        &["app.2026-12-21.1.log", "app.2026-12-21.log", "app.2026-12-22.1.log", "app.2026-12-22.log"]
    )]
    fn each_rotation_starts_its_files(#[case] rotation: Rotation, #[case] expected: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = open(tmp.path(), rotation, 9);
        log.write_on(MONDAY, FULL).unwrap();
        log.write_on(MONDAY, FULL).unwrap();
        log.write_on(TUESDAY, FULL).unwrap();
        if rotation != Rotation::Size(10) {
            log.write_on(TUESDAY, FULL).unwrap();
        }

        assert_eq!(names(tmp.path()), expected);
    }

    #[test]
    fn a_full_file_is_followed_by_the_next_without_splitting_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = open(tmp.path(), Rotation::SizeAndDaily(10), 5);
        for message in ["first\n", "second\n", "third\n"] {
            log.write_on(MONDAY, message.as_bytes()).unwrap();
        }

        assert_eq!(read(tmp.path(), "app.2026-12-21.log"), "first\nsecond\n");
        assert_eq!(read(tmp.path(), "app.2026-12-21.1.log"), "third\n");
    }

    #[test]
    fn a_file_with_room_is_kept_past_midnight_when_only_size_counts() {
        let tmp = tempfile::tempdir().unwrap();
        open(tmp.path(), Rotation::Size(10), 5)
            .write_on(MONDAY, b"one\n")
            .unwrap();

        let mut log = RollingLogFile::open_on(TUESDAY, tmp.path(), "app", Rotation::Size(10), 5).unwrap();
        log.write_on(TUESDAY, b"two\n").unwrap();
        assert_eq!(names(tmp.path()), ["app.2026-12-21.log"]);
        assert_eq!(read(tmp.path(), "app.2026-12-21.log"), "one\ntwo\n");
    }

    #[test]
    fn reopening_continues_the_newest_file_by_number() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("app.2026-12-21.9.log"), FULL).unwrap();
        fs::write(tmp.path().join("app.2026-12-21.10.log"), "old\n").unwrap();
        open(tmp.path(), Rotation::SizeAndDaily(10), 5)
            .write_on(MONDAY, b"new\n")
            .unwrap();

        assert_eq!(read(tmp.path(), "app.2026-12-21.10.log"), "old\nnew\n");
    }

    #[test]
    fn a_clock_set_back_continues_the_newest_file() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("app.2026-12-22.log"), "old\n").unwrap();
        let mut log = open(tmp.path(), Rotation::SizeAndDaily(10), 1);
        log.write_on(MONDAY, b"longer\n").unwrap();
        log.write_on(MONDAY, b"next\n").unwrap();
        assert_eq!(names(tmp.path()), ["app.2026-12-22.1.log"]);
        assert_eq!(read(tmp.path(), "app.2026-12-22.1.log"), "next\n");
    }

    #[test]
    fn only_the_newest_files_are_kept_and_others_are_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let unrelated = [
            "app.1.log",
            "app.2026-12-20-14.log",
            "app.2026-12-20.01.log",
            "app.2026-12-20.txt",
            "app.log",
            "apple.2026-12-20.log",
        ];

        for name in unrelated {
            fs::write(tmp.path().join(name), "keep").unwrap();
        }

        fs::write(tmp.path().join("app.2026-12-20.log"), "old").unwrap();
        let mut log = open(tmp.path(), Rotation::SizeAndDaily(10), 2);
        for _ in 0..4 {
            log.write_on(MONDAY, FULL).unwrap();
        }

        let mut expected = [&unrelated[..], &["app.2026-12-21.2.log", "app.2026-12-21.3.log"]].concat();
        expected.sort_unstable();
        assert_eq!(names(tmp.path()), expected);
    }

    #[test]
    fn a_lower_limit_applies_when_opening() {
        let tmp = tempfile::tempdir().unwrap();
        for day in 17..=21 {
            fs::write(tmp.path().join(format!("app.2026-12-{day}.log")), "x").unwrap();
        }

        let _log = open(tmp.path(), Rotation::Daily, 0);
        assert_eq!(names(tmp.path()), ["app.2026-12-21.log"]);
    }

    #[test]
    fn writers_sharing_the_files_move_on_together() {
        let tmp = tempfile::tempdir().unwrap();
        let mut one = open(tmp.path(), Rotation::SizeAndDaily(10), 5);
        let mut two = open(tmp.path(), Rotation::SizeAndDaily(10), 5);
        one.write_on(MONDAY, FULL).unwrap();
        two.write_on(MONDAY, b"two\n").unwrap();
        one.write_on(MONDAY, b"one\n").unwrap();
        assert_eq!(read(tmp.path(), "app.2026-12-21.1.log"), "two\none\n");
        two.write_on(TUESDAY, b"two\n").unwrap();
        one.write_on(TUESDAY, b"one\n").unwrap();
        assert_eq!(read(tmp.path(), "app.2026-12-22.log"), "two\none\n");
    }

    #[test]
    fn messages_stay_in_the_file_when_the_next_cannot_be_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = open(tmp.path(), Rotation::SizeAndDaily(10), 5);
        log.write_on(MONDAY, FULL).unwrap();
        fs::create_dir(tmp.path().join("app.2026-12-21.1.log")).unwrap();
        log.write_on(MONDAY, b"kept\n").unwrap();
        assert_eq!(read(tmp.path(), "app.2026-12-21.log"), "0123456789\nkept\n");
    }
}

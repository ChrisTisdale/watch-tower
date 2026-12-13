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

//! The diagnostic log file: a new one each day or hour by the user's clock,
//! with the oldest deleted.

use crate::RotationType;
use crate::path_resolver::create_private_dir_all;
use chrono::{Local, NaiveDate, NaiveDateTime, Timelike as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Every log file ends in this, so cleaning up never deletes other files.
const LOG_FILE_SUFFIX: &str = ".log";

const DATE_FORMAT: &str = "%Y-%m-%d";

/// Writes to `<prefix>.<local date>.log`, or with the hour after the date when
/// rotating hourly.
#[derive(Debug)]
pub struct RollingLogFile {
    dir: PathBuf,
    prefix: String,
    rotation: RotationType,
    max_files: usize,
    stamp: String,
    file: File,
}

impl RollingLogFile {
    /// Opens the log file for the current time in `dir`, adding to it if it
    /// exists, and deletes the oldest others so `max_files` are left.
    pub fn open(dir: PathBuf, prefix: String, rotation: RotationType, max_files: usize) -> io::Result<Self> {
        Self::open_at(local_now(), dir, prefix, rotation, max_files)
    }

    fn open_at(
        now: NaiveDateTime,
        dir: PathBuf,
        prefix: String,
        rotation: RotationType,
        max_files: usize,
    ) -> io::Result<Self> {
        let stamp = stamp(rotation, now);
        let file = open_file(&dir, &prefix, &stamp)?;
        let log = Self {
            dir,
            prefix,
            rotation,
            max_files,
            stamp,
            file,
        };
        log.delete_old_files();
        Ok(log)
    }

    fn write_at(&mut self, now: NaiveDateTime, buf: &[u8]) -> io::Result<usize> {
        let stamp = stamp(self.rotation, now);
        // If the next file can't be opened, keep to this one and try again on
        // the next write, so nothing is lost.
        if stamp != self.stamp
            && let Ok(file) = open_file(&self.dir, &self.prefix, &stamp)
        {
            self.file = file;
            self.stamp = stamp;
            self.delete_old_files();
        }
        self.file.write(buf)
    }

    /// Deletes the oldest log files, never the current one. A file that can't
    /// be deleted is left for next time.
    fn delete_old_files(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut others: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| {
                let name = entry.file_name();
                let stamp = stamp_of(name.to_str()?, &self.prefix)?;
                (stamp != self.stamp).then(|| (stamp.to_owned(), entry.path()))
            })
            .collect();
        others.sort_unstable();
        let excess = others
            .len()
            .saturating_sub(self.max_files.saturating_sub(1));
        for (_, path) in others.into_iter().take(excess) {
            fs::remove_file(path).ok();
        }
    }
}

impl Write for RollingLogFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_at(local_now(), buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn local_now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// The part of the file name that says when the file was started. Later times
/// sort after earlier ones.
fn stamp(rotation: RotationType, now: NaiveDateTime) -> String {
    let date = now.format(DATE_FORMAT);
    match rotation {
        RotationType::Daily => date.to_string(),
        RotationType::Hourly => format!("{date}-{:02}", now.hour()),
    }
}

/// The stamp in `name` if it is a log file with this prefix, from either kind
/// of rotation.
fn stamp_of<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let stamp = name
        .strip_prefix(prefix)?
        .strip_prefix('.')?
        .strip_suffix(LOG_FILE_SUFFIX)?;
    let (date, hour) = stamp.split_at_checked("2026-01-31".len())?;
    NaiveDate::parse_from_str(date, DATE_FORMAT).ok()?;
    let is_hour = |hour: &str| hour.len() == 2 && hour.bytes().all(|byte| byte.is_ascii_digit());
    (hour.is_empty() || hour.strip_prefix('-').is_some_and(is_hour)).then_some(stamp)
}

fn open_file(dir: &Path, prefix: &str, stamp: &str) -> io::Result<File> {
    if !dir.exists() {
        create_private_dir_all(dir)?;
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join(format!("{prefix}.{stamp}{LOG_FILE_SUFFIX}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, day)
            .unwrap()
            .and_hms_opt(hour, 59, 59)
            .unwrap()
    }

    fn open(dir: &Path, now: NaiveDateTime, rotation: RotationType, max_files: usize) -> RollingLogFile {
        RollingLogFile::open_at(now, dir.to_owned(), "app".to_owned(), rotation, max_files).unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_new_file_starts_each_day_or_hour() {
        let daily = tempfile::tempdir().unwrap();
        let mut log = open(daily.path(), at(1, 22), RotationType::Daily, 5);
        log.write_at(at(1, 23), b"one\n").unwrap();
        log.write_at(at(2, 0), b"two\n").unwrap();
        assert_eq!(
            names(daily.path()),
            ["app.2026-01-01.log", "app.2026-01-02.log"]
        );
        assert_eq!(
            fs::read_to_string(daily.path().join("app.2026-01-01.log")).unwrap(),
            "one\n"
        );

        let hourly = tempfile::tempdir().unwrap();
        let mut log = open(hourly.path(), at(1, 8), RotationType::Hourly, 5);
        log.write_at(at(1, 9), b"one\n").unwrap();
        assert_eq!(
            names(hourly.path()),
            ["app.2026-01-01-08.log", "app.2026-01-01-09.log"]
        );
    }

    #[test]
    fn reopening_adds_to_the_file_and_deletes_nothing_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        for day in [1, 2, 2] {
            let mut log = open(dir.path(), at(day, 8), RotationType::Daily, 2);
            log.write_at(at(day, 8), b"line\n").unwrap();
        }
        assert_eq!(
            names(dir.path()),
            ["app.2026-01-01.log", "app.2026-01-02.log"]
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("app.2026-01-02.log")).unwrap(),
            "line\nline\n"
        );
    }

    #[test]
    fn only_the_oldest_log_files_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let others = ["app.log", "app.notes.log", "app2.2026-01-01.log", "app.2026-01-01.txt"];
        for name in others {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let mut log = open(dir.path(), at(1, 8), RotationType::Daily, 2);
        for day in 2..=4 {
            log.write_at(at(day, 8), b"line\n").unwrap();
        }
        let mut expected = [&others[..], &["app.2026-01-03.log", "app.2026-01-04.log"]].concat();
        expected.sort_unstable();
        assert_eq!(names(dir.path()), expected);
    }

    #[test]
    fn the_current_file_is_kept_whatever_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        for max_files in [0, 1] {
            let mut log = open(dir.path(), at(1, 8), RotationType::Daily, max_files);
            log.write_at(at(2, 8), b"line\n").unwrap();
            assert_eq!(names(dir.path()), ["app.2026-01-02.log"]);
        }
    }

    #[rstest]
    #[case("app.2026-01-31.log", Some("2026-01-31"))]
    #[case("app.2026-01-31-05.log", Some("2026-01-31-05"))]
    #[case("app.2026-13-31.log", None)]
    #[case("app.2026-01-31-5.log", None)]
    #[case("app.2026-01-31.old.log", None)]
    #[case("app.é026-01-31.log", None)]
    #[case("other.2026-01-31.log", None)]
    fn log_files_are_known_by_their_names(#[case] name: &str, #[case] stamp: Option<&str>) {
        assert_eq!(stamp_of(name, "app"), stamp);
    }
}

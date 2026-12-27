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

use std::io::Write;
use tracing_appender::non_blocking::{NonBlocking, NonBlockingBuilder, WorkerGuard};

/// Queues messages for `writer`, which writes them on a thread of its own. A
/// full queue makes logging wait instead of losing messages.
///
/// Dropping the guard waits for the queue to be written, for about a second at
/// most. Messages logged after that are lost.
pub fn in_background(writer: impl Write + Send + 'static) -> (NonBlocking, WorkerGuard) {
    NonBlockingBuilder::default().lossy(false).finish(writer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RollingLogFile, Rotation};
    use std::fs;

    #[test]
    fn dropping_the_guard_writes_the_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut writer, guard) =
            in_background(RollingLogFile::open(tmp.path(), "app", Rotation::Size(1000), 100).unwrap());

        let mut expected = String::new();
        for number in 0..500 {
            let line = format!("queued {number}\n");
            writer.write_all(line.as_bytes()).unwrap();
            expected.push_str(&line);
        }

        drop(guard);
        let mut files: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();

        assert!(files.len() > 1);
        files.sort_by_key(|text| expected.find(text.as_str()));
        assert_eq!(files.concat(), expected);
    }
}

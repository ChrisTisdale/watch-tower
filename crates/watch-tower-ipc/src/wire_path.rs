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
//! Paths on the wire, in the system's own encoding: the bytes on Unix, and
//! UTF-16 code units in little-endian order on Windows, including unpaired
//! surrogates. Client and server run on one machine, so every path the system
//! can name arrives unchanged.

use std::path::{Path, PathBuf};

/// Encodes a path of this system.
#[cfg(unix)]
#[must_use]
pub fn to_wire(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    path.as_os_str().as_bytes().to_vec()
}

/// Decodes a path of this system.
#[cfg(unix)]
#[must_use]
pub fn from_wire(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

/// Encodes a path of this system.
#[cfg(windows)]
#[must_use]
pub fn to_wire(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Decodes a path of this system, if it is whole code units.
#[cfg(windows)]
#[must_use]
pub fn from_wire(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt as _;
    let (units, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }

    let units: Vec<u16> = units.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    Some(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_arrives_unchanged() {
        let path = std::path::absolute("logs/app.log").expect("absolute");
        assert_eq!(from_wire(&to_wire(&path)), Some(path));
    }

    #[cfg(unix)]
    #[test]
    fn bytes_that_arent_utf8_arrive_unchanged() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff\xfe.log"));
        assert_eq!(from_wire(&to_wire(path)).as_deref(), Some(path));
    }

    #[cfg(windows)]
    #[test]
    fn unpaired_surrogates_arrive_unchanged() {
        use std::os::windows::ffi::OsStringExt as _;
        let path = PathBuf::from(std::ffi::OsString::from_wide(&[
            0x43, 0x3a, 0x5c, 0xd800, 0x61,
        ]));

        assert_eq!(from_wire(&to_wire(&path)), Some(path));
        assert_eq!(from_wire(&[0x41]), None, "half a code unit");
    }
}

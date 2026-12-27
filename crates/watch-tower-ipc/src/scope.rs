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

//! Who shares a process: launches that see the same files, have the same
//! rights and use the same screen. Different scopes use different endpoints
//! and never meet.
//!
//! A scope is never sent. Its hash is part of the endpoint's name, so two
//! launches with different scopes can't reach the same server.

use crate::PROTOCOL;
use crate::wire_path::to_wire;
use prost::Message as _;
use std::path::{Path, PathBuf};
use tracing::debug;
use watch_tower_platform::ipc::{self, EndpointName, ScopeFacts};

/// Who may share a process.
///
/// Two launches may share a process only if every field is equal. Fields that
/// don't apply to a system are left unset. It is encoded as protobuf only to
/// get stable bytes to hash. Any change here is a new major version, because
/// the hash is part of the endpoint's name.
#[derive(Clone, PartialEq, Eq, Hash, prost::Message)]
pub struct Scope {
    /// The configuration directory, made canonical, in the system's own
    /// encoding.
    #[prost(bytes = "vec", tag = "1")]
    pub config_dir: Vec<u8>,
    /// `wayland:` and the socket's absolute path, or `x11:` and the display
    /// without its screen number.
    #[prost(bytes = "vec", tag = "2")]
    pub display: Vec<u8>,
    /// The target of `/proc/self/ns/mnt`.
    #[prost(bytes = "vec", tag = "3")]
    pub mount_namespace: Vec<u8>,
    /// The effective and supplementary group IDs, sorted, without duplicates.
    #[prost(uint32, repeated, tag = "4")]
    pub groups: Vec<u32>,
    /// The user's security identifier in its binary form.
    #[prost(bytes = "vec", tag = "5")]
    pub windows_sid: Vec<u8>,
    /// The Terminal Services session.
    #[prost(uint32, tag = "6")]
    pub windows_session: u32,
    /// Whether the process is elevated.
    #[prost(bool, tag = "7")]
    pub elevated: bool,
}

/// The scope of this process, with the configuration directory it uses.
#[must_use]
pub fn current(config_dir: &Path) -> Scope {
    let scope = from_facts(config_dir, ipc::scope_facts());
    debug!(
        endpoint = %endpoint(&scope).scope,
        config_dir = %config_dir.display(),
        display = %String::from_utf8_lossy(&scope.display),
        mount_namespace = %String::from_utf8_lossy(&scope.mount_namespace),
        groups = ?scope.groups,
        windows_session = scope.windows_session,
        elevated = scope.elevated,
        "Found this process's scope"
    );

    scope
}

fn from_facts(config_dir: &Path, facts: ScopeFacts) -> Scope {
    Scope {
        config_dir: to_wire(&canonical(config_dir)),
        display: facts.display,
        mount_namespace: facts.mount_namespace,
        groups: facts.groups,
        windows_sid: facts.windows_sid,
        windows_session: facts.windows_session,
        elevated: facts.elevated,
    }
}

/// The endpoint of a scope: the protocol's name and major version, and the
/// scope's hash as 16 hexadecimal digits.
#[must_use]
pub fn endpoint(scope: &Scope) -> EndpointName {
    EndpointName {
        protocol: PROTOCOL.to_owned(),
        scope: format!("{:016x}", fnv1a(&scope.encode_to_vec())),
    }
}

/// The 64-bit FNV-1a hash.
///
/// It must give the same result in every version, which the standard
/// library's hasher doesn't promise. It isn't meant to be secure: two scopes
/// of one user on one machine would have to collide.
#[must_use]
pub fn fnv1a(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes.iter().fold(OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    })
}

/// `path` made canonical, so that `/cfg` and `/cfg/` match. A directory that
/// doesn't exist yet has its nearest existing parent made canonical, and the
/// rest added.
fn canonical(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    let mut existing = absolute.as_path();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(existing) {
            return missing
                .iter()
                .rev()
                .fold(canonical, |path, part| path.join(part));
        }

        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                missing.push(name.to_os_string());
                existing = parent;
            }
            _ => return absolute,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_fnv1a() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[cfg(unix)]
    #[test]
    fn a_scope_has_a_stable_endpoint() {
        let facts = ScopeFacts {
            groups: vec![12, 20],
            ..ScopeFacts::default()
        };

        let scope = from_facts(Path::new("/"), facts);
        let name = endpoint(&scope);
        assert_eq!(name.protocol, "watch-tower-v1");
        assert_eq!(
            name.scope,
            format!("{:016x}", fnv1a(&scope.encode_to_vec()))
        );

        // `config_dir` "/" and groups 12 and 20; nothing else is set.
        assert_eq!(
            scope.encode_to_vec(),
            [0x0a, 0x01, b'/', 0x22, 0x02, 12, 20]
        );
        assert_eq!(name.scope, "8f98a7dd8f0aa299");
    }

    #[test]
    fn spellings_of_one_directory_share_a_scope() {
        let tmp = tempfile::tempdir().expect("temporary folder");
        let dir = tmp.path().join("cfg");
        let before = canonical(&dir);
        std::fs::create_dir(&dir).expect("create");
        let after = canonical(&dir);
        assert_eq!(before, after, "before and after it is created");
        assert_eq!(canonical(&tmp.path().join("cfg/")), after);
        assert_eq!(canonical(&tmp.path().join("cfg/../cfg")), after);
        assert_eq!(
            canonical(&dir.join("not/yet")),
            after.join("not").join("yet")
        );

        #[cfg(unix)]
        {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&dir, &link).expect("link");
            assert_eq!(canonical(&link), after);
        }
    }
}

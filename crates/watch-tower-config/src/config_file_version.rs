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

use crate::{InvalidValue, StringOrI64Visitor};
use serde::{Deserialize, Serialize};
use std::fmt::Display;
use std::str::FromStr;

/// The version of the configuration file format.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i64)]
pub enum ConfigFileVersion {
    /// The first version.
    #[default]
    V1 = 1,
}

impl Display for ConfigFileVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::V1 => write!(f, "v1"),
        }
    }
}

/// The accepted spellings of the version.
const VERSIONS: &str = "1 or v1 or V1";

impl TryFrom<i64> for ConfigFileVersion {
    type Error = InvalidValue;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::V1),
            _ => Err(InvalidValue::new("config file version", value, VERSIONS)),
        }
    }
}

impl FromStr for ConfigFileVersion {
    type Err = InvalidValue;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "1" | "v1" | "V1" => Ok(Self::V1),
            _ => Err(InvalidValue::new("config file version", s, VERSIONS)),
        }
    }
}

impl Serialize for ConfigFileVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(match self {
            Self::V1 => 1,
        })
    }
}

impl<'de> Deserialize<'de> for ConfigFileVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StringOrI64Visitor::<Self>::new(VERSIONS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("1", ConfigFileVersion::V1)]
    #[case("v1", ConfigFileVersion::V1)]
    #[case("V1", ConfigFileVersion::V1)]
    fn config_file_version_from_str(#[case] version: &str, #[case] expected_version: ConfigFileVersion) {
        let config_file_version = ConfigFileVersion::from_str(version).unwrap();
        assert_eq!(config_file_version, expected_version);
    }

    #[test]
    fn config_file_version_from_str_invalid() {
        let result = ConfigFileVersion::from_str("invalid");
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid config file version: invalid (expected 1 or v1 or V1)"
        );
    }

    #[rstest]
    #[case(1, ConfigFileVersion::V1)]
    fn config_file_version_from_i64(#[case] version: i64, #[case] expected_version: ConfigFileVersion) {
        let config_file_version = ConfigFileVersion::try_from(version).unwrap();
        assert_eq!(config_file_version, expected_version);
    }

    #[test]
    fn config_file_version_from_i64_invalid() {
        let result = ConfigFileVersion::try_from(-1);
        assert_eq!(
            result.unwrap_err().to_string(),
            "invalid config file version: -1 (expected 1 or v1 or V1)"
        );
    }
}

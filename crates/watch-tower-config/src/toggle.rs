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

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt::{Display, Formatter};
use std::ops::Not;

/// Whether something that can be turned on and off is on. Files store it as
/// `true` or `false`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(from = "bool"))]
pub enum Toggle {
    /// It is turned off.
    #[default]
    Off,
    /// It is turned on.
    On,
}

impl Toggle {
    /// Whether it is turned on.
    #[must_use]
    pub const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }

    /// Whether it is turned off.
    #[must_use]
    pub const fn is_off(self) -> bool {
        matches!(self, Self::Off)
    }
}

impl From<bool> for Toggle {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

impl Not for Toggle {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::Off => Self::On,
            Self::On => Self::Off,
        }
    }
}

impl Display for Toggle {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::On => "on",
        })
    }
}

impl Serialize for Toggle {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(self.is_on())
    }
}

impl<'de> Deserialize<'de> for Toggle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        bool::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Holder {
        value: Toggle,
    }

    #[rstest]
    #[case(Toggle::Off, "value = false\n", "off")]
    #[case(Toggle::On, "value = true\n", "on")]
    fn it_is_stored_as_a_boolean_and_shown_in_words(#[case] value: Toggle, #[case] stored: &str, #[case] shown: &str) {
        assert_eq!(toml::to_string(&Holder { value }).unwrap(), stored);
        assert_eq!(toml::from_str::<Holder>(stored).unwrap(), Holder { value });
        assert_eq!(value.to_string(), shown);
        assert_eq!(Toggle::from(value.is_on()), value);
        assert_eq!(value.is_off(), !value.is_on());
        assert_eq!(!!value, value);
        assert_ne!(!value, value);
    }

    #[test]
    fn it_is_off_by_default_and_only_a_boolean() {
        assert_eq!(Toggle::default(), Toggle::Off);
        assert!(toml::from_str::<Holder>("value = 'on'").is_err());
    }
}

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

macro_rules! config_enum {
    (@join $first:literal $(, $rest:literal)*) => {
        concat!($first $(, " or ", $rest)*)
    };
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident($kind:literal) {
            $($(#[$vmeta:meta])* $variant:ident = $number:literal => $text:literal),+ $(,)?
        }
    ) => {
        #[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Default)]
        #[cfg_attr(feature = "schema", derive(::schemars::JsonSchema))]
        $(#[$meta])*
        $vis enum $name {
            $($(#[$vmeta])* #[cfg_attr(feature = "schema", schemars(rename = $text))] $variant),+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            const EXPECTED: &'static str = $crate::config_enum::config_enum!(@join $($text),+);

            /// The name written in the configuration file.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = $crate::InvalidValue;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::ALL
                    .iter()
                    .copied()
                    .find(|value| value.name().eq_ignore_ascii_case(s))
                    .ok_or_else(|| $crate::InvalidValue::new($kind, s, Self::EXPECTED))
            }
        }

        impl TryFrom<i64> for $name {
            type Error = $crate::InvalidValue;

            fn try_from(value: i64) -> Result<Self, $crate::InvalidValue> {
                match value {
                    $($number => Ok(Self::$variant),)+
                    _ => Err($crate::InvalidValue::new($kind, value, Self::EXPECTED)),
                }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.name())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                deserializer.deserialize_any($crate::StringOrI64Visitor::<Self>::new(Self::EXPECTED))
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}

pub(crate) use config_enum;

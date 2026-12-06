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

use serde::de;
use std::fmt::{Display, Formatter};
use std::marker::PhantomData;
use std::str::FromStr;

/// A Serde visitor for a value written either as a name or as a number.
#[derive(Debug, Copy, Clone)]
pub struct StringOrI64Visitor<T: TryFrom<i64> + FromStr>
where
    <T as FromStr>::Err: Display,
    <T as TryFrom<i64>>::Error: Display,
{
    expecting: &'static str,
    phantom: PhantomData<T>,
}

impl<T: TryFrom<i64> + FromStr> StringOrI64Visitor<T>
where
    <T as FromStr>::Err: Display,
    <T as TryFrom<i64>>::Error: Display,
{
    /// A visitor; `expecting` describes the accepted values in error messages.
    #[must_use]
    pub const fn new(expecting: &'static str) -> Self {
        Self {
            expecting,
            phantom: PhantomData,
        }
    }
}

impl<T: TryFrom<i64> + FromStr> de::Visitor<'_> for StringOrI64Visitor<T>
where
    <T as FromStr>::Err: Display,
    <T as TryFrom<i64>>::Error: Display,
{
    type Value = T;

    fn expecting(&self, formatter: &mut Formatter) -> std::fmt::Result {
        formatter.write_str(self.expecting)
    }

    fn visit_i8<E: de::Error>(self, v: i8) -> Result<Self::Value, E> {
        self.visit_i64(v.into())
    }

    fn visit_i16<E: de::Error>(self, v: i16) -> Result<Self::Value, E> {
        self.visit_i64(v.into())
    }

    fn visit_i32<E: de::Error>(self, v: i32) -> Result<Self::Value, E> {
        self.visit_i64(v.into())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        v.try_into().map_err(de::Error::custom)
    }

    fn visit_u8<E: de::Error>(self, v: u8) -> Result<Self::Value, E> {
        self.visit_u32(v.into())
    }

    fn visit_u16<E: de::Error>(self, v: u16) -> Result<Self::Value, E> {
        self.visit_u32(v.into())
    }

    fn visit_u32<E: de::Error>(self, v: u32) -> Result<Self::Value, E> {
        self.visit_u64(v.into())
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        let value = i64::try_from(v).map_err(de::Error::custom)?;
        value.try_into().map_err(de::Error::custom)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        v.parse().map_err(de::Error::custom)
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        self.visit_str(&v)
    }
}

#[cfg(test)]
mod tests {
    use crate::LoggingLevel;
    use serde::Deserialize as _;
    use serde::de::value::Error;

    fn level(value: impl for<'de> serde::de::IntoDeserializer<'de, Error>) -> Result<LoggingLevel, Error> {
        LoggingLevel::deserialize(value.into_deserializer())
    }

    #[test]
    fn integers_of_every_width_and_strings_are_read() {
        assert_eq!(level(3_u8).unwrap(), LoggingLevel::Info);
        assert_eq!(level(3_i16).unwrap(), LoggingLevel::Info);
        assert_eq!(level(5_u64).unwrap(), LoggingLevel::Error);
        assert_eq!(level("Debug").unwrap(), LoggingLevel::Debug);
        assert_eq!(level(String::from("off")).unwrap(), LoggingLevel::Off);
    }

    #[test]
    fn negative_overflowing_and_unknown_values_are_errors() {
        assert!(level(-1_i64).is_err());
        assert!(level(6_i32).is_err());
        assert!(level(u64::MAX).is_err());
        let err = level("loud").unwrap_err().to_string();
        assert!(err.contains("expected off or trace"), "{err}");
    }
}

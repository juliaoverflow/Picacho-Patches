//! Date and time-related types.

use core::{
    fmt::{Debug, Display, Formatter},
    hash::{Hash, Hasher},
};

use bounded_static::{IntoBoundedStatic, ToBoundedStatic};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::datetime::error::{DateTimeError, NaiveDateError};

/// Largest UTC offset (in minutes) representable here: less than a day.
const MAX_OFFSET_MINUTES: i16 = 24 * 60 - 1;

/// A `date-time`: a wall time to the second and its offset from UTC.
///
/// Two are equal when they are the same instant, whatever their offsets.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(into = "alloc::string::String"))]
#[cfg_attr(feature = "serde", serde(try_from = "alloc::string::String"))]
#[derive(Clone)]
pub struct DateTime {
    date: NaiveDate,
    hour: u8,
    minute: u8,
    second: u8,
    offset_minutes: i16,
}

impl DateTime {
    /// Constructs a date time, validating that it fits into IMAP.
    ///
    /// `offset_minutes` is the offset east of UTC, in minutes, e.g., `-480`
    /// for `-0800`.
    pub fn new(
        date: NaiveDate,
        hour: u8,
        minute: u8,
        second: u8,
        offset_minutes: i16,
    ) -> Result<Self, DateTimeError> {
        if hour > 23 {
            return Err(DateTimeError::HourOutOfRange { got: hour });
        }

        if minute > 59 {
            return Err(DateTimeError::MinuteOutOfRange { got: minute });
        }

        if second > 59 {
            return Err(DateTimeError::SecondOutOfRange { got: second });
        }

        if !(-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&offset_minutes) {
            return Err(DateTimeError::OffsetOutOfRange {
                got: offset_minutes,
            });
        }

        Ok(Self {
            date,
            hour,
            minute,
            second,
            offset_minutes,
        })
    }

    /// Local date.
    pub fn date(&self) -> NaiveDate {
        self.date.clone()
    }

    /// Local hour, in `0..=23`.
    pub fn hour(&self) -> u8 {
        self.hour
    }

    /// Local minute, in `0..=59`.
    pub fn minute(&self) -> u8 {
        self.minute
    }

    /// Local second, in `0..=59`.
    pub fn second(&self) -> u8 {
        self.second
    }

    /// Offset east of UTC, in minutes, in `-1439..=1439`.
    pub fn offset_minutes(&self) -> i16 {
        self.offset_minutes
    }

    /// Seconds since 1970-01-01T00:00:00Z.
    pub fn timestamp(&self) -> i64 {
        let time =
            i64::from(self.hour) * 3600 + i64::from(self.minute) * 60 + i64::from(self.second);

        self.date.days_since_1970() * 86_400 + time - i64::from(self.offset_minutes) * 60
    }
}

impl PartialEq for DateTime {
    fn eq(&self, other: &Self) -> bool {
        self.timestamp() == other.timestamp()
    }
}

impl Eq for DateTime {}

impl Hash for DateTime {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.timestamp().hash(state);
    }
}

/// RFC 3339, e.g., `1994-02-07T21:52:25-08:00`.
impl Display for DateTime {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        let sign = if self.offset_minutes < 0 { '-' } else { '+' };
        let offset = self.offset_minutes.unsigned_abs();

        write!(
            f,
            "{}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
            self.date,
            self.hour,
            self.minute,
            self.second,
            offset / 60,
            offset % 60,
        )
    }
}

impl Debug for DateTime {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        Display::fmt(self, f)
    }
}

/// What is serialized: RFC 3339, with `Z` for no offset.
#[cfg(feature = "serde")]
impl From<DateTime> for alloc::string::String {
    fn from(value: DateTime) -> Self {
        let mut text = alloc::string::ToString::to_string(&value);

        if value.offset_minutes == 0 {
            text.truncate(text.len() - "+00:00".len());
            text.push('Z');
        }

        text
    }
}

#[cfg(feature = "serde")]
impl TryFrom<alloc::string::String> for DateTime {
    type Error = DateTimeError;

    fn try_from(text: alloc::string::String) -> Result<Self, Self::Error> {
        let (date, time) = text
            .split_once(['T', 't', ' '])
            .ok_or(DateTimeError::Malformed)?;
        let date = parse_date(date).ok_or(DateTimeError::Malformed)??;

        let (time, offset) = match time.find(['+', '-', 'Z', 'z']) {
            Some(at) => time.split_at(at),
            None => return Err(DateTimeError::Malformed),
        };

        let mut time = time.split(':').map(two_digits);
        let (Some(Some(hour)), Some(Some(minute)), Some(Some(second)), None) =
            (time.next(), time.next(), time.next(), time.next())
        else {
            return Err(DateTimeError::Malformed);
        };

        let offset = match offset.split_at(1) {
            ("Z" | "z", "") => 0,
            (sign @ ("+" | "-"), digits) => {
                let (hh, mm) = digits.split_once(':').ok_or(DateTimeError::Malformed)?;
                let (Some(hh), Some(mm)) = (two_digits(hh), two_digits(mm)) else {
                    return Err(DateTimeError::Malformed);
                };
                let offset = i16::from(hh) * 60 + i16::from(mm);

                if sign == "-" { -offset } else { offset }
            }
            _ => return Err(DateTimeError::Malformed),
        };

        DateTime::new(date, hour, minute, second, offset)
    }
}

#[cfg(feature = "serde")]
fn two_digits(text: &str) -> Option<u8> {
    match text.as_bytes() {
        [tens @ b'0'..=b'9', ones @ b'0'..=b'9'] => Some((tens - b'0') * 10 + (ones - b'0')),
        _ => None,
    }
}

/// `YYYY-MM-DD`, the year with a sign or more digits where it has them:
/// `None` for other text, and an error for a date IMAP has no room for.
#[cfg(feature = "serde")]
fn parse_date(text: &str) -> Option<Result<NaiveDate, NaiveDateError>> {
    let (rest, day) = text.rsplit_once('-')?;
    let (year, month) = rest.rsplit_once('-')?;
    let year: i32 = year.parse().ok()?;
    let (month, day) = (two_digits(month)?, two_digits(day)?);

    Some(match u16::try_from(year) {
        Ok(year) if year <= 9999 => NaiveDate::new(year, month, day),
        _ => Err(NaiveDateError::YearOutOfRange { got: year }),
    })
}

impl IntoBoundedStatic for DateTime {
    type Static = Self;

    fn into_static(self) -> Self::Static {
        self
    }
}

impl ToBoundedStatic for DateTime {
    type Static = Self;

    fn to_static(&self) -> Self::Static {
        self.clone()
    }
}

/// A `date` of the proleptic Gregorian calendar, in years 0 to 9999.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(into = "alloc::string::String"))]
#[cfg_attr(feature = "serde", serde(try_from = "alloc::string::String"))]
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct NaiveDate {
    year: u16,
    month: u8,
    day: u8,
}

impl NaiveDate {
    /// Constructs a date, validating that it exists and fits into IMAP.
    pub fn new(year: u16, month: u8, day: u8) -> Result<Self, NaiveDateError> {
        if year > 9999 {
            return Err(NaiveDateError::YearOutOfRange { got: year.into() });
        }

        if !(1..=12).contains(&month) {
            return Err(NaiveDateError::MonthOutOfRange { got: month });
        }

        let max = days_in_month(year, month);

        if !(1..=max).contains(&day) {
            return Err(NaiveDateError::DayOutOfRange { got: day, max });
        }

        Ok(Self { year, month, day })
    }

    /// Year, in `0..=9999`.
    pub fn year(&self) -> u16 {
        self.year
    }

    /// Month, in `1..=12`.
    pub fn month(&self) -> u8 {
        self.month
    }

    /// Day of month, in `1..=31`.
    pub fn day(&self) -> u8 {
        self.day
    }

    /// Howard Hinnant's `days_from_civil`.
    fn days_since_1970(&self) -> i64 {
        // Years begin in March here, so the leap day ends them.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month = (i64::from(self.month) + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;

        era * 146_097 + day_of_era - 719_468
    }
}

/// `YYYY-MM-DD`.
impl Display for NaiveDate {
    fn fmt(&self, f: &mut Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl Debug for NaiveDate {
    fn fmt(&self, f: &mut Formatter) -> core::fmt::Result {
        Display::fmt(self, f)
    }
}

#[cfg(feature = "serde")]
impl From<NaiveDate> for alloc::string::String {
    fn from(value: NaiveDate) -> Self {
        alloc::string::ToString::to_string(&value)
    }
}

#[cfg(feature = "serde")]
impl TryFrom<alloc::string::String> for NaiveDate {
    type Error = NaiveDateError;

    fn try_from(text: alloc::string::String) -> Result<Self, Self::Error> {
        parse_date(&text).ok_or(NaiveDateError::Malformed)?
    }
}

impl IntoBoundedStatic for NaiveDate {
    type Static = Self;

    fn into_static(self) -> Self::Static {
        self
    }
}

impl ToBoundedStatic for NaiveDate {
    type Static = Self;

    fn to_static(&self) -> Self::Static {
        self.clone()
    }
}

fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Error-related types.
pub mod error {
    use thiserror::Error;

    #[derive(Clone, Debug, Eq, Error, Hash, Ord, PartialEq, PartialOrd)]
    pub enum DateTimeError {
        #[error(transparent)]
        Date(#[from] NaiveDateError),
        #[error("expected `hour <= 23`, got {got}")]
        HourOutOfRange { got: u8 },
        #[error("expected `minute <= 59`, got {got}")]
        MinuteOutOfRange { got: u8 },
        #[error("expected `second <= 59`, got {got}")]
        SecondOutOfRange { got: u8 },
        #[error("expected `-1439 <= offset <= 1439` (minutes), got {got}")]
        OffsetOutOfRange { got: i16 },
        #[error("expected a date and time as in RFC 3339")]
        Malformed,
    }

    #[derive(Clone, Debug, Eq, Error, Hash, Ord, PartialEq, PartialOrd)]
    pub enum NaiveDateError {
        #[error("expected `0 <= year <= 9999`, got {got}")]
        YearOutOfRange { got: i32 },
        #[error("expected `1 <= month <= 12`, got {got}")]
        MonthOutOfRange { got: u8 },
        #[error("expected `1 <= day <= {max}`, got {got}")]
        DayOutOfRange { got: u8, max: u8 },
        #[error("expected a date as `YYYY-MM-DD`")]
        Malformed,
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    #[cfg(feature = "serde")]
    use alloc::string::ToString;
    use std::println;

    use super::*;

    fn date(year: u16, month: u8, day: u8) -> NaiveDate {
        NaiveDate::new(year, month, day).unwrap()
    }

    #[test]
    fn test_new_date_time_failing() {
        let tests = [
            (
                DateTime::new(date(2020, 2, 1), 24, 0, 0, 0),
                DateTimeError::HourOutOfRange { got: 24 },
            ),
            (
                DateTime::new(date(2020, 2, 1), 0, 60, 0, 0),
                DateTimeError::MinuteOutOfRange { got: 60 },
            ),
            (
                DateTime::new(date(2020, 2, 1), 0, 0, 60, 0),
                DateTimeError::SecondOutOfRange { got: 60 },
            ),
            (
                DateTime::new(date(2020, 2, 1), 0, 0, 0, 1440),
                DateTimeError::OffsetOutOfRange { got: 1440 },
            ),
            (
                DateTime::new(date(2020, 2, 1), 0, 0, 0, -1440),
                DateTimeError::OffsetOutOfRange { got: -1440 },
            ),
        ];

        for (got, expected) in tests {
            println!("{}", got.clone().unwrap_err());
            println!("{:?}", got.clone().unwrap_err());
            assert_eq!(expected, got.unwrap_err());
        }

        assert!(DateTime::new(date(2020, 2, 1), 23, 59, 59, 1439).is_ok());
        assert!(DateTime::new(date(2020, 2, 1), 0, 0, 0, -1439).is_ok());
    }

    #[test]
    fn test_new_naive_date_failing() {
        let tests = [
            (
                NaiveDate::new(10000, 2, 1),
                NaiveDateError::YearOutOfRange { got: 10000 },
            ),
            (
                NaiveDate::new(2020, 0, 1),
                NaiveDateError::MonthOutOfRange { got: 0 },
            ),
            (
                NaiveDate::new(2020, 13, 1),
                NaiveDateError::MonthOutOfRange { got: 13 },
            ),
            (
                NaiveDate::new(2020, 1, 0),
                NaiveDateError::DayOutOfRange { got: 0, max: 31 },
            ),
            (
                NaiveDate::new(2020, 4, 31),
                NaiveDateError::DayOutOfRange { got: 31, max: 30 },
            ),
            (
                NaiveDate::new(2019, 2, 29),
                NaiveDateError::DayOutOfRange { got: 29, max: 28 },
            ),
            (
                NaiveDate::new(1900, 2, 29),
                NaiveDateError::DayOutOfRange { got: 29, max: 28 },
            ),
        ];

        for (got, expected) in tests {
            println!("{}", got.clone().unwrap_err());
            println!("{:?}", got.clone().unwrap_err());
            assert_eq!(expected, got.unwrap_err());
        }

        for year in [0, 2000, 2020, 9996] {
            assert!(NaiveDate::new(year, 2, 29).is_ok(), "{year}");
        }
    }

    #[test]
    fn test_debug() {
        assert_eq!(format!("{:?}", date(7, 2, 1)), "0007-02-01");
        assert_eq!(
            format!(
                "{:?}",
                DateTime::new(date(1994, 2, 7), 21, 52, 25, -480).unwrap()
            ),
            "1994-02-07T21:52:25-08:00"
        );
        assert_eq!(
            format!(
                "{:?}",
                DateTime::new(date(1994, 2, 7), 21, 52, 25, 0).unwrap()
            ),
            "1994-02-07T21:52:25+00:00"
        );
    }

    #[test]
    fn test_timestamp() {
        let at = |y, mo, d, h, mi, s, offset| {
            DateTime::new(date(y, mo, d), h, mi, s, offset)
                .unwrap()
                .timestamp()
        };

        assert_eq!(at(1970, 1, 1, 0, 0, 0, 0), 0);
        assert_eq!(at(2026, 7, 7, 2, 44, 25, -420), 1_783_417_465);
        assert_eq!(at(0, 1, 1, 0, 0, 0, 0), -62_167_219_200);
        assert_eq!(at(9999, 12, 31, 23, 59, 59, -1439), 253_402_387_139);
        assert_eq!(at(2000, 3, 1, 0, 0, 0, 0), 951_868_800);
        assert_eq!(
            DateTime::new(date(2020, 1, 1), 1, 0, 0, 60).unwrap(),
            DateTime::new(date(2020, 1, 1), 0, 0, 0, 0).unwrap(),
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn test_deserialization_date_time() {
        let valid_input = r#""2015-05-15T11:22:33+01:00""#;
        let invalid_input = r#""+12015-05-15T11:22:33+01:00""#;

        let date_time = serde_json::from_str::<DateTime>(valid_input)
            .expect("valid input should deserialize successfully");
        assert_eq!(
            date_time,
            DateTime::new(date(2015, 5, 15), 11, 22, 33, 60).unwrap(),
        );
        assert_eq!(serde_json::to_string(&date_time).unwrap(), valid_input);

        let utc = DateTime::new(date(2015, 5, 15), 11, 22, 33, 0).unwrap();
        assert_eq!(
            serde_json::to_string(&utc).unwrap(),
            r#""2015-05-15T11:22:33Z""#
        );

        let err = serde_json::from_str::<DateTime>(invalid_input)
            .expect_err("invalid input should not deserialize successfully");
        assert_eq!(err.to_string(), r"expected `0 <= year <= 9999`, got 12015");
    }

    #[cfg(feature = "serde")]
    #[test]
    fn test_deserialization_naive_date() {
        let valid_input = r#""2015-05-15""#;
        let invalid_input = r#""+12015-05-15""#;

        let naive_date = serde_json::from_str::<NaiveDate>(valid_input)
            .expect("valid input should deserialize successfully");
        assert_eq!(naive_date, date(2015, 5, 15));

        let err = serde_json::from_str::<NaiveDate>(invalid_input)
            .expect_err("invalid input should not deserialize successfully");
        assert_eq!(err.to_string(), r"expected `0 <= year <= 9999`, got 12015");
    }
}

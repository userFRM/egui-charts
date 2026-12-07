//! Time zones with optional IANA daylight-saving rules.

use std::{borrow::Cow, fmt, str::FromStr};

use chrono::{
    DateTime, Duration, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone,
    Timelike, Utc,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A validated time zone, independent of the optional time zone database.
///
/// UTC and fixed offsets (`+05:45`, `-03:30`, or `+00:19:32`) work in every
/// build. Signed offsets prefixed with `GMT` or `UTC` also work in every build:
/// one or two hour digits, four compact hour/minute digits, or one or two hour
/// digits followed by a colon and two minute digits (`GMT-5`, `GMT+0630`,
/// `UTC+5:45`). Digits must be ASCII, hours below 24 and minutes below 60;
/// prefixes are case-sensitive and whitespace is rejected. New fixed offsets
/// save as canonical signed offsets, such as `-05:00` or `+06:30`.
///
/// IANA names such as `America/New_York` need the `timezones` feature, enabled
/// by default. Recognized IANA names retain their identity, including `GMT+0`
/// and `GMT-0`. Unavailable names are rejected rather than approximated.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TimezoneId {
    name: Cow<'static, str>,
    zone: Zone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Zone {
    Fixed(FixedOffset),
    #[cfg(feature = "timezones")]
    Named(chrono_tz::Tz),
}

impl TimezoneId {
    /// Coordinated Universal Time.
    pub fn utc() -> Self {
        Self {
            name: Cow::Borrowed("UTC"),
            zone: Zone::Fixed(FixedOffset::east_opt(0).unwrap()),
        }
    }

    /// The zone of an IANA name or fixed offset, if available in this build.
    /// Accepts the signed ASCII `GMT`/`UTC` hour and minute forms documented on
    /// [`Self`], with canonical signed output; recognized IANA names keep their identity.
    pub fn named(name: &str) -> Option<Self> {
        name.parse().ok()
    }

    /// A constant offset east of UTC, in seconds, strictly between -24 and +24 hours.
    /// Negative values are west of UTC; fixed offsets have no daylight-saving changes.
    pub fn fixed_offset(seconds: i32) -> Option<Self> {
        let offset = FixedOffset::east_opt(seconds)?;
        Some(Self {
            name: Cow::Owned(offset.to_string()),
            zone: Zone::Fixed(offset),
        })
    }

    /// The IANA name, `UTC`, or signed fixed offset.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn offset(&self, fixed: FixedOffset) -> TimezoneOffset {
        TimezoneOffset {
            zone: self.clone(),
            fixed,
        }
    }

    /// Seconds east of UTC at `_utc` without cloning the zone's name.
    #[inline]
    pub(crate) fn utc_offset_seconds(&self, _utc: NaiveDateTime) -> i32 {
        match self.zone {
            Zone::Fixed(offset) => offset.local_minus_utc(),
            #[cfg(feature = "timezones")]
            Zone::Named(zone) => zone.offset_from_utc_datetime(&_utc).fix().local_minus_utc(),
        }
    }

    /// Constant seconds east of UTC for fixed-offset zones, or `None` for IANA zones.
    #[inline]
    pub(crate) fn fixed_offset_seconds(&self) -> Option<i32> {
        match self.zone {
            Zone::Fixed(offset) => Some(offset.local_minus_utc()),
            #[cfg(feature = "timezones")]
            Zone::Named(_) => None,
        }
    }
}

impl Default for TimezoneId {
    fn default() -> Self {
        Self::utc()
    }
}

impl FromStr for TimezoneId {
    type Err = super::ParseError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        if name == "UTC" {
            return Ok(Self::utc());
        }
        let bytes = name.as_bytes();
        if matches!(bytes.first(), Some(b'+' | b'-')) {
            let valid = matches!(bytes.len(), 6 | 9)
                && bytes[3] == b':'
                && (bytes.len() == 6 || bytes[6] == b':')
                && bytes.iter().enumerate().skip(1).all(|(i, b)| {
                    if i == 3 || i == 6 {
                        *b == b':'
                    } else {
                        b.is_ascii_digit()
                    }
                });
            if valid {
                let number = |i| i32::from(bytes[i] - b'0') * 10 + i32::from(bytes[i + 1] - b'0');
                let (hours, minutes) = (number(1), number(4));
                let seconds = if bytes.len() == 9 { number(7) } else { 0 };
                if hours < 24 && minutes < 60 && seconds < 60 {
                    let offset = hours * 3600 + minutes * 60 + seconds;
                    return Self::fixed_offset(if bytes[0] == b'-' { -offset } else { offset })
                        .ok_or_else(|| super::ParseError::new("time zone", name, "a fixed offset reads +HH:MM or -HH:MM, optionally with :SS, below 24 hours"));
                }
            }
            return Err(super::ParseError::new(
                "time zone",
                name,
                "a fixed offset reads +HH:MM or -HH:MM, optionally with :SS, below 24 hours",
            ));
        }
        #[cfg(feature = "timezones")]
        if let Ok(zone) = name.parse::<chrono_tz::Tz>() {
            return Ok(Self {
                name: Cow::Borrowed(zone.name()),
                zone: Zone::Named(zone),
            });
        }
        if let Some(suffix) = name
            .strip_prefix("GMT")
            .or_else(|| name.strip_prefix("UTC"))
            && let [sign @ (b'+' | b'-'), body @ ..] = suffix.as_bytes()
        {
            let invalid = || {
                super::ParseError::new(
                    "time zone",
                    name,
                    "a GMT or UTC offset needs signed H, HH, HHMM, H:MM or HH:MM, with hours below 24 and minutes below 60",
                )
            };
            let (hours, minutes): (&[u8], &[u8]) = match body {
                [_] | [_, _] => (body, b"00"),
                [_, b':', _, _] => (&body[..1], &body[2..]),
                [_, _, b':', _, _] => (&body[..2], &body[3..]),
                [_, _, _, _] => (&body[..2], &body[2..]),
                _ => return Err(invalid()),
            };
            if !hours.iter().chain(minutes).all(u8::is_ascii_digit) {
                return Err(invalid());
            }
            let number = |digits: &[u8]| {
                digits
                    .iter()
                    .fold(0, |n, digit| n * 10 + i32::from(*digit - b'0'))
            };
            let (hours, minutes) = (number(hours), number(minutes));
            if hours >= 24 || minutes >= 60 {
                return Err(invalid());
            }
            let seconds = hours * 3600 + minutes * 60;
            return Self::fixed_offset(if *sign == b'-' { -seconds } else { seconds })
                .ok_or_else(invalid);
        }
        Err(super::ParseError::new(
            "time zone",
            name,
            if cfg!(feature = "timezones") {
                "unknown IANA time zone"
            } else {
                "named time zones need the timezones feature"
            },
        ))
    }
}

impl fmt::Display for TimezoneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Serialize for TimezoneId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for TimezoneId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// An instant's UTC offset, retaining its zone for chrono calendar operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimezoneOffset {
    zone: TimezoneId,
    fixed: FixedOffset,
}

impl Offset for TimezoneOffset {
    fn fix(&self) -> FixedOffset {
        self.fixed
    }
}

impl fmt::Display for TimezoneOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fixed.fmt(f)
    }
}

impl TimeZone for TimezoneId {
    type Offset = TimezoneOffset;

    fn from_offset(offset: &Self::Offset) -> Self {
        offset.zone.clone()
    }

    fn offset_from_local_date(&self, _local: &NaiveDate) -> LocalResult<Self::Offset> {
        match self.zone {
            Zone::Fixed(offset) => LocalResult::Single(self.offset(offset)),
            #[cfg(feature = "timezones")]
            Zone::Named(zone) => zone
                .offset_from_local_date(_local)
                .map(|offset| self.offset(offset.fix())),
        }
    }

    fn offset_from_local_datetime(&self, _local: &NaiveDateTime) -> LocalResult<Self::Offset> {
        match self.zone {
            Zone::Fixed(offset) => LocalResult::Single(self.offset(offset)),
            #[cfg(feature = "timezones")]
            Zone::Named(zone) => zone
                .offset_from_local_datetime(_local)
                .map(|offset| self.offset(offset.fix())),
        }
    }

    fn offset_from_utc_date(&self, _utc: &NaiveDate) -> Self::Offset {
        match self.zone {
            Zone::Fixed(offset) => self.offset(offset),
            #[cfg(feature = "timezones")]
            Zone::Named(zone) => self.offset(zone.offset_from_utc_date(_utc).fix()),
        }
    }

    fn offset_from_utc_datetime(&self, _utc: &NaiveDateTime) -> Self::Offset {
        match self.zone {
            Zone::Fixed(offset) => self.offset(offset),
            #[cfg(feature = "timezones")]
            Zone::Named(zone) => self.offset(zone.offset_from_utc_datetime(_utc).fix()),
        }
    }
}

/// Local fields, falling back to UTC only beyond the representable date range.
pub(crate) fn local_time<T: TimeZone>(zone: T, time: DateTime<Utc>) -> NaiveDateTime {
    time.naive_utc()
        .checked_add_offset(zone.offset_from_utc_datetime(&time.naive_utc()).fix())
        .unwrap_or(time.naive_utc())
}

/// The first instant of a repeated wall time; a skipped time opens at the clock jump.
pub(crate) fn local_instant<T: TimeZone>(
    zone: T,
    mut local: NaiveDateTime,
) -> Option<DateTime<Utc>> {
    if let Some(time) = zone.from_local_datetime(&local).earliest() {
        return Some(time.to_utc());
    }
    local = local.with_nanosecond(0)?;
    for _ in 0..=24 * 60 * 60 {
        local = local.checked_add_signed(Duration::seconds(1))?;
        if let Some(time) = zone.from_local_datetime(&local).earliest() {
            return Some(time.to_utc());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixed_offsets_validate_and_preserve_saved_zones() {
        let check = |input: &str, expected_name: &str, seconds| {
            let zone = input
                .parse::<TimezoneId>()
                .unwrap_or_else(|err| panic!("{err}"));
            assert_eq!(zone.name(), expected_name, "{input}");
            for date in ["2024-01-15T12:00:00Z", "2024-07-15T12:00:00Z"] {
                let utc = date.parse::<DateTime<Utc>>().unwrap().naive_utc();
                assert_eq!(
                    zone.offset_from_utc_datetime(&utc).fix().local_minus_utc(),
                    seconds,
                    "{input} at {date}"
                );
            }
            let saved = serde_json::to_string(&zone).unwrap();
            assert_eq!(saved, format!("\"{expected_name}\""), "{input}");
            let raw = serde_json::to_string(input).unwrap();
            assert_eq!(
                serde_json::from_str::<TimezoneId>(&raw).unwrap(),
                zone,
                "{input}"
            );
            assert_eq!(
                serde_json::from_str::<TimezoneId>(&saved).unwrap(),
                zone,
                "{input}"
            );
        };
        // Literal seconds: hours x 3600 plus minutes x 60, with the sign on both.
        let cases: &[(&[&str], i32, &str)] = &[
            (&["-5", "-05", "-0500", "-5:00", "-05:00"], -18000, "-05:00"),
            (&["+11", "+1100", "+11:00"], 39600, "+11:00"),
            (&["+0630", "+6:30", "+06:30"], 23400, "+06:30"),
            (&["+0545", "+5:45", "+05:45"], 20700, "+05:45"),
            (&["-0330", "-3:30", "-03:30"], -12600, "-03:30"),
            (&["+0001", "+0:01", "+00:01"], 60, "+00:01"),
            (&["-0030", "-0:30", "-00:30"], -1800, "-00:30"),
            (&["+23", "+2300", "+23:00"], 82800, "+23:00"),
            (&["+2359", "+23:59"], 86340, "+23:59"),
            (&["-2359", "-23:59"], -86340, "-23:59"),
            (
                &[
                    "+00", "-00", "+0000", "-0000", "+0:00", "-0:00", "+00:00", "-00:00",
                ],
                0,
                "+00:00",
            ),
        ];
        for prefix in ["GMT", "UTC"] {
            for &(suffixes, seconds, expected_name) in cases {
                for suffix in suffixes {
                    check(&format!("{prefix}{suffix}"), expected_name, seconds);
                }
            }
        }
        for input in ["UTC+0", "UTC-0"] {
            check(input, "+00:00", 0);
        }

        let reject = |input: &str| {
            assert_eq!(input.parse::<TimezoneId>().unwrap_err().input(), input);
            let saved = serde_json::to_string(input).unwrap();
            assert!(
                serde_json::from_str::<TimezoneId>(&saved).is_err(),
                "{input:?}"
            );
        };
        for prefix in ["GMT", "UTC"] {
            for suffix in [
                "+",
                "-",
                "+24",
                "-24",
                "+2400",
                "-2400",
                "+24:00",
                "-24:00",
                "+2360",
                "-2360",
                "+23:60",
                "-23:60",
                "+0060",
                "+0:60",
                "+530",
                "+123",
                "+12345",
                "+1:2",
                "+01:2",
                "+1:234",
                "+:30",
                "+01:00:00",
                "+010000",
                "++5",
                "+-5",
                "--5",
                "-+5",
                "+5.5",
                "+NaN",
                "+inf",
                "+999999999999999999999999",
                "+5junk",
                "+05:30Z",
                "+ 5",
                "+05: 30",
                "+05:30\n",
                "+５",
                "+０６３０",
                "+5:３０",
                "+é",
                "+5\0",
                "+5\t",
            ] {
                reject(&format!("{prefix}{suffix}"));
            }
        }
        for input in [
            "", " GMT-5", "GMT-5 ", "gmt-5", "utc+11", "GmT+1", "GMT5", "UTC11", "UTC+", "GMT−5",
            "GMTUTC+5", "+5", "+0630",
        ] {
            reject(input);
        }

        assert_eq!(TimezoneId::default().name(), "UTC");
        for (input, expected_name, seconds) in [
            ("UTC", "UTC", 0),
            ("+00:00", "+00:00", 0),
            ("-00:00", "+00:00", 0),
            ("+00:19:32", "+00:19:32", 1172),
            ("+23:59:59", "+23:59:59", 86399),
            ("-23:59:59", "-23:59:59", -86399),
        ] {
            check(input, expected_name, seconds);
        }
        for input in ["GMT+0", "GMT-0"] {
            let expected_name = if cfg!(feature = "timezones") {
                input
            } else {
                "+00:00"
            };
            check(input, expected_name, 0);
        }
        for (input, seconds) in [("GMT", 0), ("GMT0", 0), ("Etc/GMT+5", -18000)] {
            if cfg!(feature = "timezones") {
                check(input, input, seconds);
            } else {
                reject(input);
            }
        }
    }
}

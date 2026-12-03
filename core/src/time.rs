//! Go-compatible timestamps.
//!
//! [`GoTime`] behaves like Go's `time.Time` at both boundaries:
//! - JSON: RFC 3339 with trailing fractional zeros trimmed (Go's `RFC3339Nano`); the zero
//!   value is `0001-01-01T00:00:00Z` and `null` decodes to it.
//! - SQLite: the Go driver (modernc.org/sqlite) writes `t.String()`, e.g.
//!   `2026-12-03 09:17:10.689725 +0000 UTC`, sometimes with a monotonic suffix (`m=+55.5`);
//!   `CURRENT_TIMESTAMP` columns hold `2026-12-03 09:17:10`. Queries compare these strings
//!   lexically, so we write the same `t.String()` form.

use std::fmt;
use std::ops::Deref;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Go's zero `time.Time`: 0001-01-01T00:00:00Z.
pub const GO_ZERO_TIME: DateTime<Utc> = match DateTime::from_timestamp(-62_135_596_800, 0) {
    Some(t) => t,
    None => panic!("invalid Go zero time"),
};

/// Whether `t` is Go's zero time (`t.IsZero()`).
pub fn is_go_zero(t: &DateTime<Utc>) -> bool {
    *t == GO_ZERO_TIME
}

/// A UTC instant that defaults to, serializes and is stored like Go's `time.Time`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GoTime(pub DateTime<Utc>);

impl GoTime {
    pub fn now() -> Self {
        Self(Utc::now())
    }
}

impl Default for GoTime {
    fn default() -> Self {
        Self(GO_ZERO_TIME)
    }
}

impl From<DateTime<Utc>> for GoTime {
    fn from(t: DateTime<Utc>) -> Self {
        Self(t)
    }
}

impl Deref for GoTime {
    type Target = DateTime<Utc>;
    fn deref(&self) -> &DateTime<Utc> {
        &self.0
    }
}

impl fmt::Display for GoTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&json_format(&self.0))
    }
}

/// Go's `RFC3339Nano` JSON encoding.
fn json_format(t: &DateTime<Utc>) -> String {
    let s = t.to_rfc3339_opts(SecondsFormat::Nanos, true);
    // "2006-01-02T15:04:05.123000000Z" -> "2006-01-02T15:04:05.123Z"
    let body = s
        .trim_end_matches('Z')
        .trim_end_matches('0')
        .trim_end_matches('.');
    format!("{body}Z")
}

impl Serialize for GoTime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&json_format(&self.0))
    }
}

impl<'de> Deserialize<'de> for GoTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Option::<String>::deserialize(d)? {
            None => Ok(Self::default()),
            Some(s) => DateTime::parse_from_rfc3339(&s)
                .map(|t| Self(t.with_timezone(&Utc)))
                .map_err(serde::de::Error::custom),
        }
    }
}

/// Go's `t.String()` for a UTC time, e.g. `2026-12-03 09:17:10.5 +0000 UTC`.
pub(crate) fn sql_string(t: &DateTime<Utc>) -> String {
    format!("{} UTC", go_string_body(t))
}

/// Go's `t.String()` for `t.Local()`, as Go writes `time.Now()` values.
///
/// Go prints the zone's abbreviation (`GMT`, `BST`); chrono cannot name local zones, so we
/// print `UTC` at offset zero and otherwise Go's unnamed-zone form (`+01`). Go and
/// [`parse`] read the numeric offset, so the abbreviation does not affect the value.
pub(crate) fn sql_string_local(t: &DateTime<Utc>) -> String {
    let local = t.with_timezone(&Local);
    let offset = local.offset().local_minus_utc();
    let abbreviation = if offset == 0 {
        "UTC".to_string()
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        format!("{sign}{:02}", offset.abs() / 3600)
    };
    format!("{} {abbreviation}", go_string_body(&local))
}

/// `2006-01-02 15:04:05.999999999 -0700` in `t`'s zone.
fn go_string_body<Tz: TimeZone>(t: &DateTime<Tz>) -> String
where
    Tz::Offset: fmt::Display,
{
    let base = t.format("%Y-%m-%d %H:%M:%S");
    let offset = t.format("%z");
    let nanos = t.timestamp_subsec_nanos();
    if nanos == 0 {
        return format!("{base} {offset}");
    }
    let frac = format!("{nanos:09}");
    format!("{base}.{} {offset}", frac.trim_end_matches('0'))
}

/// Parse every timestamp format the Go driver reads back.
pub(crate) fn parse(s: &str) -> Option<DateTime<Utc>> {
    let s = match s.find(" m=") {
        Some(i) => &s[..i],
        None => s,
    }
    .trim();

    // Go `t.String()`: "<date> <time> <offset> <zone abbreviation>".
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 3 {
        let joined = format!("{} {} {}", parts[0], parts[1], parts[2]);
        if let Ok(t) = DateTime::parse_from_str(&joined, "%Y-%m-%d %H:%M:%S%.f %z") {
            return Some(t.with_timezone(&Utc));
        }
    }

    let s = s.trim_end_matches('Z');
    for f in ["%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%dT%H:%M:%S%.f%:z"] {
        if let Ok(t) = DateTime::parse_from_str(s, f) {
            return Some(t.with_timezone(&Utc));
        }
    }
    for f in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            return Some(t.and_utc());
        }
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()
        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc())
}

impl ToSql for GoTime {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(sql_string(&self.0)))
    }
}

impl FromSql for GoTime {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value {
            ValueRef::Text(bytes) => {
                let s = std::str::from_utf8(bytes).map_err(|e| FromSqlError::Other(Box::new(e)))?;
                parse(s).map(GoTime).ok_or_else(|| {
                    FromSqlError::Other(format!("unrecognised timestamp {s:?}").into())
                })
            }
            ValueRef::Integer(secs) => DateTime::from_timestamp(secs, 0)
                .map(GoTime)
                .ok_or(FromSqlError::OutOfRange(secs)),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, FixedOffset};

    #[test]
    fn zero_value_matches_go() {
        assert!(is_go_zero(&GoTime::default()));
        assert_eq!(GO_ZERO_TIME.to_rfc3339(), "0001-01-01T00:00:00+00:00");
        assert_eq!(
            serde_json::to_string(&GoTime::default()).unwrap(),
            r#""0001-01-01T00:00:00Z""#
        );
        assert_eq!(sql_string(&GO_ZERO_TIME), "0001-01-01 00:00:00 +0000 UTC");
        let null: GoTime = serde_json::from_str("null").unwrap();
        assert!(is_go_zero(&null));
    }

    #[test]
    fn json_matches_go_rfc3339_nano() {
        let whole = Utc.with_ymd_and_hms(2026, 9, 16, 20, 44, 27).unwrap();
        assert_eq!(GoTime(whole).to_string(), "2026-09-16T20:44:27Z");
        let frac = whole + Duration::microseconds(689_720);
        assert_eq!(GoTime(frac).to_string(), "2026-09-16T20:44:27.68972Z");
    }

    #[test]
    fn sql_formats_like_go_time_string() {
        let t = Utc.with_ymd_and_hms(2026, 12, 3, 9, 17, 10).unwrap();
        assert_eq!(sql_string(&t), "2026-12-03 09:17:10 +0000 UTC");
        let t = t + Duration::microseconds(689_725);
        assert_eq!(sql_string(&t), "2026-12-03 09:17:10.689725 +0000 UTC");

        let bst = FixedOffset::east_opt(3600).unwrap();
        assert_eq!(
            go_string_body(&t.with_timezone(&bst)),
            "2026-12-03 10:17:10.689725 +0100"
        );
        assert_eq!(
            parse(&sql_string_local(&t)),
            Some(t),
            "local form round-trips"
        );
    }

    #[test]
    fn parses_every_stored_variant() {
        let base = Utc.with_ymd_and_hms(2026, 11, 30, 8, 41, 27).unwrap();
        let frac = base + Duration::microseconds(532_707);
        assert_eq!(parse("2026-11-30 08:41:27 +0000 UTC"), Some(base));
        assert_eq!(
            parse("2026-11-30 08:41:27.532707 +0000 GMT m=+55.545977251"),
            Some(frac)
        );
        assert_eq!(parse("2026-11-30 09:41:27.532707 +0100 BST"), Some(frac));
        assert_eq!(parse("2026-11-30 09:41:27 +0100 +01"), Some(base));
        assert_eq!(parse("2026-11-30 08:41:27"), Some(base));
        assert_eq!(parse("2026-11-30T08:41:27Z"), Some(base));
        assert_eq!(parse("2026-11-30T09:41:27+01:00"), Some(base));
        assert_eq!(parse("not a time"), None);
    }
}

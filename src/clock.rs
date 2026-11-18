//! Wall-clock time: UTC instants, RFC 3339 text and calendar dates.
use anyhow::{Context, Result};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
pub(crate) use time::{Date, Duration, OffsetDateTime};

pub(crate) fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

/// `at` as RFC 3339 text, for example `2026-11-18T12:00:00Z`.
pub(crate) fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap_or_default()
}

pub(crate) fn now_rfc3339() -> String {
    rfc3339(now())
}

/// Parses RFC 3339 text into a UTC instant.
pub(crate) fn parse_rfc3339(text: &str) -> Result<OffsetDateTime> {
    Ok(OffsetDateTime::parse(text, &Rfc3339)
        .with_context(|| format!("invalid RFC 3339 time {text}"))?
        .to_offset(time::UtcOffset::UTC))
}

/// Parses a `YYYY-MM-DD` calendar date.
pub(crate) fn parse_date(text: &str) -> Result<Date> {
    Date::parse(text, format_description!("[year]-[month]-[day]"))
        .with_context(|| format!("invalid date {text}; expected YYYY-MM-DD"))
}

pub(crate) fn today() -> Date {
    now().date()
}

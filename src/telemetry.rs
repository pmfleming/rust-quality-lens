use crate::clock::{Duration, OffsetDateTime};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::evidence::Evidence;
use crate::measurement::{Publication, Rows};
use crate::schema::{OperationalSignal, TelemetryWindow};
use crate::util::stable_hash;

const MAX_FUTURE_SKEW_SECONDS: i64 = 300;
/// The tool name operational evidence is stored under.
const TOOL: &str = "operational-evidence";

pub(crate) fn ingest(config: &LensConfig, input: &Path, max_age_hours: u64) -> Result<PathBuf> {
    let text = fs::read_to_string(input)
        .with_context(|| format!("reading telemetry evidence {}", input.display()))?;
    let value: Value = serde_json::from_str(&text)?;
    let signals = value["signals"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("telemetry input requires a signals array"))?;
    let window_end = value["window"]["end"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("telemetry input requires window.end as RFC 3339"))?;
    let end = crate::clock::parse_rfc3339(window_end).context("invalid telemetry window.end")?;
    let now = crate::clock::now();
    let age_hours = telemetry_age_hours(end, now)?;
    let stale = telemetry_expired(end, now, max_age_hours)?;
    let records = signals
        .iter()
        .map(normalize_signal)
        .collect::<Result<Vec<_>>>()?;
    let unknown = records
        .iter()
        .filter(|record| record.status == "unknown")
        .count();
    let confidence = json!({
        "complete": !stale && unknown == 0,
        "partial": stale || unknown > 0,
        "confidence_scope": "observed_production_telemetry",
        "required_inputs": ["normalized_telemetry_signals", "observation_window"],
        "observed_inputs": {"signal_count": records.len(), "window_end": window_end},
        "missing_input": [],
        "stale_input": if stale { vec![format!("telemetry window ended {age_hours} hours ago")] } else { Vec::<String>::new() },
        "unsupported_pattern": if unknown > 0 { vec![format!("{unknown} signals have unknown status")] } else { Vec::<String>::new() },
    });
    let window = TelemetryWindow {
        input_path: crate::util::normalize_slashes(input),
        input_digest: stable_hash(&text),
        window_start: value["window"]["start"].as_str().map(String::from),
        window_end: window_end.into(),
        age_hours,
        max_age_hours,
    };
    let mut rows = Rows::default();
    rows.add(vec![window]).add(records);
    crate::measurement::publish(
        config,
        &crate::measurement::InputSnapshot::capture(config),
        &[Publication::rows(TOOL.into(), confidence, rows)],
    )
}

fn telemetry_age_hours(end: OffsetDateTime, now: OffsetDateTime) -> Result<u64> {
    if end > now + Duration::seconds(MAX_FUTURE_SKEW_SECONDS) {
        bail!(
            "telemetry window.end {end} is in the future beyond the allowed {} second clock skew",
            MAX_FUTURE_SKEW_SECONDS
        );
    }
    Ok((now - end).whole_hours().max(0) as u64)
}

fn telemetry_expired(end: OffsetDateTime, now: OffsetDateTime, max_age_hours: u64) -> Result<bool> {
    // Keep the rounded age for display only, never for enforcing a deadline.
    telemetry_age_hours(end, now)?;
    let maximum = i64::try_from(max_age_hours)
        .ok()
        .and_then(|hours| hours.checked_mul(3600))
        .map(Duration::seconds)
        .context("telemetry max_age_hours is out of range")?;
    Ok(now - end > maximum)
}

fn validate_freshness(window: &TelemetryWindow, now: OffsetDateTime) -> Result<()> {
    let end = crate::clock::parse_rfc3339(&window.window_end)?;
    let maximum = window.max_age_hours;
    anyhow::ensure!(
        !telemetry_expired(end, now, maximum)?,
        "telemetry observation window exceeds the {maximum} hour age limit"
    );
    Ok(())
}

/// Why stored operational evidence has expired by the wall clock, if it has:
/// telemetry ages out independently of the measured inputs.
pub(crate) fn expired(evidence: &Evidence) -> Option<String> {
    let windows = evidence.rows::<TelemetryWindow>(TOOL).unwrap_or_default();
    validate_freshness(windows.first()?, crate::clock::now())
        .err()
        .map(|error| error.to_string())
}

/// The stored operational signals whose status is `breached`.
pub(crate) fn breaches(evidence: &Evidence) -> Vec<Value> {
    evidence
        .rows::<OperationalSignal>(TOOL)
        .unwrap_or_default()
        .into_iter()
        .filter(|signal| signal.status == "breached")
        .filter_map(|signal| serde_json::to_value(signal).ok())
        .collect()
}

fn normalize_signal(signal: &Value) -> Result<OperationalSignal> {
    let id = required_string(signal, "id")?;
    let kind = required_string(signal, "kind")?;
    let status = required_string(signal, "status")?;
    if !matches!(status, "healthy" | "breached" | "unknown") {
        bail!("telemetry signal {id} has invalid status {status}");
    }
    let source = required_string(signal, "source")?;
    let value = signal["value"]
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("telemetry signal {id} requires a numeric value"))?;
    Ok(OperationalSignal {
        signal_id: id.into(),
        kind: kind.into(),
        status: status.into(),
        value,
        unit: signal["unit"].as_str().map(String::from),
        threshold: signal["threshold"].as_f64(),
        modules: signal["modules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        service: signal["service"].as_str().map(String::from),
        source: source.into(),
    })
}

fn required_string<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("telemetry signal requires non-empty {field}"))
}

#[cfg(test)]
mod tests {
    use super::{normalize_signal, telemetry_age_hours, telemetry_expired, validate_freshness};
    use crate::clock::Duration;
    use serde_json::json;

    #[test]
    fn freshness_is_exact_and_rechecked_at_consumption() -> anyhow::Result<()> {
        let end = crate::clock::parse_rfc3339("2026-08-20T12:00:00Z")?;
        assert_eq!(
            telemetry_age_hours(end + Duration::minutes(4), end).ok(),
            Some(0)
        );
        assert!(telemetry_age_hours(end + Duration::minutes(6), end).is_err());
        assert_eq!(
            telemetry_age_hours(end - Duration::hours(25), end).ok(),
            Some(25)
        );
        let document = crate::schema::TelemetryWindow {
            input_path: String::new(),
            input_digest: String::new(),
            window_start: None,
            window_end: crate::clock::rfc3339(end),
            age_hours: 0,
            max_age_hours: 24,
        };
        let boundary = end + Duration::hours(24);
        assert!(validate_freshness(&document, boundary).is_ok());
        assert!(validate_freshness(&document, boundary + Duration::nanoseconds(1)).is_err());
        assert!(telemetry_expired(
            end,
            boundary + Duration::minutes(30),
            24
        )?);
        assert!(validate_freshness(&document, end + Duration::days(30)).is_err());
        assert!(telemetry_expired(end, end, u64::MAX).is_err());
        Ok(())
    }

    #[test]
    fn telemetry_status_must_be_explicit() {
        let signal = normalize_signal(&json!({
            "id": "api-errors",
            "kind": "error-rate",
            "status": "breached",
            "value": 2.1,
            "unit": "percent",
            "source": "prometheus"
        }));
        assert_eq!(
            signal.ok().map(|value| value.status),
            Some("breached".to_string())
        );
        assert!(
            normalize_signal(&json!({
                "id": "bad", "kind": "error-rate", "status": "maybe", "value": 1, "source": "test"
            }))
            .is_err()
        );
    }
}

//! Readers for fields of a producer's JSON output, used when projecting it to
//! typed rows. Absent or mistyped fields read as empty, never as an error:
//! completeness is reported separately by the producer's confidence.
use serde_json::Value;

/// A string field; empty when absent.
pub(crate) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

/// A string as itself, any other non-null value as its JSON text.
pub(crate) fn optional(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// An unsigned integer field; zero when absent.
pub(crate) fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

/// The elements of an array field; none when absent.
pub(crate) fn each(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// Array elements joined by `separator`: strings as-is, others as JSON.
pub(crate) fn joined(value: &Value, separator: &str) -> String {
    each(value)
        .map(|item| item.as_str().map_or_else(|| item.to_string(), String::from))
        .collect::<Vec<_>>()
        .join(separator)
}

/// Newline-separated array elements.
pub(crate) fn lines(value: &Value) -> String {
    joined(value, "\n")
}

/// The number of elements of an array field.
pub(crate) fn len(value: &Value) -> u64 {
    value.as_array().map_or(0, |items| items.len() as u64)
}

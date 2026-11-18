//! Executed compatibility and resource profile tables (tool `quality-profiles`).
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Totals over every declared profile, and the runner they ran on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ProfileSummary {
    pub(crate) profile_count: u64,
    pub(crate) failed_or_unavailable: u64,
    pub(crate) declared_compatibility: u64,
    pub(crate) executed_compatibility: u64,
    pub(crate) passed_compatibility: u64,
    pub(crate) compilation_confirmed: u64,
    pub(crate) test_profiles_declared: u64,
    pub(crate) test_profiles_passed: u64,
    pub(crate) pass_percent: Option<f64>,
    pub(crate) test_pass_percent: Option<f64>,
    pub(crate) os: String,
    pub(crate) arch: String,
    pub(crate) host: Option<String>,
    /// Compiler-affecting environment variables, as JSON.
    pub(crate) compiler_environment: String,
}

impl Table for ProfileSummary {
    const NAME: &'static str = "profile_summary";
}

/// One compatibility profile's build or test.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CompatibilityResult {
    pub(crate) profile_id: String,
    pub(crate) operation: String,
    pub(crate) toolchain: String,
    pub(crate) resolved_toolchain: Option<String>,
    pub(crate) target: Option<String>,
    /// `passed`, `failed`, `unavailable`, `timed-out` or `skipped`.
    pub(crate) status: String,
    pub(crate) executed: bool,
    pub(crate) compilation_confirmed: bool,
    pub(crate) compiler: Option<String>,
    pub(crate) cargo: Option<String>,
    pub(crate) complete: bool,
    /// Newline-separated.
    pub(crate) limitations: String,
}

impl Table for CompatibilityResult {
    const NAME: &'static str = "compatibility_result";
}

/// One resource profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResourceResult {
    pub(crate) profile_id: String,
    pub(crate) kind: String,
    pub(crate) status: String,
    pub(crate) profiler: Option<String>,
    pub(crate) complete: bool,
    /// Newline-separated.
    pub(crate) limitations: String,
}

impl Table for ResourceResult {
    const NAME: &'static str = "resource_result";
}

/// One phase or iteration of a resource profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResourceObservation {
    pub(crate) profile_id: String,
    pub(crate) phase: String,
    pub(crate) iteration: u64,
    pub(crate) command_status: Option<String>,
    pub(crate) duration_ms: Option<u64>,
}

impl Table for ResourceObservation {
    const NAME: &'static str = "resource_observation";
}

/// One measured value of an observation (`elapsed_ms`, `peak_rss_bytes`, ...).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResourceMetric {
    pub(crate) profile_id: String,
    pub(crate) iteration: u64,
    pub(crate) metric: String,
    pub(crate) value: f64,
}

impl Table for ResourceMetric {
    const NAME: &'static str = "resource_metric";
}

/// A declared budget checked against an observation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResourceBudget {
    pub(crate) profile_id: String,
    pub(crate) iteration: u64,
    pub(crate) metric: String,
    pub(crate) maximum: f64,
    pub(crate) observed: Option<f64>,
    /// `healthy`, `breached` or `unknown`.
    pub(crate) status: String,
}

impl Table for ResourceBudget {
    const NAME: &'static str = "resource_budget";
}

/// A workspace build artifact a build observation produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResourceArtifact {
    pub(crate) profile_id: String,
    pub(crate) iteration: u64,
    pub(crate) package_id: String,
    pub(crate) target: String,
    pub(crate) kind: String,
    pub(crate) path: String,
    pub(crate) bytes: u64,
}

impl Table for ResourceArtifact {
    const NAME: &'static str = "resource_artifact";
}

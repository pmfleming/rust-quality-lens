//! Configured manual enter/leave protocol balance tables.
use crate::store::Table;
use serde::{Deserialize, Serialize};

/// Totals over all configured pairs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BalanceSummary {
    /// `disabled`, `evaluated` or `partial`.
    pub(crate) status: String,
    pub(crate) pair_count: u64,
    /// Unknown when any pair's site count is unknown.
    pub(crate) manual_sites: Option<u64>,
    pub(crate) observed_manual_sites: u64,
    pub(crate) potential_imbalance_locations: u64,
    pub(crate) unknown_pairs: u64,
}

impl Table for BalanceSummary {
    const NAME: &'static str = "balance_summary";
}

/// One configured protocol pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BalancePair {
    pub(crate) pair_id: String,
    pub(crate) path: String,
    pub(crate) receiver: String,
    pub(crate) enter: Option<String>,
    pub(crate) leave: Option<String>,
    /// `evaluated` or `unknown`.
    pub(crate) status: String,
    pub(crate) manual_sites: Option<u64>,
    pub(crate) observed_manual_sites: u64,
    pub(crate) baseline_manual_sites: Option<u64>,
    pub(crate) manual_sites_increase: Option<u64>,
    /// Newline-separated.
    pub(crate) unknown_reasons: String,
}

impl Table for BalancePair {
    const NAME: &'static str = "balance_pair";
}

/// One function body analysed for a pair.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct BalanceFunction {
    pub(crate) pair_id: String,
    pub(crate) function: String,
    pub(crate) line: u64,
    /// `balanced-supported-paths`, `potential-imbalance` or `unknown`.
    pub(crate) status: String,
    pub(crate) enter_sites: u64,
    pub(crate) leave_sites: u64,
    /// Newline-separated `line:column reason`.
    pub(crate) unknown_reasons: String,
}

impl Table for BalanceFunction {
    const NAME: &'static str = "balance_function";
}

//! The balance-risk report as typed rows.
use crate::measurement::Rows;
use crate::schema::{BalanceFunction, BalancePair, BalanceSummary};
use serde_json::Value;

pub(crate) fn add(data: &Value, rows: &mut Rows) {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let count = |value: &Value| value.as_u64().unwrap_or_default();
    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let reasons = |value: &Value| {
        items(value)
            .iter()
            .map(|reason| match reason.as_str() {
                Some(reason) => reason.to_string(),
                None => format!(
                    "{}:{} {}",
                    reason["location"]["line"],
                    reason["location"]["column"],
                    text(&reason["reason"])
                ),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let summary = &data["summary"];
    rows.add(vec![BalanceSummary {
        status: text(&data["status"]),
        pair_count: count(&summary["pair_count"]),
        manual_sites: summary["manual_sites"].as_u64(),
        observed_manual_sites: count(&summary["observed_manual_sites"]),
        potential_imbalance_locations: count(&summary["potential_imbalance_locations"]),
        unknown_pairs: count(&summary["unknown_pairs"]),
    }]);
    let pairs = items(&data["pairs"]);
    rows.add(
        pairs
            .iter()
            .map(|pair| BalancePair {
                pair_id: text(&pair["id"]),
                path: text(&pair["path"]),
                receiver: text(&pair["receiver"]),
                enter: pair["enter"].as_str().map(Into::into),
                leave: pair["leave"].as_str().map(Into::into),
                status: text(&pair["status"]),
                manual_sites: pair["manual_sites"].as_u64(),
                observed_manual_sites: count(&pair["observed_manual_sites"]),
                baseline_manual_sites: pair["baseline_manual_sites"].as_u64(),
                manual_sites_increase: pair["manual_sites_increase"].as_u64(),
                unknown_reasons: reasons(&pair["unknown_reasons"]),
            })
            .collect::<Vec<_>>(),
    )
    .add(
        pairs
            .iter()
            .flat_map(|pair| {
                items(&pair["functions"])
                    .into_iter()
                    .map(|function| BalanceFunction {
                        pair_id: text(&pair["id"]),
                        function: text(&function["function"]),
                        line: count(&function["line"]),
                        status: text(&function["status"]),
                        enter_sites: function["enter_sites"].as_array().map_or(0, Vec::len) as u64,
                        leave_sites: function["leave_sites"].as_array().map_or(0, Vec::len) as u64,
                        unknown_reasons: reasons(&function["unknown_reasons"]),
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>(),
    );
}

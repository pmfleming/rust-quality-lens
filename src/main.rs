#![recursion_limit = "256"]

//! Command-line interface for Rust quality measurement and verification.

use anyhow::Result;
use clap::Parser;

mod architecture;
mod artifacts;
mod balance_risk;
mod calibration;
mod capability_evidence;
mod catalog;
mod cli;
mod command_runner;
mod commands;
mod compiler_inventory;
mod config;
mod contracts;
mod design_review;
mod external;
mod facts;
mod findings;
mod fingerprint;
#[cfg(test)]
mod labeled_evaluation;
mod lint_profiles;
mod measurement;
mod outcomes;
mod performance;
mod policy;
mod producers;
mod profiles;
#[cfg(test)]
mod refactor_behavior_tests;
mod review;
mod risk_model;
mod sarif;
mod semantic;
mod telemetry;
#[cfg(test)]
mod test_support;
mod testing_policy;
mod tool;
mod toolchain;
mod util;
mod validation;
mod wire_evidence;

use cli::Cli;

fn main() -> Result<()> {
    commands::run(Cli::parse().command)
}

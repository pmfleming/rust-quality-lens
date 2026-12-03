#![recursion_limit = "256"]

//! Command-line interface for Rust quality measurement and verification.

use anyhow::Result;
use clap::Parser;

mod adoption;
mod architecture;
mod artifacts;
mod balance_risk;
mod calibration;
mod catalog;
mod cli;
mod clock;
mod command_runner;
mod commands;
mod config;
mod contracts;
mod design_review;
mod evidence;
mod external;
mod facts;
mod findings;
mod fingerprint;
mod limits;
mod lint_profiles;
mod measurement;
mod outcomes;
mod performance;
mod policy;
mod producers;
mod profiles;
mod review;
mod risk_model;
mod runs;
mod sarif;
mod schema;
mod semantic;
mod store;
mod telemetry;
#[cfg(test)]
mod test_support;
mod testing_policy;
mod tool;
mod toolchain;
mod util;
mod validation;

use cli::{Cli, Commands};

fn main() -> Result<()> {
    let command = Cli::parse().command;
    // Reading the run history is not itself a run worth recording.
    if !matches!(command, Commands::Runs(_)) {
        runs::start(&std::env::args().nth(1).unwrap_or_default());
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| commands::run(command))) {
        Ok(result) => {
            match &result {
                Ok(()) => runs::finish(runs::Status::Succeeded, None),
                Err(error) => runs::finish(runs::Status::Failed, Some(format!("{error:#}"))),
            }
            result
        }
        Err(panic) => {
            let message = panic
                .downcast_ref::<&str>()
                .map(|message| message.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned());
            runs::finish(runs::Status::Panicked, message);
            std::panic::resume_unwind(panic)
        }
    }
}

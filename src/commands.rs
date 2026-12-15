use anyhow::Result;
use std::path::PathBuf;

use crate::cli::Commands;

mod evidence;
mod inspect;
pub(crate) mod project;

pub(crate) fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Calibrate(_)
        | Commands::Performance(_)
        | Commands::Profiles(_)
        | Commands::Outcomes(_)
        | Commands::Telemetry(_)
        | Commands::Ingest(_)
        | Commands::Validate(_) => {
            let (label, result) = evidence::run(command);
            write_report(result, label)
        }
        Commands::Catalog(_)
        | Commands::Init(_)
        | Commands::ConfigSchema
        | Commands::LintProfiles(_)
        | Commands::DesignReview(_)
        | Commands::Query(_)
        | Commands::Schema => inspect::run(command),
        Commands::Runs(args) => crate::runs::command(args.action),
        _ => project::run(command),
    }
}

pub(crate) fn print_json(value: &serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn write_report(result: Result<PathBuf>, label: &str) -> Result<()> {
    let path = result?;
    println!("Wrote {label} to {}", path.display());
    Ok(())
}

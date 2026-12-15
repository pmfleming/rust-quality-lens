use anyhow::Result;
use std::path::PathBuf;

use crate::cli::Commands;
use crate::config::LensConfig;
use crate::{calibration, external, outcomes, performance, telemetry, validation};

/// Runs an evidence command: the label of the report it writes, and where
/// it wrote it.
pub(super) fn run(command: Commands) -> (&'static str, Result<PathBuf>) {
    let load = LensConfig::load;
    match command {
        Commands::Calibrate(args) => (
            "calibration report",
            calibration::run(&args.projects, args.output_dir),
        ),
        Commands::Performance(args) => (
            "performance evidence",
            load(args.config).and_then(|config| performance::run_benchmarks(&config, args.no_run)),
        ),
        Commands::Profiles(args) => (
            "quality profiles",
            load(args.config)
                .and_then(|config| crate::profiles::run(&config, args.require_complete)),
        ),
        Commands::Outcomes(args) => (
            "repository outcomes",
            load(args.config).and_then(|config| outcomes::collect(&config, args.labels)),
        ),
        Commands::Telemetry(args) => (
            "operational evidence",
            load(args.config).and_then(|config| {
                telemetry::ingest(&config, &args.input, args.max_age_hours.max(1))
            }),
        ),
        Commands::Ingest(args) => (
            "external evidence",
            load(args.config)
                .and_then(|config| external::ingest(&config, &args.adapter, &args.input)),
        ),
        Commands::Validate(args) => (
            "outcome validation report",
            validation::run(&args.projects, args.output_dir, args.include_inferred),
        ),
        _ => unreachable!("non-evidence command routed to evidence handler"),
    }
}

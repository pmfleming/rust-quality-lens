use anyhow::Result;

use super::write_report;
use crate::cli::Commands;
use crate::config::LensConfig;
use crate::{policy, review, sarif};

mod measure;

fn enforce(args: crate::cli::EnforceArgs) -> Result<()> {
    use crate::policy::FailPolicy;
    use crate::tool::MeasureTool;
    let config = LensConfig::load(args.config)?;
    let (tool, gates) = if args.practices_only {
        (MeasureTool::Practices, vec![FailPolicy::PracticeFailure])
    } else {
        (
            MeasureTool::All,
            vec![
                FailPolicy::Partial,
                FailPolicy::TestFailure,
                FailPolicy::PracticeFailure,
                FailPolicy::ReliabilityFinding,
            ],
        )
    };
    if !args.practices_only {
        // `all` deliberately excludes expensive practice verification.
        measure::run(MeasureTool::Practices, config.clone())?;
    }
    measure::run(tool, config.clone())?;
    policy::run_check(&config, None, &gates, 600.0, 0.0)
}

pub(super) fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Measure(args) => measure::run(args.tool, LensConfig::load(args.config)?),
        Commands::Verify(args) => {
            let result = measure::run(
                crate::tool::MeasureTool::Practices,
                LensConfig::load(args.config)?,
            );
            if result.is_ok() {
                eprintln!(
                    "Evidence only: child check failures do not fail verify. Use rqlens enforce to produce and enforce evidence."
                );
            }
            result
        }
        Commands::Enforce(args) => enforce(args),
        Commands::Sarif(args) => write_report(
            sarif::write(&LensConfig::load(args.config)?, args.output),
            "SARIF report",
        ),
        Commands::Review(args) => write_report(
            review::run_review(
                LensConfig::load(args.config)?,
                args.changed_since,
                args.diff_file,
                args.baseline_review,
            ),
            "review data",
        ),
        Commands::Check(args) => policy::run_check(
            &LensConfig::load(args.config)?,
            args.baseline,
            &args.fail_on,
            args.max_total_score,
            args.max_regression,
        ),
        _ => unreachable!("non-project command routed to project handler"),
    }
}

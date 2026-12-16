use anyhow::Result;

use super::write_report;
use crate::cli::Commands;
use crate::config::LensConfig;
use crate::{policy, review, sarif};

pub(crate) mod measure;

fn enforce(args: crate::cli::EnforceArgs) -> Result<()> {
    use crate::policy::FailPolicy;
    use crate::tool::MeasureTool;
    // The gate is a heavy pass: it builds macros when the project says "heavy".
    let config = LensConfig::load(args.config)?.heavy();
    let options = measure::Options {
        reuse: !args.no_reuse,
        coverage_tests: !args.no_coverage_tests,
    };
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
                FailPolicy::Adoption,
                FailPolicy::Limits,
            ],
        )
    };
    if !args.practices_only {
        // `all` deliberately excludes expensive practice verification.
        measure::run(&[MeasureTool::Practices], config.clone(), options)?;
    }
    measure::run(&[tool], config.clone(), options)?;
    policy::run_check(&config, &gates, 600.0)
}

/// Practices (and with `slow` the slow tier), then adoption and limit
/// warnings.
/// Child check failures are evidence, not a verify failure.
fn verify(config: &LensConfig, slow: bool, reuse: bool) -> Result<()> {
    use crate::tool::MeasureTool;
    let options = measure::Options {
        reuse,
        coverage_tests: true,
    };
    let mut measured = measure::run(&[MeasureTool::Practices], config.clone(), options)?;
    if slow {
        measured = measure::run(&[MeasureTool::SlowPractices], config.clone(), options)?;
    }
    let snapshot = measured.snapshot;
    // Evidence is judged against the last measurement's snapshot; publishing
    // adoption checks the inputs still match it, so nothing read in between
    // can be stale. Read evidence in its own scope: publishing adoption opens
    // the store again.
    let (adoption, limits) = {
        let evidence = crate::evidence::Evidence::at(config, &snapshot.fingerprint)?;
        (
            crate::adoption::evaluate(config, &evidence),
            crate::limits::evaluate(config, &evidence),
        )
    };
    for warning in crate::adoption::warnings(&adoption) {
        eprintln!("{warning}");
    }
    for warning in limits.warnings() {
        eprintln!("{warning}");
    }
    crate::adoption::publish(config, &snapshot, adoption)?;
    eprintln!(
        "Evidence only: child check failures do not fail verify. Use rqlens enforce to produce and enforce evidence."
    );
    Ok(())
}

pub(super) fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Measure(args) => {
            let options = measure::Options {
                reuse: !args.no_reuse,
                coverage_tests: !args.no_coverage_tests,
            };
            let config = LensConfig::load(args.config)?;
            let config = if args.heavy { config.heavy() } else { config };
            measure::run(&args.tools, config, options).map(drop)
        }
        Commands::Verify(args) => {
            verify(&LensConfig::load(args.config)?, args.slow, !args.no_reuse)
        }
        Commands::Enforce(args) => enforce(args),
        Commands::Adoption(args) => crate::adoption::run(&LensConfig::load(args.config)?),
        Commands::Sarif(args) => write_report(
            sarif::write(&LensConfig::load(args.config)?, args.output),
            "SARIF report",
        ),
        Commands::Review(args) => write_report(
            review::run_review(
                LensConfig::load(args.config)?,
                args.changed_since,
                args.diff_file,
            ),
            "review data",
        ),
        Commands::Check(args) => policy::run_check(
            &LensConfig::load(args.config)?,
            &args.fail_on,
            args.max_total_score,
        ),
        _ => unreachable!("non-project command routed to project handler"),
    }
}

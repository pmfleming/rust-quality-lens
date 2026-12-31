use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

use crate::policy::FailPolicy;
use crate::tool::MeasureTool;

#[derive(Parser)]
#[command(name = "rqlens", version)]
#[command(about = "Reusable Rust measurement JSON producers")]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    Measure(MeasureArgs),
    Catalog(ConfigArgs),
    Init(InitArgs),
    #[command(name = "config-schema")]
    ConfigSchema,
    /// Inspect the versioned opt-in lint registry (or one profile), without running tools.
    LintProfiles(LintProfileArgs),
    /// Read-only source-linked human review schema/rubric/fingerprint/draft/inspection.
    DesignReview(DesignReviewArgs),
    /// Run a read-only SQL query against the evidence database; prints JSON rows.
    Query(QueryArgs),
    /// Print the evidence database schema (every table and column).
    Schema,
    /// Review the per-machine history of rqlens runs (never used by gates).
    Runs(RunsArgs),
    /// Which RQL capabilities apply here, which are in use, and how stale periodic checks are.
    Adoption(ConfigArgs),
    /// Produce practice evidence only; failed child checks do not fail report publication.
    Verify(VerifyArgs),
    /// Produce fresh evidence and enforce policy (unlike report-only verify). A heavy
    /// pass: with `rust.identity_build_macros = "heavy"` it builds macros to resolve identities.
    Enforce(EnforceArgs),
    Sarif(SarifArgs),
    Review(ReviewArgs),
    /// Evaluate existing evidence; without fail-on or configured rules, no gates are enabled.
    Check(CheckArgs),
    Calibrate(ProjectReportArgs),
    Performance(PerformanceArgs),
    /// Execute configured compatibility and resource profiles (opt-in, potentially expensive).
    Profiles(ProfileArgs),
    Outcomes(OutcomesArgs),
    Telemetry(TelemetryArgs),
    Ingest(IngestArgs),
    Validate(ValidationArgs),
}

#[derive(Args)]
pub(crate) struct QueryArgs {
    /// SQL to run, for example `SELECT path, score FROM module_hotspot`.
    pub(crate) sql: String,
    #[arg(long, conflicts_with = "output_dir")]
    pub(crate) config: Option<PathBuf>,
    /// Read the evidence database in this directory instead of the configured one.
    #[arg(long)]
    pub(crate) output_dir: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct RunsArgs {
    #[command(subcommand)]
    pub(crate) action: Option<RunsAction>,
}

#[derive(Subcommand)]
pub(crate) enum RunsAction {
    /// Recent runs, newest first (the default).
    List {
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Only runs of the project at this directory.
        #[arg(long)]
        project: Option<PathBuf>,
        /// Only runs of this part of the project (`[runs] panel`).
        #[arg(long, requires = "project")]
        panel: Option<String>,
    },
    /// Review the lens's performance and how its recommendations fared.
    Report {
        /// Only the project at this directory.
        #[arg(long)]
        project: Option<PathBuf>,
        /// Only this part of the project (`[runs] panel`).
        #[arg(long, requires = "project")]
        panel: Option<String>,
    },
    /// Run a read-only SQL query against the run history; prints JSON rows.
    Query { sql: String },
    /// Print where the run history is kept.
    Path,
    /// Delete phases, commands, gaps and per-file state of old runs; runs,
    /// metrics and findings stay.
    Prune {
        #[arg(long)]
        older_than_days: u32,
    },
}

#[derive(Args)]
pub(crate) struct DesignReviewArgs {
    #[arg(value_enum, default_value = "inspect")]
    pub(crate) action: crate::design_review::Action,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct LintProfileArgs {
    pub(crate) profile: Option<String>,
}

#[derive(Args)]
pub(crate) struct ConfigArgs {
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct VerifyArgs {
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Also run the slow tier (mutation, repeated runs, Miri, fuzz, sanitizers).
    #[arg(long)]
    pub(crate) slow: bool,
    /// Execute the tests even when an earlier command observed them passing
    /// on the same inputs.
    #[arg(long)]
    pub(crate) no_reuse: bool,
}

#[derive(Args)]
pub(crate) struct EnforceArgs {
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Only regenerate practices and enable the practice gate. Configured rules still apply
    /// and require their own current evidence; this is not a full-project quality pass.
    #[arg(long)]
    pub(crate) practices_only: bool,
    /// Produce every static tool again, even when its evidence is current,
    /// execute the tests even when an earlier command observed them passing
    /// on the same inputs, and rebuild coverage from a clean build.
    #[arg(long)]
    pub(crate) no_reuse: bool,
    /// Run the plain `cargo test` for correctness-run instead of taking its
    /// statuses from the instrumented coverage run.
    #[arg(long)]
    pub(crate) no_coverage_tests: bool,
}

#[derive(Args)]
pub(crate) struct MeasureArgs {
    /// One or more tools, measured from one input snapshot and published
    /// together, in the order `all` uses whatever order they are given in.
    /// `all` and `static` stand for the tools they include.
    #[arg(default_value = "all", num_args = 1..)]
    pub(crate) tools: Vec<MeasureTool>,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
    /// Produce every tool again. Without it, a static tool whose evidence
    /// is complete and was produced from the same inputs, rqlens build and
    /// evidence of other tools is reused, not measured again, and a passed
    /// test run an earlier command observed on the same inputs stands for
    /// executing the tests (shown with its original time and run); coverage
    /// keeps its previous instrumented build when it was made for the same
    /// inputs.
    #[arg(long)]
    pub(crate) no_reuse: bool,
    /// Run the plain `cargo test` for correctness-run instead of taking its
    /// per-test statuses from the instrumented coverage run of the same
    /// measurement.
    #[arg(long)]
    pub(crate) no_coverage_tests: bool,
    /// Measure as `enforce` does, a heavy pass: with
    /// `rust.identity_build_macros = "heavy"`, rust-analyzer builds the
    /// project's build scripts and procedural macros (which runs their code)
    /// to resolve identities. Without that setting it changes nothing.
    #[arg(long)]
    pub(crate) heavy: bool,
}

#[derive(Args)]
pub(crate) struct InitArgs {
    #[arg(long)]
    pub(crate) path: Option<PathBuf>,
    #[arg(long)]
    pub(crate) force: bool,
    /// Also write a GitHub Actions workflow: enforce on changes, the slow tier weekly.
    #[arg(long)]
    pub(crate) ci: bool,
}

#[derive(Args)]
pub(crate) struct SarifArgs {
    #[arg(long)]
    pub(crate) output: Option<PathBuf>,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ReviewArgs {
    #[arg(long)]
    pub(crate) changed_since: Option<String>,
    #[arg(long)]
    pub(crate) diff_file: Option<PathBuf>,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct CheckArgs {
    #[arg(long, value_enum)]
    pub(crate) fail_on: Vec<FailPolicy>,
    #[arg(long, default_value_t = 600.0)]
    pub(crate) max_total_score: f64,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ProjectReportArgs {
    #[arg(long = "project", required = true)]
    pub(crate) projects: Vec<String>,
    #[arg(long, default_value = "target/calibration")]
    pub(crate) output_dir: PathBuf,
}

#[derive(Args)]
pub(crate) struct PerformanceArgs {
    #[arg(long)]
    pub(crate) no_run: bool,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ProfileArgs {
    /// Reject skipped profiles and any incomplete measurement after writing the report.
    #[arg(long)]
    pub(crate) require_complete: bool,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct OutcomesArgs {
    #[arg(long)]
    pub(crate) labels: Option<PathBuf>,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct TelemetryArgs {
    #[arg(long)]
    pub(crate) input: PathBuf,
    #[arg(long, default_value_t = 24)]
    pub(crate) max_age_hours: u64,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct IngestArgs {
    #[arg(long)]
    pub(crate) adapter: String,
    #[arg(long)]
    pub(crate) input: PathBuf,
    #[arg(long)]
    pub(crate) config: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct ValidationArgs {
    #[arg(long = "project", required = true)]
    pub(crate) projects: Vec<String>,
    #[arg(long, default_value = "target/validation")]
    pub(crate) output_dir: PathBuf,
    #[arg(long)]
    pub(crate) include_inferred: bool,
}

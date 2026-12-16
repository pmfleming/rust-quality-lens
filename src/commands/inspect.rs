use anyhow::Result;

use super::{print_json, write_report};
use crate::cli::{Commands, QueryArgs};
use crate::config::{LensConfig, config_schema};
use catalog::print_catalog;

mod catalog;

pub(super) fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Catalog(args) => {
            let config = LensConfig::load(args.config)?;
            print_catalog(&config.project_name, &config.output_dir)
        }
        Commands::Init(args) => write_report(
            crate::adoption::starter::write_default_config(args.path, args.force, args.ci),
            "config",
        ),
        Commands::ConfigSchema => print_json(&config_schema()?),
        Commands::LintProfiles(args) => {
            print_json(&crate::lint_profiles::inspect(args.profile.as_deref())?)
        }
        Commands::DesignReview(args) => {
            print_json(&crate::design_review::inspect(args.action, args.config)?)
        }
        Commands::Query(args) => query(args),
        Commands::Schema => {
            println!("{}", crate::store::schema()?);
            Ok(())
        }
        _ => unreachable!("non-inspection command routed to inspection handler"),
    }
}

/// `rqlens query`: runs read-only SQL on the evidence store.
fn query(args: QueryArgs) -> Result<()> {
    let directory = match args.output_dir {
        Some(directory) => directory,
        None => LensConfig::load(args.config)?.output_dir,
    };
    let rows = crate::store::Store::open(&directory)?
        .query_json(&args.sql)
        .map_err(|error| {
            crate::store::hint_unknown_names(
                error,
                "`rqlens schema` lists the evidence tables and their columns",
            )
        })?;
    print_json(&serde_json::Value::Array(rows))
}

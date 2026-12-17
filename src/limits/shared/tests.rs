use super::super::measurements::Module;
use super::super::{Config, Observed, Relief, Report, find, judge};
use super::{Acceptance, State};
use crate::facts::CodeClass::{self, InlineTests, Project};
use anyhow::Result;

const UTIL: &str = "crate::util";

fn module(id: &str, class: CodeClass, (users, dependencies): (usize, usize)) -> Module {
    // The locality rule: 3 points per dependency beyond 5, 0.75 per user
    // beyond 12.
    let risk = dependencies.saturating_sub(5) as f64 * 3.0 + users.saturating_sub(12) as f64 * 0.75;
    let risk = risk.min(100.0);
    Module {
        id: id.into(),
        class,
        score: 100.0 - risk,
        users,
        dependencies,
        allowance: 5,
        shortfall: risk,
    }
}

fn judged(config: &Config, modules: &[Module]) -> Vec<(State, f64)> {
    let acceptances = super::judge(config, modules);
    let states = acceptances.iter().map(|entry| (entry.state, entry.excused));
    states.collect()
}

/// A module with no dependencies of its own beyond its allowance is
/// accepted with every point its users cost; one with more counts in full,
/// however many users it has; one at the per-module standard needs no
/// acceptance; and an id no module has is reported as such. Each prints one
/// line naming the module.
#[test]
fn each_entry_is_applied_refused_not_needed_or_names_no_module() {
    let modules = [
        module(UTIL, Project, (83, 0)),
        module("crate::config", Project, (87, 8)),
        module("crate::tool", Project, (15, 0)),
        module("crate::store", Project, (49, 5)),
    ];
    let config = Config::default().sharing(&[
        (UTIL, "Path and rounding helpers."),
        ("crate::config", "Configuration types."),
        ("crate::tool", "Tool names."),
        ("crate::utils", "A typo."),
        ("crate::store", "The evidence store."),
    ]);
    assert_eq!(
        judged(&config, &modules),
        [
            (State::Applied, 53.25),
            (State::Refused, 0.0),
            (State::NotNeeded, 0.0),
            (State::Unmeasured, 0.0),
            (State::Applied, 27.75),
        ]
    );
    let lines = super::judge(&config, &modules);
    assert_eq!(
        lines
            .iter()
            .map(Acceptance::line)
            .take(4)
            .collect::<Vec<_>>(),
        [
            "limits: locality accepts crate::util as a shared module (83 users, 53.25 points excused): Path and rounding helpers.",
            "limits: locality refuses crate::config as a shared module: it has 8 dependencies of its own where 5 are allowed, so it counts in full",
            "limits: locality does not need crate::tool as a shared module: its score 97.75 already meets the per-module standard 97, so nothing is excused and the entry can be removed",
            "limits: locality cannot accept crate::utils as a shared module: it names no measured module (renamed, removed or a typo)",
        ]
    );
    // An entry point may have 8 dependencies of its own.
    let entry_point = Module {
        allowance: 8,
        score: 94.0,
        shortfall: 6.0,
        ..module("crate::main", Project, (20, 8))
    };
    let main = Config::default().sharing(&[("crate::main", "The binary.")]);
    assert_eq!(judged(&main, &[entry_point]), [(State::Applied, 6.0)]);
}

/// "Not needed" is judged against the per-module limit of the module's own
/// class, as the project set it.
#[test]
fn not_needed_follows_the_per_module_limit_of_the_class() {
    let helpers = module("crate::helpers", InlineTests, (15, 0));
    let config = Config::default().sharing(&[("crate::helpers", "Test helpers.")]);
    assert_eq!(
        judged(&config, std::slice::from_ref(&helpers)),
        [(State::NotNeeded, 0.0)]
    );
    let stricter = Config::of(&[(InlineTests, "soft_min_module_locality_score", 99.0)]);
    let stricter = stricter.sharing(&[("crate::helpers", "Test helpers.")]);
    assert_eq!(judged(&stricter, &[helpers]), [(State::Applied, 2.25)]);
}

/// The report prints the mean the limit judged with the measured mean, after
/// the softened limits, and then one line per entry.
#[test]
fn the_report_prints_the_judged_and_the_measured_mean() -> Result<()> {
    let mean = find("min_mean_module_locality_score").ok_or(anyhow::anyhow!("no limit"))?;
    let observed = Ok((Observed::Project(Some(96.12)), None));
    let mut evaluation = judge(mean, Project, &Config::default(), observed);
    evaluation.relief = Some(Relief {
        measured: 95.85,
        judged: 96.12,
        accepted: 1,
        excused: 53.25,
    });
    let config = Config::default().sharing(&[(UTIL, "Path helpers.")]);
    let report = Report {
        shared_modules: super::judge(&config, &[module(UTIL, Project, (83, 0))]),
        ..Report::new(vec![evaluation], Vec::new(), Default::default())
    };
    assert_eq!(
        report.warnings(),
        [
            "limits: min_mean_module_locality_score (project code, strong, at least 97): project code at 96.12",
            "limits: min_mean_module_locality_score (project code) judged at 96.12 with 1 shared module accepted, 53.25 points excused; measured 95.85",
            "limits: locality accepts crate::util as a shared module (83 users, 53.25 points excused): Path helpers.",
        ]
    );
    let json = serde_json::to_value(&report)?;
    assert_eq!(json["evaluations"][0]["relief"]["measured"], 95.85);
    assert_eq!(json["shared_modules"][0]["state"], "applied");
    assert_eq!(json["shared_modules"][0]["users"], 83);
    // Without entries the report has neither key.
    let plain = Report::new(Vec::new(), Vec::new(), Default::default());
    let plain = serde_json::to_value(&plain)?;
    assert!(plain.get("shared_modules").is_none(), "{plain}");
    Ok(())
}

/// What `[[limits.shared_modules]]` rejects when the config loads.
fn rejected(text: &str) -> String {
    match toml::from_str::<Config>(text) {
        Ok(config) => config.validate().err().map(|e| e.to_string()),
        Err(error) => Some(error.to_string()),
    }
    .unwrap_or_default()
}

#[test]
fn entries_need_a_module_and_a_reason_and_name_each_module_once() -> Result<()> {
    let parsed: Config = toml::from_str(
        "[[shared_modules]]\nmodule = 'crate::util'\nreason = 'Path helpers.'\n[[shared_modules]]\nmodule = 'crate::store'\nreason = 'Evidence store.'\n",
    )?;
    parsed.validate()?;
    let modules = parsed.shared_modules().iter().map(|entry| &entry.module);
    assert_eq!(modules.collect::<Vec<_>>(), ["crate::util", "crate::store"]);
    let entry = |body: &str| rejected(&format!("[[shared_modules]]\n{body}"));
    let cases = [
        (entry("module = 'a'\n"), "missing field `reason`"),
        (entry("reason = 'r'\n"), "missing field `module`"),
        (
            entry("module = 'a'\nreason = 'r'\nlimit = 3\n"),
            "unknown field `limit`",
        ),
        (
            entry("module = 'a'\nreason = '  '\n"),
            "the reason for a must not be blank",
        ),
        (
            entry("module = ' '\nreason = 'r'\n"),
            "module must not be blank",
        ),
        (
            entry("module = 'a'\nreason = 'r'\n[[shared_modules]]\nmodule = 'a'\nreason = 's'\n"),
            "limits.shared_modules names a twice",
        ),
        (
            rejected("[shared_modules]\nmodule = 'a'\nreason = 'r'\n"),
            "limits.shared_modules",
        ),
    ];
    for (error, expected) in cases {
        assert!(error.contains(expected), "{error:?} lacks {expected:?}");
    }
    Ok(())
}

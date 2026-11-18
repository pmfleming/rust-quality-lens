use super::{Profile, architecture_graph::project};
use anyhow::{Context, Result};
use serde_json::json;

fn profile(package: &str, test: bool) -> Result<Profile> {
    let origin = json!({"generated": false, "location_kind": "authored", "location": {
        "path": format!("/{package}/src/lib.rs"), "line": 1, "column": 1, "end_line": 1, "end_column": 2
    }});
    Ok(serde_json::from_value(json!({
        "schema_version": 1, "backend": "rustc-hir", "compiler_version": super::COMPILER_VERSION,
        "package_name": package, "manifest_dir": format!("/{package}"), "source_root": format!("/{package}/src/lib.rs"),
        "crate_name": package, "target_triple": "x86_64-unknown-linux-gnu", "test": test,
        "cfg": if test { vec!["test", "unix"] } else { vec!["unix"] }, "types": [], "impls": [], "functions": [],
        "architecture": {"model_version": 1, "crate_id": format!("{package}-{test}"),
            "covered_categories": ["bodies", "imports", "traits", "types"], "limitations": [],
            "modules": [
                {"id":"root", "path":"", "parent_id":null, "origin":origin},
                {"id":"a", "path":"a", "parent_id":"root", "origin":origin},
                {"id":"b", "path":"b", "parent_id":"root", "origin":origin}],
            "declarations": [{"id":"decl-a", "module_id":"a", "kind":"fn", "origin":origin}, {"id":"decl-b", "module_id":"b", "kind":"fn", "origin":origin}],
            "references": [
                {"source_id":"decl-a", "target":{"status":"local", "declaration_id":"decl-b"}, "kind":"body", "origin":origin},
                {"source_id":"decl-a", "target":{"status":"local", "declaration_id":"decl-b"}, "kind":"type", "origin":origin}]
        }
    }))?)
}

#[test]
fn absent_architecture_and_unknown_targets_stay_partial() -> Result<()> {
    let mut missing = profile("missing", false)?;
    missing.architecture = None;
    let mut unknown = profile("unknown", false)?;
    unknown.architecture.as_mut().context("capture")?.references[0].target =
        super::architecture::Target::Unknown {
            reason: "unsupported associated target".into(),
        };
    let profiles = vec![missing, unknown];
    let graphs = project(&profiles);
    assert!(graphs.iter().all(|g| !g.missing_evidence.is_empty()));
    assert_eq!(graphs[1].unresolved_references.len(), 1);
    let inventory = super::Inventory {
        expected_contexts: profiles
            .iter()
            .map(|p| (p.manifest_dir.clone(), p.source_root.clone(), p.test))
            .collect(),
        profiles,
        ..Default::default()
    };
    assert_eq!(
        inventory.report(true)["measurement_confidence"]["complete"],
        true,
        "type inventory and architecture coverage are independent"
    );
    let report = inventory.architecture_policy(&Default::default(), true);
    assert_eq!(report["summary"]["violation_count"], 0);
    assert_eq!(report["measurement_confidence"]["partial"], true);
    super::validate_architecture_policy(&report, true)?;
    let mut forged = report;
    forged["measurement_confidence"]["complete"] = json!(true);
    forged["measurement_confidence"]["partial"] = json!(false);
    assert!(super::validate_architecture_policy(&forged, true).is_err());
    Ok(())
}

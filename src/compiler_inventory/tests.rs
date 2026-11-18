use super::{Profile, capture::validate_coverage};
use anyhow::Result;
use serde_json::json;
use std::collections::BTreeSet;

fn profile() -> Result<Profile> {
    let root = std::env::current_dir()?.join("compiler-inventory-fixture");
    let source = root.join("src/lib.rs");
    let location = json!({"path": source, "line": 2, "column": 1, "end_line": 2, "end_column": 8});
    let origin =
        json!({"generated": true, "location_kind": "invocation_anchor", "location": location});
    Ok(serde_json::from_value(json!({
        "schema_version": 1, "backend": "rustc-hir", "compiler_version": super::COMPILER_VERSION,
        "package_name": "fixture", "manifest_dir": root, "source_root": source,
        "crate_name": "fixture", "target_triple": "x86_64-unknown-linux-gnu", "test": false, "cfg": ["unix"],
        "types": [{"id":"type", "qualified_name":"fixture::Generated", "name":"Generated", "kind":"struct",
            "field_count": 1, "variant_count":0, "variant_field_count":0, "origin": origin}],
        "impls": [{"id":"impl", "owner_id":"type", "owner_display":"Generated", "owner_kind":"local_adt",
            "method_ids":["method"], "origin": origin}],
        "functions": [{"id":"method", "qualified_name":"fixture::<impl>::method", "origin": origin}],
    }))?)
}

#[test]
fn duplicate_unknown_and_contradictory_compiler_evidence_is_rejected() -> Result<()> {
    let original = profile()?;
    let mut duplicate = original.clone();
    duplicate.types.push(duplicate.types[0].clone());
    assert!(duplicate.validate().is_err());
    let mut owner = original.clone();
    owner.impls[0].owner_id = Some("not-a-local-type".into());
    assert!(owner.validate().is_err());
    let mut method = original.clone();
    method.impls[0].method_ids.push("method".into());
    assert!(method.validate().is_err());
    let mut location = original.clone();
    location.types[0].origin.location_kind = "authored".into();
    assert!(location.validate().is_err());
    let mut cfg = original.clone();
    cfg.test = true;
    assert!(cfg.validate().is_err());
    let mut version = original.clone();
    version.compiler_version = "other".into();
    assert!(version.validate().is_err());
    let expected = BTreeSet::from([(
        original.manifest_dir.clone(),
        original.source_root.clone(),
        false,
    )]);
    validate_coverage(std::slice::from_ref(&original), &expected)?;
    assert!(validate_coverage(&[], &expected).is_err());
    assert!(validate_coverage(&[original.clone(), original], &expected).is_err());
    Ok(())
}

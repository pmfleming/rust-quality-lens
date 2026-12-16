//! The JSON schema of `rqlens.toml`.
use anyhow::Result;
use serde_json::{Value, json};

pub(crate) fn config_schema() -> Result<Value> {
    Ok(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://example.local/rqlens.schema.json",
        "title": "rust-quality-lens config",
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "project_name": {"type": "string"},
            "project_root": {"type": "string", "default": "."},
            "source_roots": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Optional explicit roots. When omitted, local Cargo package roots are discovered automatically."
            },
            "fingerprint_inputs": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": [], "description": "Additional project-relative files or directories hashed by content, including non-Rust build/test assets. Missing inputs make evidence partial."},
            "output_dir": {"type": "string", "default": "target/analysis"},
            "rust": rust_schema(),
            "verification": verification_schema()?,
            "testing_policy": crate::testing_policy::config_schema(),
            "design_review": crate::design_review::config_schema(),
            "balance_risk": crate::balance_risk::config_schema(),
            "adoption": crate::adoption::config_schema(),
            "runs": crate::runs::config_schema(),
            "limits": crate::limits::config_schema(),
            "profiles": crate::config::profiles::schema(),
            "history": {
                "type": "object", "additionalProperties": false,
                "properties": {
                    "window_days": {"type": "integer", "minimum": 1, "maximum": 36500, "default": 90},
                    "max_commit_files": {"type": "integer", "minimum": 1, "default": 50},
                    "exclude_paths": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": [], "description": "Project-relative file/directory prefixes; no globs. Excluded from maintenance history."}
                }
            },
            "architecture": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rules": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["id", "from"],
                            "properties": {
                                "id": {"type": "string", "minLength": 1},
                                "from": {"type": "array", "minItems": 1, "items": {"type": "string", "minLength": 1}},
                                "allow": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": []},
                                "deny": {"type": "array", "items": {"type": "string", "minLength": 1}, "default": []},
                                "level": {"type": "string", "enum": ["off", "advisory", "warning", "error"], "default": "error"}
                            },
                            "anyOf": [{"required": ["allow"]}, {"required": ["deny"]}]
                        },
                        "default": []
                    }
                }
            },
            "policy": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "rules": {
                        "type": "object",
                        "additionalProperties": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "level": {"type": "string", "enum": ["off", "advisory", "warning", "error"], "default": "error"},
                                "max": {"type": "integer", "minimum": 0, "default": 0},
                                "exclude_paths": {"type": "array", "items": {"type": "string"}, "default": []},
                                "exclude_packages": {"type": "array", "items": {"type": "string"}, "default": []}
                            }
                        },
                        "default": {}
                    },
                    "waivers": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["rule_id", "reason", "owner", "expires"],
                            "properties": {
                                "rule_id": {"type": "string"},
                                "path": {"type": "string"},
                                "reason": {"type": "string"},
                                "owner": {"type": "string"},
                                "expires": {"type": "string", "format": "date"}
                            }
                        },
                        "default": []
                    }
                }
            }
        }
    }))
}

pub(super) fn rust_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "helper_manifest": {"type": "string"},
            "identity_resolution": {"type": "string", "enum": ["auto", "required", "disabled"], "default": "auto"},
            "rust_analyzer": {"type": "string", "default": "rust-analyzer"},
            "identity_timeout_seconds": {"type": "integer", "minimum": 1, "default": 60},
            "identity_offline": {"type": "boolean", "default": true},
            "identity_build_macros": {"anyOf": [{"type": "boolean"}, {"const": "heavy"}], "default": false,
                "description": "Trusted projects only: let rust-analyzer execute the project's build scripts and procedural macros to resolve identities: false never, true in every pass, \"heavy\" only in heavy passes (rqlens enforce and measure --heavy). Without them, an unresolved method call or field access is published but does not make evidence partial; with them it is a gap."},
            "type_inventory": {"type": "string", "enum": ["syntax", "rustdoc"], "default": "syntax", "description": "Type-health inventory: authored syntax, or rustdoc JSON after macro expansion (library targets; needs unstable rustdoc support from the caller)."}
        }
    })
}

pub(super) fn verification_schema() -> Result<Value> {
    Ok(json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "lint_profile": crate::lint_profiles::selection_schema()?,
            "timeout_seconds": {"type": "integer", "minimum": 1, "default": 600},
            "workspace": {"type": "boolean", "default": true},
            "all_targets": {"type": "boolean", "default": true},
            "include_ignored": {"type": "boolean", "default": false, "description": "Opt in to ignored libtest fixtures for executed tests, correctness, coverage and repeated runs (not doctests or test discovery). Required fixture dependencies must be available."},
            "all_features": {"type": "boolean", "default": false},
            "locked": {"type": "boolean", "default": false, "description": "Pass --locked to Cargo verification and coverage commands."},
            "no_default_features": {"type": "boolean", "default": false},
            "features": {"type": "array", "items": {"type": "string"}, "default": []},
            "exclude": {"type": "array", "items": {"type": "string"}, "default": []},
            "audit": {"type": "boolean", "default": false},
            "deny": {"type": "boolean", "default": false},
            "geiger": {"type": "boolean", "default": false},
            "unused_dependencies": {"type": "boolean", "default": false},
            "unused_dependency_backend": {"type": "string", "enum": ["cargo-shear", "cargo-udeps", "cargo-machete"], "default": "cargo-shear"},
            "semver": {"type": "boolean", "default": false},
            "semver_baseline_rev": {"type": "string"},
            "public_api": {"type": "boolean", "default": false},
            "public_api_backend": {"type": "string", "enum": ["cargo-public-api", "rustdoc-json-v1"]},
            "public_api_target": {"type": "string"},
            "feature_matrix": {"type": "boolean", "default": false},
            "mutation": {"type": "boolean", "default": false},
            "flaky_test_runs": {"type": "integer", "minimum": 1, "default": 1},
            "fuzz_targets": {"type": "array", "items": {"type": "string"}, "default": []},
            "fuzz_seconds": {"type": "integer", "minimum": 1, "default": 30},
            "sanitizers": {"type": "array", "items": {"type": "string", "enum": ["address", "leak", "memory", "thread"]}, "default": []},
            "miri": {"type": "boolean", "default": false}
        }
    }))
}

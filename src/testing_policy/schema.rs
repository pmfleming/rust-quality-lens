use serde_json::{Value, json};

pub(crate) fn config_schema() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["manifest"],
        "x-manifest-schema": manifest_schema(),
        "x-fault-evidence-schema": fault_schema(),
        "properties": {
            "manifest": {"type": "string", "minLength": 1, "description": "Project-relative version-1 testing policy TOML; automatically fingerprinted."},
            "evidence_inputs": {"type": "array", "items": text(), "default": [], "description": "Project-relative requirement/support documents and non-Rust fixtures to fingerprint. Missing inputs make evidence partial."},
            "fault_evidence": {"type": "string", "minLength": 1, "description": "Opt-in project-relative JSON report of isolated targeted failures. Imported observations, not independently executed commands."}
        }
    })
}

fn fault_schema() -> Value {
    let run = json!({"type": "object", "additionalProperties": false, "required": ["command", "status", "output"],
        "properties": {"command": {"type": "array", "minItems": 1, "items": text()},
            "status": {"enum": ["passed", "assertion_failed", "compile_failed", "timed_out", "not_run", "inconclusive"]},
            "output": text()}
    });
    json!({"type": "object", "additionalProperties": false,
        "required": ["version", "input_fingerprint", "producer", "producer_version", "records"],
        "properties": {
            "version": {"const": 1}, "input_fingerprint": {"type": "object"},
            "producer": text(), "producer_version": text(),
            "records": {"type": "array", "items": {"type": "object", "additionalProperties": false,
                "required": ["id", "behavior", "owner", "fault", "fault_path", "expected_failure", "baseline", "injected", "restored"],
                "properties": {
                    "id": text(), "behavior": text(), "owner": selector_schema(),
                    "fault": text(), "fault_path": text(),
                    "expected_failure": text(), "baseline": run, "injected": run, "restored": run
                }
            }}
        }
    })
}

/// A non-empty string.
fn text() -> Value {
    json!({"type": "string", "minLength": 1})
}

fn strings() -> Value {
    json!({"type": "array", "items": {"type": "string"}})
}

fn selector_schema() -> Value {
    json!({"type": "object", "additionalProperties": false,
        "required": ["package", "target", "path", "name"],
        "properties": {"package": text(), "target": text(), "path": text(), "name": text()}
    })
}

fn manifest_schema() -> Value {
    json!({"type": "object", "additionalProperties": false, "required": ["version", "behaviors"],
        "properties": {"version": {"const": 1}, "behaviors": {"type": "array", "items": behavior_schema()},
            "dispositions": {"type": "array", "items": disposition_schema()}}
    })
}

fn disposition_schema() -> Value {
    json!({"type": "object", "additionalProperties": false,
        "required": ["id", "behavior", "action", "tests", "reason", "reviewer", "review_revision", "preserved_risks", "estimated_effort_hours"],
        "properties": {
            "id": text(), "behavior": text(),
            "action": {"enum": ["consolidate", "low_value", "reduce_matrix", "retire_compatibility"]},
            "tests": {"type": "array", "minItems": 1, "items": selector_schema()},
            "reason": text(), "reviewer": text(),
            "review_revision": text(), "preserved_risks": strings(),
            "estimated_effort_hours": {"type": "number", "exclusiveMinimum": 0},
            "support_decision": {"type": ["object", "null"], "additionalProperties": false,
                "required": ["withdrawn", "document", "effective", "approved_by"],
                "properties": {"withdrawn": {"type": "boolean"}, "document": text(),
                    "effective": text(), "approved_by": text()}
            }
        }
    })
}

fn behavior_schema() -> Value {
    json!({"type": "object", "additionalProperties": false,
        "required": ["id", "description", "risks", "requirement", "scope", "expectations", "real_boundaries", "reviewer", "review_revision", "owner"],
        "properties": {
            "id": text(), "description": text(),
            "risks": strings(), "requirement": text(),
            "scope": text(), "expectations": strings(),
            "real_boundaries": strings(), "substituted_boundaries": strings(),
            "reviewer": text(), "review_revision": text(),
            "required": {"type": "boolean", "default": false},
            "owner": {"type": "object", "additionalProperties": false,
                "required": ["role", "rationale", "tests"], "properties": {
                    "role": {"enum": ["end_to_end", "integration", "contract", "local"]},
                    "rationale": text(),
                    "tests": {"type": "array", "items": selector_schema()}
                }
            },
            "supporting": {"type": "array", "items": {
                "type": "object", "additionalProperties": false, "required": ["test", "distinct_risk"],
                "properties": {"test": selector_schema(), "distinct_risk": {"type": "string"}}
            }}
        }
    })
}

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::LensConfig;
use crate::facts::RunContext;
use crate::measurement::{MODEL_ID, MODEL_VERSION};
use crate::tool::MeasureTool;

mod evidence;
pub(crate) use evidence::{
    ArtifactHeader, BenchmarkRecord, CoveragePayload, InputState, InputStatus,
    MeasurementConfidence, benchmark_index, benchmark_records,
};
mod current;
pub(crate) use current::{ArtifactReadError, read_current, validated_current};
mod baseline;
pub(crate) use baseline::{coverage_percent, read_baseline, validate_comparison_evidence};
mod validation;
pub(crate) use validation::{validate_artifact, validate_diagnostics};
pub(crate) mod schema;
use schema::property_groups;

pub(crate) fn artifact_document(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    mut payload: Value,
) -> anyhow::Result<Value> {
    crate::findings::normalize(config, &mut payload);
    let mut confidence: MeasurementConfidence = serde_json::from_value(
        payload
            .get("measurement_confidence")
            .cloned()
            .unwrap_or_else(|| match tool {
                MeasureTool::TypeHealth => context.type_confidence(),
                MeasureTool::ApiHealth => context.documentation_confidence(false),
                MeasureTool::Reliability => context.documentation_confidence(true),
                _ => context.source_confidence(),
            }),
    )?;
    if tool.requires_semantic_identity() && !config.compiler_architecture_for(tool) {
        context
            .identity_resolution
            .apply_confidence(&mut confidence);
    }
    let input_fingerprint = &context.snapshot.fingerprint;
    if input_fingerprint["complete"] != true {
        confidence.mark_partial("quality input fingerprint is incomplete");
    }
    let capability = crate::capability_evidence::CapabilityEvidence::inputs(
        &tool.name(),
        confidence.is_complete(),
    );
    anyhow::ensure!(capability.validate(), "invalid capability evidence");
    let mut document = json!({
        "schema_version": 3,
        "capabilities": [capability],
        "generated_from": "rqlens",
        "generated_at": chrono::Utc::now().to_rfc3339(),
        "generator_version": env!("CARGO_PKG_VERSION"),
        "toolchain": crate::toolchain::as_json(&context.snapshot.toolchain),
        "input_fingerprint": input_fingerprint,
        "tool": tool.name(),
        "risk_model_id": MODEL_ID,
        "risk_model_version": MODEL_VERSION,
        "measurement_confidence": confidence,
        "summary": artifact_summary(tool, context, &payload),
    });
    attach_payload(tool, config, context, &mut document, payload);
    validate_artifact(tool.output_file(), &document)?;
    Ok(document)
}

fn attach_payload(
    tool: &MeasureTool,
    config: &LensConfig,
    context: &RunContext,
    document: &mut Value,
    payload: Value,
) {
    if matches!(tool, MeasureTool::ApiHealth) {
        document["api_policy_coverage"] =
            crate::producers::api_health::policy_coverage(config, context);
    }
    if let Some(object) = document.as_object_mut() {
        object.insert(
            if payload.is_array() {
                "records"
            } else {
                "data"
            }
            .to_string(),
            payload,
        );
    }
}

fn artifact_summary(tool: &MeasureTool, context: &RunContext, payload: &Value) -> Value {
    if let Some(records) = payload.as_array() {
        if matches!(tool, MeasureTool::Clones) {
            return clone_summary(records, context);
        }
        json!({"record_count": records.len()})
    } else {
        payload
            .get("summary")
            .or_else(|| payload.get("meta").and_then(|meta| meta.get("summary")))
            .cloned()
            .unwrap_or_else(|| json!({}))
    }
}

fn clone_summary(records: &[Value], context: &RunContext) -> Value {
    let mut duplicate_lines = std::collections::BTreeSet::new();
    for instance in records
        .iter()
        .filter(|record| record["engine"] == "token")
        .flat_map(|record| record["instances"].as_array().into_iter().flatten())
    {
        let (Some(path), Some(start), Some(end)) = (
            instance["file_path"].as_str(),
            instance["start_line"].as_u64(),
            instance["end_line"].as_u64(),
        ) else {
            continue;
        };
        // Clone spans include whitespace; the denominator counts nonblank lines.
        for (offset, text) in instance["snippet"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .enumerate()
        {
            let line = start + offset as u64;
            if line <= end && !text.trim().is_empty() {
                duplicate_lines.insert((path, line));
            }
        }
    }
    let source_lines = context
        .source_facts
        .iter()
        .map(|fact| fact.source.source_nonblank_line_count)
        .sum::<usize>();
    let duplication_percent = if source_lines == 0 {
        0.0
    } else {
        crate::util::round2(duplicate_lines.len() as f64 / source_lines as f64 * 100.0)
    };
    json!({
        "record_count": records.len(),
        "token_record_count": records.iter().filter(|record| record["engine"] == "token").count(),
        "ast_record_count": records.iter().filter(|record| record["engine"] == "ast").count(),
        "duplicated_line_count": duplicate_lines.len(),
        "source_nonblank_line_count": source_lines,
        "duplication_percent": duplication_percent,
        "duplication_model_version": 2,
    })
}

#[derive(Debug, Serialize)]
pub(crate) struct ReviewOutput {
    pub(crate) version: u64,
    pub(crate) finding_snapshot: Value,
    pub(crate) baseline_comparison: Value,
    pub(crate) generated_from: &'static str,
    pub(crate) input_fingerprint: Value,
    pub(crate) scope: ReviewScope,
    pub(crate) change_evidence: Value,
    pub(crate) measurements: Vec<ReviewMeasurement>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReviewScope {
    pub(crate) changed_since: Option<String>,
    pub(crate) diff_file: Option<String>,
    pub(crate) changed_files: Vec<String>,
    pub(crate) changed_lines: Value,
    pub(crate) measured_rust_files: Vec<String>,
    pub(crate) entrypoints: Vec<ReviewEntrypoint>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReviewEntrypoint {
    pub(crate) path: String,
    pub(crate) module_key: String,
    pub(crate) target_kind: String,
    pub(crate) entrypoint_kind: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ReviewMeasurement {
    pub(crate) tool: String,
    pub(crate) output_file: String,
    pub(crate) payload: Value,
}

pub(crate) fn artifact_schemas(tool: &MeasureTool) -> Value {
    match tool {
        MeasureTool::All => {
            let mut schemas = MeasureTool::schema_tools()
                .into_iter()
                .map(|tool| {
                    (
                        tool.output_file().to_string(),
                        artifact_schema_for_tool(&tool),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            schemas.insert("quality_profiles.json".into(), crate::profiles::schema());
            json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "title": "rust-quality-lens artifact schemas",
                "type": "object",
                "properties": schemas,
            })
        }
        _ => artifact_schema_for_tool(tool),
    }
}

fn halstead_schema() -> Value {
    json!({
        "type": ["object", "null"],
        "required": ["distinct_operators", "total_operators", "distinct_operands", "total_operands", "vocabulary", "length", "volume", "difficulty", "effort"],
        "properties": property_groups(json!({"volume": {"type": "number", "minimum": 0}}), &[
            ("distinct_operators total_operators distinct_operands total_operands vocabulary length", json!({"type": "integer", "minimum": 0})),
            ("difficulty effort", json!({"type": ["number", "null"], "minimum": 0})),
        ])
    })
}

fn artifact_schema_for_tool(tool: &MeasureTool) -> Value {
    let payload = match tool {
        MeasureTool::Hotspots => hotspot_schema(),
        tool => other_payload_schema(tool),
    };
    let mut schema = envelope_schema(tool, payload);
    if matches!(tool, MeasureTool::ApiHealth) {
        schema["properties"]["api_policy_coverage"] = json!({"type": "object", "required": ["model_version", "contract_digest", "documentation_model_version", "rule_id", "counting_unit", "inventory_complete", "source_file_count", "source_files", "files"],
            "properties": {"model_version": {"const": 1}, "contract_digest": {"type": "string"}, "documentation_model_version": {"const": 2}, "rule_id": {"const": crate::findings::api::DOCS_RULE},
                "counting_unit": {"const": crate::findings::api::DOCS_UNIT}, "inventory_complete": {"type": "boolean"}, "source_file_count": {"type": "integer"}, "source_files": {"type": "array", "items": {"type": "string"}},
                "files": {"type": "array", "items": {"type": "object", "required": ["path", "status", "counting_unit"], "properties": {"status": {"enum": ["complete", "incomplete", "out-of-scope"]}}}}}});
    }
    schema
}

fn hotspot_schema() -> Value {
    array_schema(
        "hotspots.json",
        "name kind module_key score quality_score score_components measurement_confidence",
        property_groups(
            json!({
                "kind": {"type": "string", "enum": ["module", "function"]},
                "risk_level": {"type": "string", "enum": ["normal", "watch", "high", "extreme", "unknown"]},
                "cyclomatic_complexity": {"type": "integer", "minimum": 1},
                "complexity_metric_model_id": {"type": "string", "const": "rqlens.rust_standard_complexity"},
                "complexity_metric_model_version": {"type": "integer", "const": 2},
                "halstead_metric_model_id": {"type": "string", "const": "rqlens.rust_halstead"},
                "halstead_metric_model_version": {"type": "integer", "const": 1},
                "halstead_scope": {"type": "string", "enum": ["file", "function_signature_and_body"]},
                "halstead_status": {"type": "string", "enum": ["measured", "unavailable"]},
                "halstead": halstead_schema(),
                "syntax_backend": {"type": "string", "enum": ["tree-sitter-rust", "text"]},
                "evidence_status": {"type": "string", "enum": ["partial"]},
                "score_components": {"type": "array", "items": {"type": "object"}},
                "measurement_confidence": measurement_confidence_schema(),
            }),
            &[
                (
                    "name module_key module_id package_name target_name identity_backend parse_status",
                    json!({"type": "string"}),
                ),
                ("score quality_score", json!({"type": ["number", "null"]})),
                (
                    "cognitive_complexity syntax_error_count",
                    json!({"type": "integer", "minimum": 0}),
                ),
                (
                    "cyclomatic_complexity_sum cyclomatic_complexity_max cognitive_complexity_sum cognitive_complexity_max",
                    json!({"type": ["integer", "null"], "minimum": 0}),
                ),
                (
                    "cyclomatic_complexity_average cognitive_complexity_average halstead_effort",
                    json!({"type": ["number", "null"], "minimum": 0}),
                ),
            ],
        ),
    )
}

fn other_payload_schema(tool: &MeasureTool) -> Value {
    match tool {
        MeasureTool::Clones => array_schema(
            "clones.json",
            "engine hash score instances measurement_confidence",
            json!({
                "engine": {"type": "string", "enum": ["token", "ast", "module-responsibility", "test-ast"]},
                "hash": {"type": "string"},
                "score": {"type": "number"},
                "instances": {
                    "type": "array",
                    "items": {"type": "object"}
                },
                "measurement_confidence": measurement_confidence_schema(),
            }),
        ),
        MeasureTool::EscapeHatches => array_schema(
            "rust_escape_hatches.json",
            "module_key path escape_hatch_score total_count measurement_confidence",
            json!({
                "module_key": {"type": "string"},
                "path": {"type": "string"},
                "escape_hatch_score": {"type": "number"},
                "total_count": {"type": "integer"},
                "counts": {"type": "object"},
                "measurement_confidence": measurement_confidence_schema(),
            }),
        ),
        MeasureTool::Reliability => array_schema(
            "reliability_findings.json",
            "rule_id category severity path line message",
            property_groups(
                json!({
                    "category": {"type": "string", "const": "static-finding"},
                    "severity": {"type": "string", "enum": ["error", "warning", "advisory"]},
                    "line": {"type": "integer"},
                    "scope": {"type": "string", "enum": ["production", "test"]},
                    "measurement_confidence": measurement_confidence_schema(),
                }),
                &[(
                    "rule_id kind path module_key module_id message source",
                    json!({"type": "string"}),
                )],
            ),
        ),
        MeasureTool::BalanceRisk => {
            let mut schema = summary_arrays_schema(tool, &["pairs", "findings", "limitations"]);
            schema["required"] = json!([
                "summary",
                "pairs",
                "findings",
                "limitations",
                "model_version",
                "status",
                "scope",
                "measurement_confidence"
            ]);
            schema["properties"]["model_version"] = json!({"const":1});
            schema["properties"]["status"] = json!({"enum":["disabled", "evaluated", "partial"]});
            schema["properties"]["scope"] = json!({"type":"string"});
            schema["properties"]["limitations"] =
                json!({"type":"array", "items":{"type":"string"}});
            schema
        }
        MeasureTool::ArchitectureRules => {
            let mut schema = summary_arrays_schema(tool, &["violations"]);
            schema["properties"]["backend"] = json!({"enum": ["syntax", "rustc-hir"]});
            schema["properties"]["architecture_model_version"] = json!({"const": 1});
            schema["properties"]["compiler_inventory"] = json!({"type": "object", "required": ["profiles", "expected_contexts", "architecture_graphs", "capture_failures", "measurement_confidence"],
                "properties": {"profiles": crate::compiler_inventory::profiles_schema()}});
            schema["properties"]["rules"] = json!({"type": "object"});
            schema["allOf"] = json!([{"if": {"required": ["backend"], "properties": {"backend": {"const": "rustc-hir"}}},
                "then": {"required": ["compiler_inventory", "rules", "architecture_model_version"]}}]);
            schema
        }
        MeasureTool::TestQuality => {
            let mut schema = summary_arrays_schema(tool, &["tests", "findings"]);
            schema["properties"]["testing_policy"] = crate::testing_policy::report_schema();
            schema
        }
        MeasureTool::ApiHealth => array_schema(
            "api_health.json",
            "module_key path public_item_count documented_public_item_count documentation_percent",
            property_groups(
                json!({
                    "visibility_scope": {"type": "string", "const": "syntactic_pub_excluding_doc_hidden"},
                    "documentation_model_version": {"type": "integer", "const": 2},
                    "is_crate_root": {"type": ["boolean", "null"]},
                    "documentation_evaluation": {"type": "object"},
                    "findings": {"type": "array", "items": {"type": "object", "required": ["rule_id", "counting_unit", "message", "path"], "properties": {"rule_id": {"const": crate::findings::api::DOCS_RULE}, "counting_unit": {"const": crate::findings::api::DOCS_UNIT}}}},
                    "documentation_percent": {"type": ["number", "null"]},
                    "observed_public_item_count": {"type": ["integer", "null"], "minimum": 0},
                    "observed_documented_public_item_count": {"type": ["integer", "null"], "minimum": 0},
                    "documentation_limitations": {"type": "array", "items": {"type": "string"}},
                    "crate_level_documentation": {"type": ["boolean", "null"]},
                    "signals": {"type": "array", "items": {"type": "string"}},
                    "measurement_confidence": measurement_confidence_schema(),
                }),
                &[
                    ("module_key module_id path", json!({"type": "string"})),
                    (
                        "public_item_count documented_public_item_count missing_documentation_count",
                        json!({"type": ["integer", "null"]}),
                    ),
                ],
            ),
        ),
        MeasureTool::CompilerInventory => object_schema(
            "compiler_inventory.json",
            "summary backend inventory_model_version profiles expected_contexts requested_scope measurement_confidence",
            json!({
                "summary": {"type": "object"},
                "backend": {"const": "rustc-hir"},
                "inventory_model_version": {"const": 1},
                "profiles": crate::compiler_inventory::profiles_schema(),
                "expected_contexts": {"type": "array", "uniqueItems": true, "items": {
                    "type": "array", "minItems": 3, "maxItems": 3,
                    "prefixItems": [{"type": "string"}, {"type": "string"}, {"type": "boolean"}]
                }},
                "requested_scope": {"type": "object"},
                "measurement_confidence": measurement_confidence_schema(),
            }),
        ),
        MeasureTool::SourceExpansion => source_expansion_schema(),
        MeasureTool::SemanticApi => {
            let mut schema = summary_arrays_schema(tool, &["items"]);
            schema["properties"]["command"] = json!({"type": "object"});
            schema["properties"]["backend"] =
                json!({"enum":["rustdoc-json-v1","cargo-public-api"]});
            schema["properties"]["model_version"] = json!({"const":1});
            schema["properties"]["supported_format_version"] = json!({"const":57});
            for field in ["contexts", "exports", "failures", "limitations"] {
                schema["properties"][field] = json!({"type":"array"});
            }
            for field in [
                "toolchain",
                "execution_context",
                "scope",
                "experimental_provenance",
                "metadata_command",
            ] {
                schema["properties"][field] = json!({"type":"object"});
            }
            schema["allOf"] = json!([{"if":{"properties":{"backend":{"const":"rustdoc-json-v1"}},"required":["backend"]},"then":{"required":["model_version","supported_format_version","contexts","exports","execution_context","scope","experimental_provenance"]}}]);
            schema
        }
        MeasureTool::TypeHealth => type_health_schema(),
        MeasureTool::Correctness | MeasureTool::CorrectnessRun => object_schema(
            "correctness_review.json",
            "version generated_from summary tests",
            property_groups(
                json!({
                    "version": {"type": "integer"},
                    "generated_from": {"type": "string"},
                    "summary": {"type": "object"},
                    "measurement_confidence": measurement_confidence_schema(),
                }),
                &[(
                    "layers tests",
                    json!({"type": "array", "items": {"type": "object"}}),
                )],
            ),
        ),
        MeasureTool::Locality | MeasureTool::Leverage => topology_schema(tool),
        MeasureTool::ModuleCohesion => cohesion_schema(tool),
        MeasureTool::Map => object_schema(
            "map.json",
            "meta graph modules measurement_confidence",
            json!({
                "meta": {"type": "object"},
                "graph": {
                    "type": "object",
                    "required": ["nodes", "edges"],
                    "properties": property_groups(json!({}), &[("nodes edges", json!({"type": "array", "items": {"type": "object"}}))])
                },
                "modules": {"type": "array", "items": {"type": "object", "required": ["module_id", "module_key"],
                    "properties": property_groups(json!({}), &[("module_id module_key", json!({"type": "string"}))])}},
                "measurement_confidence": measurement_confidence_schema(),
            }),
        ),
        MeasureTool::Coverage => summary_arrays_schema(tool, &["files"]),
        MeasureTool::FunctionRisk => object_schema(
            "function_risk.json",
            "summary formula functions measurement_confidence",
            json!({
                "summary": {"type": "object"},
                "formula": {"type": "string"},
                "functions": {"type": "array", "items": {"type": "object"}},
                "measurement_confidence": measurement_confidence_schema(),
            }),
        ),
        MeasureTool::Practices => practices_schema(),
        MeasureTool::Hotspots | MeasureTool::All => unreachable!(),
    }
}

fn source_expansion_schema() -> Value {
    object_schema(
        "source_expansion.json",
        "summary backend scope expansions measurement_confidence",
        json!({
            "summary": {"type": "object"},
            "backend": {"const": "rust-analyzer/expandMacro"},
            "scope": {"type": "string"},
            "expansions": {"type": "array", "items": {
                "type": "object", "required": ["generated_syntax"],
                "properties": {"generated_syntax": {
                    "type": ["object", "null"], "additionalProperties": false,
                    "required": ["parsed", "reason", "declarations"],
                    "properties": {
                        "parsed": {"type": "boolean"}, "reason": {"type": ["string", "null"]},
                        "declarations": {"type": "array", "items": {
                            "type": "object", "additionalProperties": false,
                            "required": ["kind", "name", "start_byte", "end_byte", "observed_field_count"],
                            "properties": {
                                "kind": {"enum": ["struct", "enum", "function", "impl-method", "trait-method"]},
                                "name": {"type": "string", "minLength": 1},
                                "start_byte": {"type": "integer", "minimum": 0},
                                "end_byte": {"type": "integer", "minimum": 0},
                                "observed_field_count": {"type": ["integer", "null"], "minimum": 0}
                            }
                        }}
                    }
                }}
            }},
            "measurement_confidence": measurement_confidence_schema(),
        }),
    )
}

fn cohesion_schema(tool: &MeasureTool) -> Value {
    let mut schema = summary_arrays_schema(tool, &["records"]);
    schema["properties"]["entropy_model_version"] = json!({"const": 2});
    schema["properties"]["entropy_scope"] = json!({"type": "string"});
    schema["properties"]["history_error"] = json!({"type": ["string", "null"]});
    schema["properties"]["structural"] = json!({"type": "object", "required": ["model_version", "scope", "records", "measurement_confidence"],
                "properties": {"model_version": {"const": 1}, "scope": {"type": "string"},
                    "records": {"type": "array", "items": {"type": "object", "required": ["qualified_type_name", "receiver_method_count", "methods", "measurement_confidence"],
                        "properties": {"field_sharing_percent": {"type": ["number", "null"], "minimum": 0, "maximum": 100},
                            "connected_pair_percent": {"type": ["number", "null"], "minimum": 0, "maximum": 100},
                            "component_count": {"type": ["integer", "null"], "minimum": 1},
                            "measurement_confidence": measurement_confidence_schema()}}},
                    "measurement_confidence": measurement_confidence_schema()}});
    schema["properties"]["maintenance"] = json!({"type": "object", "required": ["model_version", "recent", "previous", "measurement_confidence"],
                "properties": {"model_version": {"const": 1}, "recent": {"type": ["object", "null"]}, "previous": {"type": ["object", "null"]},
                    "measurement_confidence": measurement_confidence_schema()}});
    schema
}

fn practices_schema() -> Value {
    object_schema(
        "rust_practices.json",
        "version profile summary checks measurement_confidence",
        json!({
            "version": {"type": "integer"},
            "profile": {"type": "string"},
            "lint_profile": {"type": ["object", "null"], "description": "Selected lint profile identity, not a conformance verdict; execution metadata belongs to rust.official.clippy-profile."},
            "summary": {"type": "object"},
            "checks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["rule_id", "category", "severity", "status", "source"],
                    "properties": {
                        "rule_id": {"type": "string"},
                        "category": {"type": "string", "enum": ["verified-gate", "static-finding", "heuristic-signal"]},
                        "severity": {"type": "string", "enum": ["error", "warning", "advisory"]},
                        "status": {"type": "string", "enum": ["passed", "failed", "unavailable", "timed-out", "skipped"]},
                        "source": {"type": "string"},
                        "evidence": {"type": "object"},
                        "lint_profile": crate::lint_profiles::evidence_schema(),
                        "api_rule_capabilities": {"type": "object", "required": ["model_version", "contract_digest", "rules"], "properties": {"model_version": {"const": 1}, "contract_digest": {"type": "string"}, "rules": {"type": "object"}}}
                    },
                    "additionalProperties": true
                }
            },
            "measurement_confidence": measurement_confidence_schema(),
        }),
    )
}

fn type_health_schema() -> Value {
    array_schema(
        "type_health.json",
        "type_name qualified_name module_key structural_risk structural_score method_count impl_block_count impl_file_count observed_method_count observed_impl_block_count observed_impl_file_count measurement_confidence",
        property_groups(
            json!({
                "structural_score_status": {"const": "not_calibrated_for_compiler_inventory"},
                "compiler_context": crate::compiler_inventory::context_schema(),
                "origin": crate::compiler_inventory::origin_schema(),
                "inventory_model_version": {"const": 1},
                "measurement_confidence": measurement_confidence_schema(),
                "signals": {"type": "array", "items": {"type": "string"}},
            }),
            &[
                (
                    "type_name qualified_name module_key definition_id compiler_context_id",
                    json!({"type": "string"}),
                ),
                (
                    "method_count impl_block_count impl_file_count",
                    json!({"type": ["integer", "null"], "minimum": 0}),
                ),
                (
                    "observed_method_count observed_impl_block_count observed_impl_file_count",
                    json!({"type": "integer", "minimum": 0}),
                ),
                (
                    "structural_risk structural_score",
                    json!({"type": ["number", "null"]}),
                ),
            ],
        ),
    )
}

fn envelope_schema(tool: &MeasureTool, payload: Value) -> Value {
    let array_payload = payload["type"] == "array";
    let payload_key = if array_payload { "records" } else { "data" };
    let tool_schema = if matches!(tool, MeasureTool::Correctness | MeasureTool::CorrectnessRun) {
        json!({"type": "string", "enum": ["correctness", "correctness-run"]})
    } else {
        json!({"type": "string", "const": tool.name()})
    };
    let mut properties = property_groups(
        json!({
            "schema_version": {"type": "integer", "const": 3},
            "generated_at": {"type": "string", "format": "date-time"},
            "toolchain": {
                "type": "object",
                "required": ["rustc_version", "rustc_release", "cargo_version", "host", "llvm_version", "declared_rust_version", "pinned_channel"],
                "properties": property_groups(json!({}), &[(
                    "rustc_version rustc_release cargo_version host llvm_version declared_rust_version pinned_channel",
                    json!({"type": ["string", "null"]}),
                )]),
                "additionalProperties": false
            },
            "input_fingerprint": {
                "type": "object",
                "required": ["algorithm", "digest", "file_count", "complete"],
                "properties": {
                    "algorithm": {"type": "string"},
                    "digest": {"type": "string"},
                    "file_count": {"type": "integer"},
                    "complete": {"type": "boolean"},
                    "read_errors": {"type": "array", "items": {"type": "string"}}
                }
            },
            "tool": tool_schema,
            "risk_model_version": {"type": "integer"},
            "measurement_confidence": measurement_confidence_schema(),
            "capabilities": {"type": "array", "items": {"type": "object"}},
            "summary": {"type": "object"},
        }),
        &[(
            "generated_from generator_version risk_model_id",
            json!({"type": "string"}),
        )],
    );
    properties[payload_key] = payload;
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("{} artifact envelope", tool.output_file()),
        "type": "object",
        "required": ["schema_version", "generated_from", "toolchain", "tool", "measurement_confidence", "summary", payload_key],
        "properties": properties,
        "additionalProperties": false,
    })
}

fn summary_arrays_schema(tool: &MeasureTool, arrays: &[&str]) -> Value {
    let mut required = vec!["summary"];
    required.extend_from_slice(arrays);
    required.push("measurement_confidence");
    let mut properties = json!({
        "summary": {"type": "object"},
        "measurement_confidence": measurement_confidence_schema(),
    });
    for name in arrays {
        properties[name] = json!({"type": "array", "items": {"type": "object"}});
    }
    object_schema(tool.output_file(), &required.join(" "), properties)
}

fn topology_schema(tool: &MeasureTool) -> Value {
    let fields = if matches!(tool, MeasureTool::Locality) {
        ["locality_risk", "locality_score"]
    } else {
        ["leverage_score", "pressure_score"]
    };
    let mut properties = json!({
        "module_key": {"type": "string"},
        "path": {"type": ["string", "object"]},
        "target_kind": {"type": "string"},
        "entrypoint_kind": {"type": ["string", "null"]},
        "is_entrypoint": {"type": "boolean"},
    });
    for field in fields {
        properties[field] = json!({"type": "number"});
    }
    array_schema(
        tool.output_file(),
        &format!("module_key path {} {}", fields[0], fields[1]),
        properties,
    )
}

fn array_schema(title: &str, required: &str, properties: Value) -> Value {
    let required: Vec<_> = required.split_whitespace().collect();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": title,
        "type": "array",
        "items": {
            "type": "object",
            "required": required,
            "properties": properties,
            "additionalProperties": true,
        }
    })
}

fn object_schema(title: &str, required: &str, properties: Value) -> Value {
    let required: Vec<_> = required.split_whitespace().collect();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": title,
        "type": "object",
        "required": required,
        "properties": properties,
        "additionalProperties": true,
    })
}

fn measurement_confidence_schema() -> Value {
    json!({
        "type": "object",
        "required": ["complete", "partial", "confidence_scope"],
        "properties": {
            "complete": {"type": "boolean"},
            "partial": {"type": "boolean"},
            "confidence_scope": {"type": "string"},
            "inventory_scope": {"type": "string"},
            "semantic_identity": {
                "type": "object",
                "properties": {
                    "resolution_scope": {"type": "string"},
                    "unresolved_by_status": {
                        "type": "object",
                        "additionalProperties": {"type": "integer", "minimum": 0}
                    }
                },
                "additionalProperties": true
            },
            "required_inputs": {"type": "array", "items": {"type": "string"}},
            "observed_inputs": {"type": "object"},
            "missing_input": {"type": "array", "items": {"type": "string"}},
            "stale_input": {"type": "array", "items": {"type": "string"}},
            "unsupported_pattern": {"type": "array", "items": {"type": "string"}}
        },
        "additionalProperties": true,
    })
}

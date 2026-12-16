use super::{capture, graph};
use crate::config::LensConfig;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

pub(super) fn produce(config: &LensConfig) -> Value {
    let environment = crate::lint_profiles::execution_context(&config.project_root);
    let probes = capture::probes(config);
    let selected_target = capture::selected_target(config, &environment, &probes);
    let triple = selected_target
        .as_ref()
        .ok()
        .map(|(target, _)| target.as_str());
    let (metadata, metadata_command) = capture::metadata(config, triple);
    let mut failures = Vec::new();
    let mut contexts = Vec::new();
    if let Err(error) = &selected_target {
        failures.push(error.to_string());
    }
    let supported = triple.is_some() && supported_toolchain(&probes, &environment);
    if !supported {
        failures.push("rustdoc-json-v1 supports probed rustdoc 1.95.0 / JSON format 57 with readable compilation configuration".to_string());
    }
    if supported && capture::successful(&metadata_command) {
        contexts = capture_contexts(
            config,
            &metadata,
            &probes,
            triple.unwrap_or_default(),
            &mut failures,
        );
    } else if !capture::successful(&metadata_command) {
        failures.push("Cargo metadata did not complete; no library selection inferred".into());
    }
    let items = flatten(&contexts, "items");
    let exports = flatten(&contexts, "exports");
    let complete = failures.is_empty()
        && !contexts.is_empty()
        && contexts
            .iter()
            .all(|context| context["inventory"]["complete"] == true);
    let origin = selected_target.as_ref().ok().map(|(_, origin)| *origin);
    json!({"backend":"rustdoc-json-v1","model_version":1,"supported_format_version":57,
        "summary":summary(complete, &contexts, items.len()),
        "items":items,"exports":exports,"contexts":contexts,"failures":failures,
        "toolchain":probes,"metadata_command":metadata_command,"execution_context":environment,
        "experimental_provenance":{"bootstrap_inherited":std::env::var_os("RUSTC_BOOTSTRAP").map(|value| value.to_string_lossy().into_owned()),"bootstrap_set_by_rqlens":false},
        "scope":scope(config, triple, origin),
        "limitations":["Rustdoc-visible export graph, not a universal privacy theorem or compiler proof", "trait implementations are attached observations, not a trait solver; inherited/rendered docs remain separate unknown joins", "external Cargo package/version identity is not guessed from crate names or URLs", "Cargo/build scripts/proc macros/wrappers execute trusted project code; custom environment and external inputs are not hermetic", "each library uses a private Cargo target directory; dependency rebuild cost and target-specific feature unification are invocation-specific"],
        "measurement_confidence":confidence(complete, contexts.len(), items.len(), &failures)})
}

/// What the capture covers: the selected Cargo context, under `cfg(doc)`.
fn scope(config: &LensConfig, triple: Option<&str>, origin: Option<&str>) -> Value {
    json!({"cfg_doc":true,"document_hidden_items":false,"hidden_reachable_language_api_excluded":true,"cargo_profile_is_not_rustdoc_cfg_proof":true,"effective_target":triple,"target_selection_origin":origin,"document_private_items":false,"libraries_only":true,"workspace":config.verification.workspace,
        "requested_target":config.verification.public_api_target,"all_features":config.verification.all_features,"features":config.verification.features,"no_default_features":config.verification.no_default_features,
        "not_all_runtime_configurations":true,"source_syntax_fallback":false,"step4_policy_semantics_changed":false,
        "public_dependency_relationship_scope":"observed export/reexport signatures and attached implementation trait/type/generic bounds/member signatures; no doc links or arbitrary private bodies"})
}

fn confidence(complete: bool, contexts: usize, definitions: usize, failures: &[String]) -> Value {
    json!({"complete":complete,"partial":!complete,"confidence_scope":"rustdoc-format-57-selected-library-export-graph",
        "required_inputs":["successful owned rustdoc capture","supported format and export shape","explicit selected Cargo context"],"observed_inputs":{"contexts":contexts,"definitions":definitions},
        "missing_input":failures,"stale_input":[],"unsupported_pattern":if complete {Vec::<String>::new()} else {vec!["some capture/export/ownership joins are unavailable; observed counts are not a verified total".into()]}})
}
fn supported_toolchain(probes: &Value, environment: &Value) -> bool {
    probes["rustdoc_release"] == "1.95.0"
        && environment["read_errors"]
            .as_array()
            .is_some_and(Vec::is_empty)
}
fn summary(complete: bool, contexts: &[Value], observed: usize) -> Value {
    let status = if complete {
        "completed"
    } else if contexts
        .iter()
        .any(|context| context["status"] == "completed")
    {
        "partial"
    } else {
        "unavailable"
    };
    json!({"status":status,"item_count":if complete {Some(observed)} else {None},"observed_item_count":observed,"context_count":contexts.len(),"counting_unit":"rustdoc-definition-node-per-library-capture-including-root-and-members"})
}
fn capture_contexts(
    config: &LensConfig,
    metadata: &Value,
    probes: &Value,
    triple: &str,
    failures: &mut Vec<String>,
) -> Vec<Value> {
    let libraries = match capture::libraries(config, metadata) {
        Ok(libraries) => libraries,
        Err(error) => {
            failures.push(error.to_string());
            return Vec::new();
        }
    };
    libraries
        .into_iter()
        .map(|(package, target)| {
            let context = capture_library(config, metadata, package, target, probes, triple);
            if context["status"] != "completed" {
                failures.push(format!("{}: {}", package["name"], context["reason"]));
            }
            context
        })
        .collect()
}
fn flatten(contexts: &[Value], field: &str) -> Vec<Value> {
    contexts
        .iter()
        .flat_map(|context| {
            context["inventory"][field]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    let mut item = item.clone();
                    item["context_id"] = context["context_id"].clone();
                    item
                })
        })
        .collect()
}
fn compilation_artifact(
    stdout: &str,
    package: &Value,
    target: &Value,
) -> Result<(Value, Vec<Value>)> {
    let messages = stdout
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(
        messages
            .iter()
            .any(|message| message["reason"] == "build-finished" && message["success"] == true),
        "Cargo build-finished success absent"
    );
    let artifacts = messages
        .iter()
        .filter(|message| {
            message["reason"] == "compiler-artifact"
                && message["package_id"] == package["id"]
                && message["target"]["src_path"] == target["src_path"]
        })
        .collect::<Vec<_>>();
    ensure!(
        artifacts.len() == 1
            && artifacts[0]["features"].is_array()
            && artifacts[0]["profile"].is_object(),
        "unambiguous selected Cargo compilation context unavailable"
    );
    Ok((
        artifacts[0].clone(),
        messages
            .into_iter()
            .filter(|message| message["reason"] == "compiler-artifact")
            .collect(),
    ))
}
fn capture_library(
    config: &LensConfig,
    metadata: &Value,
    package: &Value,
    target: &Value,
    probes: &Value,
    triple: &str,
) -> Value {
    match library(config, metadata, package, target, probes, triple) {
        Ok(context) => context,
        Err(error) => {
            json!({"status":"unavailable","package":package,"cargo_target":target,"reason":format!("{error:#}")})
        }
    }
}
fn library(
    config: &LensConfig,
    metadata: &Value,
    package: &Value,
    target: &Value,
    probes: &Value,
    triple: &str,
) -> Result<Value> {
    let directory = tempfile::Builder::new()
        .prefix("rqlens-rustdoc-")
        .tempdir()?;
    let args = capture::arguments(config, package, directory.path(), triple);
    let outcome = capture::command(config, "cargo", &args);
    let features = metadata["resolve"]["nodes"]
        .as_array()
        .context("Cargo resolved features unavailable")?
        .iter()
        .find(|node| node["id"] == package["id"])
        .context("selected package missing from resolve graph")?;
    let mut context = json!({"status":"unavailable","package":{"id":package["id"],"name":package["name"],"version":package["version"],"manifest_path":package["manifest_path"]},
        "cargo_target":target,"metadata_resolve_node":features,"cfg_doc":true,"command":outcome,
        "capture":{"private_target_directory":directory.path(),"fresh_directory":true,"output_reused_after_failure":false,"directory_retained":false},
        "reason":"Cargo rustdoc did not successfully complete; output was not parsed"});
    if capture::successful(&outcome) {
        let library = Library {
            config,
            metadata,
            package,
            target,
            probes,
            triple,
            directory: directory.path(),
        };
        if let Err(error) = library.complete(&mut context, &outcome.stdout) {
            context["reason"] = json!(error.to_string());
        }
    }
    Ok(context)
}

/// One library's rustdoc capture, after Cargo reported success.
struct Library<'a> {
    config: &'a LensConfig,
    metadata: &'a Value,
    package: &'a Value,
    target: &'a Value,
    probes: &'a Value,
    triple: &'a str,
    directory: &'a std::path::Path,
}

impl Library<'_> {
    /// Completes `context` from the captured output. An error leaves it
    /// unavailable, keeping whatever was captured before the failure.
    fn complete(&self, context: &mut Value, stdout: &str) -> Result<()> {
        let (artifact, artifacts) = compilation_artifact(stdout, self.package, self.target)?;
        context["cargo_compilation_artifact"] = artifact.clone();
        context["dependency_compilation_artifacts"] = json!(artifacts);
        let root = &self.config.project_root;
        let (document, path, digest) =
            capture::owned_output(self.directory, self.target, self.package, root)?;
        let enriched = self.enrich(&document, &artifact, &artifacts);
        let capture = &mut context["capture"];
        capture["canonical_document_digest"] =
            json!(crate::util::stable_hash(&document.to_string()));
        capture["output_digest"] = json!(digest);
        capture["format_version"] = document["format_version"].clone();
        context["rustdoc_target"] = document["target"].clone();
        context["capture"]["raw_document"] = document;
        let (inventory, identity) = enriched?;
        context["context_id"] = json!(crate::util::stable_hash(&identity.to_string()));
        context["identity"] = identity;
        context["status"] = json!("completed");
        context["reason"] = Value::Null;
        context["inventory"] = inventory;
        context["capture"]["output_file"] = json!(path.strip_prefix(self.directory)?);
        Ok(())
    }

    /// The compiler-observed inventory and the context's identity.
    fn enrich(
        &self,
        document: &Value,
        artifact: &Value,
        artifacts: &[Value],
    ) -> Result<(Value, Value)> {
        ensure!(
            document["target"]["triple"] == self.triple,
            "actual rustdoc target differs from filtered Cargo metadata target"
        );
        let sysroot = self.probes["sysroot_path"].as_str().unwrap_or_default();
        let inventory = graph::enrich(document, self.metadata, self.package, artifacts, sysroot)?;
        let identity = json!({"package":self.package["id"],"library":self.target,"target":document["target"],"requested_features":self.config.verification.cargo_feature_arguments(),"actual_features":artifact["features"],"actual_profile":artifact["profile"],"cfg_doc":true,"toolchain":self.probes["rustdoc"]["stdout_tail"],"environment":crate::lint_profiles::execution_context(&self.config.project_root)});
        Ok((inventory, identity))
    }
}

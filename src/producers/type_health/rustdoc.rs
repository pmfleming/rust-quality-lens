//! Type inventory from rustdoc JSON with private items: types and their
//! implementations after macro expansion, derives and cfg(doc) selection.
//!
//! rustdoc documents library targets only and omits types declared inside
//! function bodies or under cfg(test); those stay syntax observations.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::facts::{FileFacts, RunContext, TypeFact};
use crate::producers::semantic_api::capture;
use crate::util::normalize_slashes;

/// rustdoc JSON format this parser understands.
pub(super) const FORMAT_VERSION: u64 = 57;

/// One type observed in rustdoc output.
pub(super) struct DocType {
    pub(super) fact: TypeFact,
    pub(super) method_count: usize,
    pub(super) impl_blocks: usize,
    pub(super) impl_files: BTreeSet<String>,
}

/// Captured types keyed by declaring file, plus the library source files
/// rustdoc covered and the reasons any capture failed.
#[derive(Default)]
pub(super) struct Inventory {
    pub(super) types: Vec<DocType>,
    pub(super) covered_files: BTreeSet<String>,
    pub(super) failures: Vec<String>,
}

pub(super) fn capture(config: &LensConfig, context: &RunContext) -> Inventory {
    let mut inventory = Inventory::default();
    let environment = crate::lint_profiles::execution_context(&config.project_root);
    let probes = capture::probes(config);
    let target = match capture::selected_target(config, &environment, &probes) {
        Ok((target, _)) => target,
        Err(error) => {
            inventory.failures.push(error.to_string());
            return inventory;
        }
    };
    let (metadata, command) = capture::metadata(config, Some(&target));
    if !capture::successful(&command) {
        inventory
            .failures
            .push("Cargo metadata did not complete; no library selection inferred".into());
        return inventory;
    }
    let libraries = match capture::libraries(config, &metadata) {
        Ok(libraries) => libraries,
        Err(error) => {
            inventory.failures.push(error.to_string());
            return inventory;
        }
    };
    let facts = facts_by_path(context);
    for (package, library) in libraries {
        if let Err(error) =
            capture_library(config, package, library, &target, &facts, &mut inventory)
        {
            inventory.failures.push(format!(
                "{}: {error:#}",
                package["name"].as_str().unwrap_or("package")
            ));
        }
    }
    inventory
}

fn facts_by_path(context: &RunContext) -> BTreeMap<String, &FileFacts> {
    context
        .source_facts
        .iter()
        .map(|fact| (canonical(&fact.path), fact))
        .collect()
}

fn canonical(path: impl AsRef<Path>) -> String {
    normalize_slashes(
        std::fs::canonicalize(path.as_ref()).unwrap_or_else(|_| path.as_ref().to_path_buf()),
    )
}

fn capture_library(
    config: &LensConfig,
    package: &Value,
    library: &Value,
    target: &str,
    facts: &BTreeMap<String, &FileFacts>,
    inventory: &mut Inventory,
) -> Result<()> {
    let directory = tempfile::Builder::new()
        .prefix("rqlens-type-rustdoc-")
        .tempdir()?;
    let mut args = capture::arguments(config, package, directory.path(), target);
    args.push("--document-private-items".into());
    let outcome = capture::command(config, "cargo", &args);
    ensure!(
        capture::successful(&outcome),
        "rustdoc JSON capture failed: {}",
        outcome.reason.as_deref().unwrap_or(outcome.stderr.trim())
    );
    let (document, _, _) =
        capture::owned_output(directory.path(), library, package, &config.project_root)?;
    ensure!(
        document["format_version"].as_u64() == Some(FORMAT_VERSION),
        "rustdoc JSON format {} is not the supported {FORMAT_VERSION}",
        document["format_version"]
    );
    let manifest_dir = Path::new(package["manifest_path"].as_str().context("manifest path")?)
        .parent()
        .context("manifest directory")?
        .to_path_buf();
    let resolve = |filename: &str| -> Option<String> {
        [
            config.project_root.join(filename),
            manifest_dir.join(filename),
        ]
        .into_iter()
        .find(|candidate| candidate.exists())
        .map(canonical)
    };
    let library_files = library_files(library, facts);
    inventory.covered_files.extend(library_files);
    parse_types(&document, &resolve, facts, inventory)
}

/// Source files of the library target, as measured by syntax facts.
fn library_files(library: &Value, facts: &BTreeMap<String, &FileFacts>) -> Vec<String> {
    let name = library["name"].as_str().unwrap_or_default();
    facts
        .iter()
        .filter(|(_, fact)| fact.target_name == name && fact.target_kind == "lib")
        .map(|(path, _)| path.clone())
        .collect()
}

fn parse_types(
    document: &Value,
    resolve: &dyn Fn(&str) -> Option<String>,
    facts: &BTreeMap<String, &FileFacts>,
    inventory: &mut Inventory,
) -> Result<()> {
    let index = document["index"].as_object().context("rustdoc index")?;
    for (id, item) in index.iter().filter(|(_, item)| item["crate_id"] == 0) {
        let Some((kind, inner)) = type_kind(item) else {
            continue;
        };
        let span = &item["span"];
        let Some(fact) = span["filename"]
            .as_str()
            .and_then(resolve)
            .and_then(|path| facts.get(&path))
        else {
            continue;
        };
        let (shape, field_count, variant_count, variant_field_count) = shape(kind, inner, index);
        let begin = span["begin"][0].as_u64().unwrap_or(1) as usize;
        let end = span["end"][0].as_u64().unwrap_or(begin as u64) as usize;
        let mut doc_type = DocType {
            fact: TypeFact {
                type_name: item["name"].as_str().unwrap_or_default().to_string(),
                qualified_name: qualified_name(&document["paths"][id.as_str()], item),
                module_key: fact.module_key.clone(),
                path: fact.path.clone(),
                line: begin,
                kind: kind.to_string(),
                shape,
                field_count,
                variant_count,
                variant_field_count,
                declaration_span: end.saturating_sub(begin) + 1,
            },
            method_count: 0,
            impl_blocks: 0,
            impl_files: BTreeSet::new(),
        };
        for implementation in inner["impls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| index.get(&id.to_string()))
        {
            doc_type.add_impl(implementation, index, resolve, facts);
        }
        inventory.types.push(doc_type);
    }
    Ok(())
}

/// The kind and body of a struct, enum or union item.
fn type_kind(item: &Value) -> Option<(&'static str, &Value)> {
    let inner = item["inner"].as_object()?;
    ["struct", "enum", "union"]
        .into_iter()
        .find_map(|kind| inner.get(kind).map(|value| (kind, value)))
}

/// The item's path without its crate, or its bare name.
fn qualified_name(path: &Value, item: &Value) -> String {
    path["path"]
        .as_array()
        .map(|segments| {
            segments
                .iter()
                .skip(1)
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("::")
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| item["name"].as_str().unwrap_or_default().to_string())
}

impl DocType {
    /// Counts an authored impl block, its methods and its file.
    fn add_impl(
        &mut self,
        implementation: &Value,
        index: &serde_json::Map<String, Value>,
        resolve: &dyn Fn(&str) -> Option<String>,
        facts: &BTreeMap<String, &FileFacts>,
    ) {
        let body = &implementation["inner"]["impl"];
        if body["is_synthetic"] == true || !body["blanket_impl"].is_null() {
            return;
        }
        self.impl_blocks += 1;
        self.method_count += body["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|id| {
                index
                    .get(&id.to_string())
                    .is_some_and(|member| member["inner"].get("function").is_some())
            })
            .count();
        if let Some(file) = implementation["span"]["filename"]
            .as_str()
            .and_then(resolve)
        {
            let path = facts
                .get(&file)
                .map_or(file.clone(), |fact| fact.path.clone());
            self.impl_files.insert(path);
        }
    }
}

/// Shape and field/variant counts for a rustdoc struct, enum or union.
fn shape(
    kind: &str,
    inner: &Value,
    index: &serde_json::Map<String, Value>,
) -> (String, usize, usize, usize) {
    let fields = |kind: &Value| -> (&'static str, usize) {
        if let Some(plain) = kind.get("plain") {
            ("named", plain["fields"].as_array().map_or(0, Vec::len))
        } else if let Some(tuple) = kind.get("tuple") {
            ("tuple", tuple.as_array().map_or(0, Vec::len))
        } else {
            ("unit", 0)
        }
    };
    match kind {
        "struct" => {
            let (shape, count) = fields(&inner["kind"]);
            (shape.into(), count, 0, 0)
        }
        "union" => (
            "named".into(),
            inner["fields"].as_array().map_or(0, Vec::len),
            0,
            0,
        ),
        _ => {
            let variants = inner["variants"].as_array().cloned().unwrap_or_default();
            let payload = variants
                .iter()
                .filter_map(|id| index.get(&id.to_string()))
                .map(|variant| fields(&variant["inner"]["variant"]["kind"]).1)
                .sum();
            ("enum".into(), 0, variants.len(), payload)
        }
    }
}

/// Files whose syntax observations rustdoc did not replace.
pub(super) fn uncovered<'a>(facts: &'a [FileFacts], inventory: &Inventory) -> Vec<&'a FileFacts> {
    facts
        .iter()
        .filter(|fact| {
            !inventory
                .covered_files
                .contains(&canonical(PathBuf::from(&fact.path)))
        })
        .collect()
}

pub(super) fn is_covered(fact: &FileFacts, inventory: &Inventory) -> bool {
    inventory
        .covered_files
        .contains(&canonical(PathBuf::from(&fact.path)))
}

use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) struct Joins<'a> {
    pub document: &'a Value,
    pub metadata: &'a Value,
    pub artifacts: &'a [Value],
    pub sysroot: &'a str,
}
impl Joins<'_> {
    pub fn toolchain_crate(&self, id: u64) -> bool {
        let external = &self.document["external_crates"][id.to_string()];
        let Some(path) = external["path"].as_str() else {
            return false;
        };
        if self.sysroot.is_empty() {
            return false;
        }
        let (Ok(path), Ok(root)) = (
            std::fs::canonicalize(path),
            std::fs::canonicalize(self.sysroot),
        ) else {
            return false;
        };
        path.starts_with(root.join("lib").join("rustlib"))
    }
    pub fn canonical_debug(&self, id: &Value) -> Option<bool> {
        let id = id.as_u64()?.to_string();
        let path = &self.document["paths"][&id];
        let crate_id = path["crate_id"].as_u64()?;
        if crate_id == self.local_crate()? {
            return Some(false);
        }
        if path["path"] != json!(["core", "fmt", "Debug"]) || path["kind"] != "trait" {
            return Some(false);
        }
        let external = &self.document["external_crates"];
        let cores = external
            .as_object()?
            .values()
            .filter(|value| value["name"] == "core")
            .count();
        (cores == 1
            && external[crate_id.to_string()]["name"] == "core"
            && self.toolchain_crate(crate_id))
        .then_some(true)
    }
    pub fn local_crate(&self) -> Option<u64> {
        self.document["index"][self.document["root"].as_u64()?.to_string()]["crate_id"].as_u64()
    }
    pub fn origin(&self, id: u64) -> Value {
        if Some(id) == self.local_crate() {
            return json!({"status":"selected-cargo-library", "crate_id":id});
        }
        let external = &self.document["external_crates"][id.to_string()];
        if self.toolchain_crate(id) {
            return json!({"status":"probed-sysroot", "crate_id":id,"rustdoc_external":external});
        }
        if let Some(binding) = self.artifact_binding(external) {
            return json!({"status":"cargo-artifact-path-match","crate_id":id,"rustdoc_external":external,"binding":binding});
        }
        let name = external["name"].as_str().unwrap_or_default();
        let candidates = self.metadata["packages"].as_array().into_iter().flatten().filter(|package| package["targets"].as_array().into_iter().flatten().any(|target| target["name"].as_str().is_some_and(|target| target.replace('-', "_") == name))).map(|package| json!({"id":package["id"],"name":package["name"],"version":package["version"],"source":package["source"],"manifest_path":package["manifest_path"]})).collect::<Vec<_>>();
        json!({"status":"unresolved-external-package-identity", "crate_id":id,"rustdoc_external":external,
            "cargo_library_name_candidates":candidates,"version_join":"unknown; names and documentation URLs are not package identity"})
    }
    fn artifact_binding(&self, external: &Value) -> Option<Value> {
        let path = std::fs::canonicalize(external["path"].as_str()?).ok()?;
        let matches = self
            .artifacts
            .iter()
            .filter(|artifact| {
                artifact["filenames"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|file| std::fs::canonicalize(file).ok().as_ref() == Some(&path))
            })
            .collect::<Vec<_>>();
        let ids = matches
            .iter()
            .filter_map(|artifact| artifact["package_id"].as_str())
            .collect::<BTreeSet<_>>();
        if ids.len() != 1 {
            return None;
        }
        let id = ids.into_iter().next()?;
        let packages = self.metadata["packages"]
            .as_array()?
            .iter()
            .filter(|package| package["id"] == id)
            .collect::<Vec<_>>();
        if packages.len() != 1 {
            return None;
        }
        let package = packages[0];
        Some(
            json!({"canonical_artifact_path":path,"package":{"id":package["id"],"name":package["name"],"version":package["version"],"source":package["source"],"manifest_path":package["manifest_path"]},"same_invocation_artifacts":matches,"identity_basis":"unique canonical file path in this Cargo invocation, not crate name or documentation URL"}),
        )
    }
    pub fn implementations(&self, owner: &str, body: &Value) -> (Vec<Value>, Value, Vec<String>) {
        let mut unknown = Vec::new();
        let rows = body["impls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| self.implementation(owner, id, &mut unknown))
            .collect::<Vec<_>>();
        let debug = rows
            .iter()
            .filter(|row| {
                row["standard_debug_identity"] == true
                    && row["ownership_known"] == true
                    && row["implementation"]["is_negative"] == false
            })
            .map(|row| row["rustdoc_id"].clone())
            .collect::<Vec<_>>();
        let status = if !debug.is_empty() {
            "standard-debug-implementation-observed"
        } else if unknown.is_empty() {
            "no-direct-standard-debug-implementation-observed"
        } else {
            "unknown"
        };
        (
            rows,
            json!({"status":status,"implementation_ids":debug,"not_a_trait_solver_or_step4_negative":true}),
            unknown,
        )
    }
    fn implementation(&self, owner: &str, id: &Value, unknown: &mut Vec<String>) -> Option<Value> {
        let Some(key) = id.as_u64().map(|id| id.to_string()) else {
            unknown.push("invalid impl id".into());
            return None;
        };
        let node = &self.document["index"][&key];
        let implementation = &node["inner"]["impl"];
        if !implementation.is_object() {
            unknown.push(format!("impl {key} absent from index"));
            return None;
        }
        let ownership = implementation["for"]["resolved_path"]["id"]
            .as_u64()
            .map(|id| id.to_string())
            .as_deref()
            == Some(owner);
        let trait_id = &implementation["trait"]["id"];
        let canonical = if implementation["trait"].is_null() {
            Some(false)
        } else {
            self.canonical_debug(trait_id)
        };
        if !ownership {
            unknown.push(format!("impl {key} owner join unsupported"));
        }
        if canonical.is_none() {
            unknown.push(format!("impl {key} trait identity unresolved"));
        }
        Some(
            json!({"rustdoc_id":key,"ownership_known":ownership,"standard_debug_identity":canonical,
            "trait_path":trait_id.as_u64().map(|id| &self.document["paths"][id.to_string()]),
            "trait_origin":trait_id.as_u64().and_then(|id| self.document["paths"][id.to_string()]["crate_id"].as_u64()).map(|id| self.origin(id)),
            "implementation":implementation,"docs":node["docs"],"span":node["span"],
            "inherited_member_docs":{"status":"unknown","reason":"trait rendering/inheritance is not joined into definition docs"}}),
        )
    }
    pub fn dependencies(&self, items: &[Value], exports: &[Value]) -> Vec<Value> {
        let mut refs = BTreeMap::<u64, DependencyReferences>::new();
        for item in items {
            let relationship =
                json!({"kind":"exported-definition-signature","definition_id":item["rustdoc_id"]});
            collect_references(&item["definition"], self, &mut refs, &relationship);
            self.implementation_dependencies(item, &mut refs);
        }
        for export in exports {
            if let Some(id) = export["target_id"]
                .as_str()
                .and_then(|id| id.parse::<u64>().ok())
            {
                let relationship = json!({"kind":"reexport-target","use_id":export["use_id"],"path":export["path"]});
                record_reference(id, self, &mut refs, &relationship);
            }
        }
        refs.into_iter().map(|(id, references)| json!({"crate_id":id,"provenance":self.origin(id),"referenced_paths":references.paths,"relationships":references.relationships.into_values().collect::<Vec<_>>(),"scope":"compiler-observed exported definitions/reexports and attached implementation trait, type, generic bounds and member signatures; excludes docs, links and private bodies; not every runtime dependency"})).collect()
    }
    fn implementation_dependencies(
        &self,
        item: &Value,
        refs: &mut BTreeMap<u64, DependencyReferences>,
    ) {
        for row in item["implementations"].as_array().into_iter().flatten() {
            let implementation = &row["implementation"];
            for component in ["trait", "for", "generics", "blanket_impl"] {
                let relationship = json!({"kind":"attached-implementation-header","definition_id":item["rustdoc_id"],"implementation_id":row["rustdoc_id"],"ownership_known":row["ownership_known"],"component":component});
                collect_references(&implementation[component], self, refs, &relationship);
            }
            self.implementation_member_dependencies(item, row, refs);
        }
    }
    fn implementation_member_dependencies(
        &self,
        item: &Value,
        row: &Value,
        refs: &mut BTreeMap<u64, DependencyReferences>,
    ) {
        let implementation = &row["implementation"];
        for id in implementation["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            let member = &self.document["index"][id.to_string()];
            if implementation["trait"].is_null() && member["visibility"] != "public" {
                continue;
            }
            let relationship = json!({"kind":"attached-implementation-member-signature","definition_id":item["rustdoc_id"],"implementation_id":row["rustdoc_id"],"member_id":id,"ownership_known":row["ownership_known"]});
            for kind in ["function", "assoc_type", "assoc_const"] {
                collect_references(&member["inner"][kind], self, refs, &relationship);
            }
        }
    }
}
#[derive(Default)]
struct DependencyReferences {
    paths: BTreeSet<String>,
    relationships: BTreeMap<String, Value>,
}
fn record_reference(
    id: u64,
    joins: &Joins<'_>,
    refs: &mut BTreeMap<u64, DependencyReferences>,
    relationship: &Value,
) {
    let path = &joins.document["paths"][id.to_string()];
    if let Some(crate_id) = path["crate_id"]
        .as_u64()
        .filter(|id| Some(*id) != joins.local_crate())
    {
        let references = refs.entry(crate_id).or_default();
        references.paths.insert(path.to_string());
        references
            .relationships
            .insert(relationship.to_string(), relationship.clone());
    }
}
fn collect_references(
    value: &Value,
    joins: &Joins<'_>,
    refs: &mut BTreeMap<u64, DependencyReferences>,
    relationship: &Value,
) {
    match value {
        Value::Object(object) => {
            if let Some(id) = object.get("id").and_then(Value::as_u64) {
                record_reference(id, joins, refs, relationship);
            }
            for child in object.values() {
                collect_references(child, joins, refs, relationship);
            }
        }
        Value::Array(array) => {
            for child in array {
                collect_references(child, joins, refs, relationship);
            }
        }
        _ => {}
    }
}
pub(super) fn source(span: &Value, package: &Value) -> Value {
    let Some(filename) = span["filename"].as_str() else {
        return json!({"status":"unknown","span":span});
    };
    let base = package["manifest_path"]
        .as_str()
        .and_then(|path| Path::new(path).parent());
    json!({"status":"rustdoc-span; expansion origin and physical ownership not independently certified", "span":span,
        "package_relative_candidate":base.map(|base| base.join(filename)),"not_fabricated_from_syntax":true})
}

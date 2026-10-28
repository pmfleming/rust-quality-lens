use super::joins::{Joins, source};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn enrich(
    document: &Value,
    metadata: &Value,
    package: &Value,
    artifacts: &[Value],
    sysroot: &str,
) -> Result<Value> {
    validate(document)?;
    let joins = Joins {
        document,
        metadata,
        artifacts,
        sysroot,
    };
    let root = document["root"].as_u64().context("root")?.to_string();
    let name = document["index"][&root]["name"]
        .as_str()
        .context("root name")?;
    let mut graph = Graph {
        joins,
        package,
        items: BTreeMap::new(),
        exports: Vec::new(),
        limitations: BTreeSet::new(),
        join_limitations: BTreeSet::new(),
    };
    graph.visit(&root, vec![name.into()], &mut BTreeSet::new(), false);
    let items = graph.items.into_values().collect::<Vec<_>>();
    let dependencies = graph.joins.dependencies(&items, &graph.exports);
    let dependency_unknown = dependencies
        .iter()
        .any(|row| row["provenance"]["status"] == "unresolved-external-package-identity");
    let complete = graph.limitations.is_empty();
    let joins_complete = graph.join_limitations.is_empty();
    Ok(
        json!({"root_id":root,"items":items,"exports":graph.exports,"public_dependencies":dependencies,
        "limitations":graph.limitations,"join_limitations":graph.join_limitations,"components":{"export_graph":{"complete":complete,"observed_definition_count":items.len(),"observed_edge_count":graph.exports.len()},
        "definition_docs":{"complete":complete,"documented_observed_definitions":items.iter().filter(|item| item["definition_docs"]["text"].as_str().is_some_and(|docs| !docs.trim().is_empty())).count(),"inheritance_join":"not-resolved"},
        "dependency_package_joins":{"complete":complete && !dependency_unknown && joins_complete,"complete_for_observed_references":!dependency_unknown && joins_complete,"observed_crate_count":dependencies.len()},"attached_implementation_joins":{"complete":joins_complete},"trait_solver":{"complete":false,"reason":"attached implementations are observations, not a proof for every generic instantiation"}},
        "complete":complete && !dependency_unknown && joins_complete}),
    )
}
fn validate(document: &Value) -> Result<()> {
    ensure!(
        document["format_version"] == 57,
        "unsupported rustdoc JSON format (only 57 is supported)"
    );
    ensure!(
        document["includes_private"] == false,
        "private-item rustdoc inventories are outside supported export scope"
    );
    let index = document["index"].as_object().context("index object")?;
    ensure!(
        document["paths"].is_object()
            && document["external_crates"].is_object()
            && document["target"]["triple"].is_string(),
        "paths/external crates/target missing"
    );
    for (key, node) in index {
        validate_node(key, node)?;
    }
    let root = document["root"].as_u64().context("root id")?.to_string();
    ensure!(
        index
            .get(&root)
            .is_some_and(|root| root["inner"]["module"]["is_crate"] == true),
        "crate root module missing"
    );
    Ok(())
}
fn validate_node(key: &str, node: &Value) -> Result<()> {
    let object = node.as_object().context("item object")?;
    ensure!(
        [
            "id",
            "crate_id",
            "name",
            "span",
            "visibility",
            "docs",
            "links",
            "attrs",
            "deprecation",
            "inner"
        ]
        .iter()
        .all(|field| object.contains_key(*field)),
        "required item fields absent"
    );
    ensure!(
        node["id"].as_u64().is_some_and(|id| id.to_string() == key) && node["crate_id"].is_u64(),
        "index identity malformed"
    );
    ensure!(
        node["inner"]
            .as_object()
            .is_some_and(|inner| inner.len() == 1)
            && node["attrs"].is_array()
            && node["links"].is_object(),
        "item shape malformed"
    );
    ensure!(
        node["docs"].is_null() || node["docs"].is_string(),
        "item documentation malformed"
    );
    ensure!(
        matches!(
            node["visibility"].as_str(),
            Some("public" | "default" | "crate")
        ) || (node["visibility"]["restricted"]["parent"].is_u64()
            && node["visibility"]["restricted"]["path"].is_string()),
        "item visibility unsupported"
    );
    validate_children(&node["inner"])
}
fn validate_children(inner: &Value) -> Result<()> {
    let (kind, body) = inner
        .as_object()
        .and_then(|inner| inner.iter().next())
        .context("item kind")?;
    let required = match kind.as_str() {
        "module" | "trait" | "impl" => Some("items"),
        "enum" => Some("variants"),
        "union" => Some("fields"),
        _ => None,
    };
    if let Some(key) = required {
        ensure!(
            body[key]
                .as_array()
                .is_some_and(|ids| ids.iter().all(Value::is_u64)),
            "malformed {kind}.{key}"
        );
    }
    if matches!(kind.as_str(), "struct" | "enum" | "union") {
        ensure!(
            body["impls"]
                .as_array()
                .is_some_and(|ids| ids.iter().all(Value::is_u64)),
            "malformed attached impls"
        );
    }
    match kind.as_str() {
        "struct" => ensure!(
            body["kind"] == "unit"
                || body["kind"]["plain"]["fields"].is_array()
                || body["kind"]["tuple"].is_array(),
            "unsupported struct fields shape"
        ),
        "variant" => ensure!(
            body["kind"] == "plain"
                || body["kind"]["struct"]["fields"].is_array()
                || body["kind"]["tuple"].is_array(),
            "unsupported variant shape"
        ),
        "use" => ensure!(
            body["name"].is_string()
                && body["is_glob"].is_boolean()
                && (body["id"].is_null() || body["id"].is_u64()),
            "malformed reexport"
        ),
        _ => {}
    }
    Ok(())
}
struct Graph<'a> {
    joins: Joins<'a>,
    package: &'a Value,
    items: BTreeMap<String, Value>,
    exports: Vec<Value>,
    limitations: BTreeSet<String>,
    join_limitations: BTreeSet<String>,
}
impl Graph<'_> {
    fn visit(
        &mut self,
        id: &str,
        path: Vec<String>,
        stack: &mut BTreeSet<String>,
        inherited_visibility: bool,
    ) {
        if stack.len() > 128 || self.exports.len() > 65536 {
            self.limitations
                .insert("export graph exceeds bounded traversal".into());
            return;
        }
        if !stack.insert(id.into()) {
            self.limitations
                .insert(format!("cyclic export edge at {id}"));
            return;
        }
        let node = &self.joins.document["index"][id];
        if !node.is_object() {
            self.limitations.insert(format!(
                "external/stripped target {id} has no definition body"
            ));
            stack.remove(id);
            return;
        }
        if node["visibility"] != "public" && !inherited_visibility {
            self.limitations.insert(format!(
                "non-public export target {id} requires unsupported visibility join"
            ));
            stack.remove(id);
            return;
        }
        let Some((kind, body)) = node["inner"]
            .as_object()
            .and_then(|inner| inner.iter().next())
        else {
            stack.remove(id);
            return;
        };
        if kind == "use" {
            self.reexport(id, node, body, path, stack);
        } else {
            self.definition(id, node, kind, body, &path);
            self.children(id, kind, body, path, stack);
        }
        stack.remove(id);
    }
    fn definition(&mut self, id: &str, node: &Value, kind: &str, body: &Value, path: &[String]) {
        if let Some(row) = self.items.get_mut(id) {
            if let Some(paths) = row["export_paths"].as_array_mut() {
                let path = json!(path);
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
            return;
        }
        let (implementations, mut debug, unknown) = self.joins.implementations(id, body);
        if !matches!(kind, "struct" | "enum" | "union") {
            debug = json!({"status":"not-applicable"});
        }
        self.join_limitations.extend(unknown);
        if node["attrs"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|attr| attr == &json!({"other":"#[doc(hidden)]"}))
        {
            self.limitations.insert(format!(
                "hidden definition {id} appears in export graph; rendering context unsupported"
            ));
        }
        let crate_id = node["crate_id"].as_u64().unwrap_or(u64::MAX);
        if Some(crate_id) != self.joins.local_crate() {
            self.limitations.insert(format!(
                "foreign definition {id} ownership/docs join is incomplete"
            ));
        }
        self.items.insert(id.into(), json!({"rustdoc_id":id,"name":node["name"],"kind":kind,"export_paths":[path],
            "definition_docs":{"text":node["docs"],"provenance":"expanded rustdoc item docs; not combined with use/inherited docs"},
            "attrs":node["attrs"],"source_attribution":source(&node["span"],self.package),"origin":self.joins.origin(crate_id),
            "definition":body,"implementations":implementations,"standard_debug":debug}));
    }
    fn reexport(
        &mut self,
        id: &str,
        node: &Value,
        body: &Value,
        mut path: Vec<String>,
        stack: &mut BTreeSet<String>,
    ) {
        if let Some(name) = body["name"].as_str()
            && let Some(last) = path.last_mut()
        {
            *last = name.into();
        }
        let target = body["id"].as_u64().map(|id| id.to_string());
        self.exports.push(json!({"kind":"reexport","use_id":id,"target_id":target,"path":path,"source":body["source"],"is_glob":body["is_glob"],"reexport_docs":node["docs"],"inherited_docs":null,"docs_join":"definition and use text retained separately; no rendered inheritance inferred","span":node["span"]}));
        if body["is_glob"] != false {
            self.limitations
                .insert(format!("glob export {id} expansion is not certified"));
            return;
        }
        match target {
            Some(target) => self.visit(&target, path, stack, false),
            None => {
                self.limitations.insert(format!("unresolved export {id}"));
            }
        }
    }
    fn children(
        &mut self,
        owner: &str,
        kind: &str,
        body: &Value,
        path: Vec<String>,
        stack: &mut BTreeSet<String>,
    ) {
        let (children, inherited) = child_ids(kind, body);
        if kind == "module" && body["is_stripped"] != false {
            self.limitations
                .insert(format!("stripped module {owner} has incomplete children"));
        }
        for child in children {
            self.child(owner, &child, &path, stack, inherited);
        }
        for id in body["impls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
        {
            let implementation = &self.joins.document["index"][id.to_string()]["inner"]["impl"];
            if !implementation["trait"].is_null() {
                continue;
            }
            for child in implementation["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
            {
                self.child(owner, &child.to_string(), &path, stack, false);
            }
        }
    }
    fn child(
        &mut self,
        owner: &str,
        child: &str,
        path: &[String],
        stack: &mut BTreeSet<String>,
        inherited: bool,
    ) {
        let node = &self.joins.document["index"][child];
        if node.is_object() && node["visibility"] != "public" && !inherited {
            return;
        }
        let name = node["name"]
            .as_str()
            .or_else(|| node["inner"]["use"]["name"].as_str())
            .unwrap_or("<unresolved>");
        let mut path = path.to_vec();
        path.push(name.into());
        self.exports.push(json!({"kind":"attached-member-or-module-child","owner_id":owner,"target_id":child,"path":path,"visibility_inherited_from_parent":inherited}));
        self.visit(child, path, stack, inherited);
    }
}
fn child_ids(kind: &str, body: &Value) -> (Vec<String>, bool) {
    let values = match kind {
        "module" | "trait" => &body["items"],
        "enum" => &body["variants"],
        "struct" => {
            if body["kind"]["plain"].is_object() {
                &body["kind"]["plain"]["fields"]
            } else {
                &body["kind"]["tuple"]
            }
        }
        "union" => &body["fields"],
        "variant" => {
            if body["kind"]["struct"].is_object() {
                &body["kind"]["struct"]["fields"]
            } else {
                &body["kind"]["tuple"]
            }
        }
        _ => &Value::Null,
    };
    (
        values
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .map(|id| id.to_string())
            .collect(),
        matches!(kind, "trait" | "enum" | "variant"),
    )
}

#[cfg(test)]
mod tests {
    use super::{validate, validate_node};
    use serde_json::json;
    #[test]
    fn unsupported_format_and_private_output_are_not_empty_inventories() {
        assert!(
            validate(&json!({"format_version":56}))
                .is_err_and(|error| error.to_string().contains("format"))
        );
        assert!(
            validate(&json!({"format_version":57,"includes_private":true}))
                .is_err_and(|error| error.to_string().contains("private"))
        );
    }
    #[test]
    fn missing_docs_and_malformed_children_are_not_silently_zero() {
        let mut node = json!({"id":0,"crate_id":0,"name":"api","span":null,"visibility":"public","links":{},"attrs":[],"deprecation":null,"inner":{"module":{"items":[]}}});
        assert!(
            validate_node("0", &node).is_err_and(|error| error.to_string().contains("required"))
        );
        node["docs"] = json!(null);
        node["inner"]["module"]["items"] = json!(["not-an-id"]);
        assert!(
            validate_node("0", &node).is_err_and(|error| error.to_string().contains("malformed"))
        );
    }
}

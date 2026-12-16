//! Two classes of unresolved reference. An unresolved path, and any
//! reference the analyzer could not answer for, is a gap: the evidence that
//! reads the dependency graph is partial. A method call or field access the
//! analyzer found no definition for while the project's build scripts and
//! procedural macros were not built is a weaker class: its receiver's type
//! may come from code only they make visible (a cfg a build script sets, a
//! derive), so building them may resolve it. It is published, with its site,
//! but does not make the evidence partial. When they were built, nothing
//! more could have been done, and it is a gap like a path.
use std::path::Path;

use crate::facts::{FileFacts, ResolvedDependencyFact};

/// The status of a method call or field access the analyzer found no
/// definition for while build scripts and procedural macros were not built.
pub(crate) const UNRESOLVED_WITHOUT_MACROS: &str = "unresolved_without_macros";

/// What [`UNRESOLVED_WITHOUT_MACROS`] references are, for readers of the
/// evidence.
pub(super) const NOTE: &str = "method calls and field accesses rust-analyzer found no definition for while the project's build scripts and procedural macros were not built; building them (rust.identity_build_macros = \"heavy\" with `rqlens enforce` or `measure --heavy`, or true) may resolve them; they do not make the evidence partial";

/// Whether a reference with `status` makes the evidence partial: it is not
/// resolved, and not of the weaker class.
pub(crate) fn is_gap(status: &str) -> bool {
    !status.starts_with("resolved_") && status != UNRESOLVED_WITHOUT_MACROS
}

/// `resolved`, of the weaker class when it is a method call or field access
/// (`.name()`, `.name`) the analyzer found no definition for and macros were
/// not built.
pub(super) fn classify(
    mut resolved: ResolvedDependencyFact,
    macros_built: bool,
) -> ResolvedDependencyFact {
    if !macros_built && resolved.status == "unresolved" && resolved.raw_path.starts_with('.') {
        resolved.status = UNRESOLVED_WITHOUT_MACROS.into();
    }
    resolved
}

/// Each reference of the weaker class in `facts`, as `path:line:column
/// name` with the path relative to `root`, in fact order.
pub(super) fn sites_without_macros(root: &Path, facts: &[FileFacts]) -> Vec<String> {
    let resolved = facts.iter().flat_map(|fact| {
        let path = Path::new(&fact.path);
        let path = path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string();
        let weak = fact.graph.resolved_dependencies.iter();
        let weak = weak.filter(|resolved| resolved.status == UNRESOLVED_WITHOUT_MACROS);
        weak.map(move |resolved| {
            let (line, column) = (resolved.line, resolved.column + 1);
            format!("{path}:{line}:{column} {}", resolved.raw_path)
        })
    });
    resolved.collect()
}

#[cfg(test)]
mod tests {
    use super::{UNRESOLVED_WITHOUT_MACROS, classify, is_gap};
    use crate::facts::ResolvedDependencyFact;

    fn resolved(raw_path: &str, status: &str) -> ResolvedDependencyFact {
        ResolvedDependencyFact {
            raw_path: raw_path.into(),
            line: 1,
            column: 0,
            status: status.into(),
            backend: "rust_analyzer".into(),
            target_path: None,
            target_module_id: None,
            target_module_key: None,
            symbol_identity: None,
        }
    }

    /// Only a method call or field access with no definition, while macros
    /// were not built, is of the weaker class; an unresolved path, a timeout
    /// or an error never is, and with macros built nothing is.
    #[test]
    fn only_members_without_a_definition_and_without_macros_are_weaker() {
        for (raw, status, macros_built, weak) in [
            (".line()", "unresolved", false, true),
            (".column", "unresolved", false, true),
            (".line()", "unresolved", true, false),
            ("crate::span::make", "unresolved", false, false),
            (".line()", "timeout", false, false),
            (".line()", "error: timed out", false, false),
            (".line()", "unmapped_generated_definition", false, false),
            (".line()", "resolved_local", false, false),
        ] {
            let classified = classify(resolved(raw, status), macros_built);
            assert_eq!(
                classified.status == UNRESOLVED_WITHOUT_MACROS,
                weak,
                "{raw} {status}"
            );
            let gap = !classified.status.starts_with("resolved_") && !weak;
            assert_eq!(is_gap(&classified.status), gap, "{raw} {status}");
        }
    }
}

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

/// Gap sites published at most; the count beside them stays exact.
pub(super) const GAP_SITE_LIMIT: usize = 200;

/// Why evidence with `count` gaps is partial, and where their sites are.
pub(super) fn reason(count: usize) -> String {
    let listed = if count > GAP_SITE_LIMIT {
        format!("the first {GAP_SITE_LIMIT} sites are")
    } else {
        "their sites are".to_string()
    };
    format!(
        "{count} dependency references were not resolved ({listed} in artifact_input semantic_identity.unresolved_gap_sites)"
    )
}

/// Each reference of the weaker class in `facts`, as `path:line:column
/// name` with the path relative to `root`, in fact order.
pub(super) fn sites_without_macros(root: &Path, facts: &[FileFacts]) -> Vec<String> {
    let weak = sites(root, facts, |status| status == UNRESOLVED_WITHOUT_MACROS);
    weak.map(|(site, _)| site).collect()
}

/// The references in `facts` that make the evidence partial ([`is_gap`]),
/// as `path:line:column name (status)`, in fact order: their exact count
/// and the first [`GAP_SITE_LIMIT`] of them.
pub(super) fn gap_sites(root: &Path, facts: &[FileFacts]) -> (usize, Vec<String>) {
    let mut count = 0;
    let mut listed = Vec::new();
    for (site, status) in sites(root, facts, is_gap) {
        count += 1;
        if listed.len() < GAP_SITE_LIMIT {
            listed.push(format!("{site} ({status})"));
        }
    }
    (count, listed)
}

/// The site (`path:line:column name`, the path relative to `root`, the
/// column from 1) and status of each resolved reference in `facts` whose
/// status `selected` accepts, in fact order.
fn sites<'a>(
    root: &'a Path,
    facts: &'a [FileFacts],
    selected: impl Fn(&str) -> bool + Copy + 'a,
) -> impl Iterator<Item = (String, &'a str)> + 'a {
    facts.iter().flat_map(move |fact| {
        let path = Path::new(&fact.path);
        let path = path.strip_prefix(root).unwrap_or(path);
        let path = path.display().to_string();
        let chosen = fact.graph.resolved_dependencies.iter();
        let chosen = chosen.filter(move |resolved| selected(&resolved.status));
        chosen.map(move |resolved| {
            let (line, column) = (resolved.line, resolved.column + 1);
            let site = format!("{path}:{line}:{column} {}", resolved.raw_path);
            (site, resolved.status.as_str())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{GAP_SITE_LIMIT, UNRESOLVED_WITHOUT_MACROS, classify, gap_sites, is_gap, reason};
    use crate::facts::{FileFacts, ResolvedDependencyFact};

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

    /// Every reference that makes the evidence partial is listed with its
    /// site and status, the weaker class and resolved ones are not, and past
    /// the limit the list stops while the count stays exact.
    #[test]
    fn gap_sites_name_each_gap_up_to_the_limit() {
        let root = std::path::Path::new("/project");
        let mut fact = FileFacts::test_fact("/project/src/user.rs", "user");
        fact.graph.resolved_dependencies = vec![
            resolved("crate::span::make", "unresolved"),
            resolved(".line()", UNRESOLVED_WITHOUT_MACROS),
            resolved("crate::span::Span", "resolved_local"),
            resolved("gen::Thing", "unmapped_generated_definition"),
        ];
        let (count, sites) = gap_sites(root, std::slice::from_ref(&fact));
        assert_eq!(count, 2);
        assert_eq!(
            sites,
            [
                "src/user.rs:1:1 crate::span::make (unresolved)",
                "src/user.rs:1:1 gen::Thing (unmapped_generated_definition)",
            ]
        );
        assert!(reason(count).contains("semantic_identity.unresolved_gap_sites"));

        let many = vec![resolved("a::b", "unresolved"); GAP_SITE_LIMIT + 5];
        fact.graph.resolved_dependencies = many;
        let (count, sites) = gap_sites(root, std::slice::from_ref(&fact));
        assert_eq!((count, sites.len()), (GAP_SITE_LIMIT + 5, GAP_SITE_LIMIT));
        let first = format!("the first {GAP_SITE_LIMIT} sites");
        assert!(reason(count).contains(&first), "{}", reason(count));
    }
}

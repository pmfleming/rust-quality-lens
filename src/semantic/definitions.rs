//! Navigation is not ownership: unindexed local/build output must stay unknown.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::facts::{DependencyReferenceFact, FileFacts, ResolvedDependencyFact};

use super::{
    DefinitionLocation, absolute_path, canonical_key, normalize_slashes, unresolved, uri_path,
};

/// The measured modules by canonical path, the local roots, and what this
/// run has already looked up: each definition URI's path and canonical key,
/// and the lines of each definition file read.
#[derive(Default)]
pub(super) struct DefinitionIndex {
    pub(super) modules: BTreeMap<String, (String, String)>,
    local_roots: BTreeSet<PathBuf>,
    target_root: Option<PathBuf>,
    targets: HashMap<String, Option<(PathBuf, String)>>,
    lines: HashMap<String, Option<Vec<String>>>,
}

impl DefinitionIndex {
    pub(super) fn new(config: &LensConfig, facts: &[FileFacts]) -> Self {
        Self {
            modules: facts
                .iter()
                .map(|fact| {
                    (
                        canonical_key(absolute_path(config, &fact.path)),
                        (fact.module_id.clone(), fact.module_key.clone()),
                    )
                })
                .collect(),
            local_roots: local_roots(config),
            target_root: Some(PathBuf::from(canonical_key(config.target_directory()))),
            ..Self::default()
        }
    }

    /// The path `uri` names and its canonical key, looked up once per run.
    fn target(&mut self, uri: &str) -> Option<(PathBuf, String)> {
        let target = self.targets.entry(uri.to_string()).or_insert_with(|| {
            let path = uri_path(uri)?;
            let key = canonical_key(&path);
            Some((path, key))
        });
        target.clone()
    }

    fn unmapped_status(&self, canonical: &str) -> Option<&'static str> {
        let path = Path::new(canonical);
        if self
            .target_root
            .as_ref()
            .is_some_and(|root| path.starts_with(root))
        {
            // Cargo's target directory can also contain dependency build output.
            // Its directory name alone cannot establish a local or external owner.
            Some("unmapped_generated_definition")
        } else if self.local_roots.iter().any(|root| path.starts_with(root)) {
            Some("unindexed_project_definition")
        } else {
            None
        }
    }

    fn rank(&mut self, location: &DefinitionLocation) -> u8 {
        match self.target(&location.uri) {
            Some((_, key)) if self.modules.contains_key(&key) => 0,
            Some((_, key)) if self.unmapped_status(&key).is_none() => 2,
            _ => 1,
        }
    }

    /// The symbol a reference to a local definition at `location` names:
    /// the identifier there, unless the analyzer named several locations.
    /// Each file is read once per run.
    fn local_symbol(
        &mut self,
        reference: &DependencyReferenceFact,
        location: &DefinitionLocation,
        (path, key): (&Path, &str),
        multiple: bool,
    ) -> String {
        let identifier = if multiple {
            None
        } else {
            let lines = self.lines.entry(key.to_string()).or_insert_with(|| {
                let contents = fs::read_to_string(path).ok()?;
                Some(contents.lines().map(str::to_string).collect())
            });
            let line = lines.as_ref().and_then(|lines| lines.get(location.line));
            line.and_then(|line| identifier_in(line, location.character))
        };
        identifier.unwrap_or_else(|| reference_symbol(&reference.raw_path))
    }
}

pub(super) fn resolved_definitions(
    reference: &DependencyReferenceFact,
    locations: Vec<DefinitionLocation>,
    index: &mut DefinitionIndex,
) -> ResolvedDependencyFact {
    // Prefer a known authored origin over the generator. An unmapped expansion
    // is still stronger evidence of uncertainty than an external generator path.
    let multiple = locations.len() > 1;
    let Some(location) = locations
        .into_iter()
        .min_by_key(|location| index.rank(location))
    else {
        return unresolved(reference, "unresolved");
    };
    let Some((path, key)) = index.target(&location.uri) else {
        return unresolved(reference, "unmapped_generated_definition");
    };
    let (status, target_module_id, target_module_key, symbol_identity) =
        match index.modules.get(&key).cloned() {
            Some((module_id, module_key)) => {
                let identity = if names_module(&location) {
                    module_id.clone()
                } else {
                    let symbol = index.local_symbol(reference, &location, (&path, &key), multiple);
                    format!("{module_id}::{symbol}")
                };
                let local = "resolved_local";
                (local, Some(module_id), Some(module_key), Some(identity))
            }
            None => {
                let status = index.unmapped_status(&key).unwrap_or("resolved_external");
                (status, None, None, None)
            }
        };
    ResolvedDependencyFact {
        raw_path: reference.raw_path.clone(),
        line: reference.line,
        column: reference.column,
        status: status.to_string(),
        backend: "rust_analyzer".to_string(),
        target_path: Some(normalize_slashes(path)),
        target_module_id,
        target_module_key,
        symbol_identity,
    }
}

/// The canonical project root and the roots of the configuration's local
/// Cargo packages: definitions under them belong to the project.
pub(super) fn local_roots(config: &LensConfig) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::from([PathBuf::from(canonical_key(&config.project_root))]);
    if let Some(metadata) = &config.cargo_metadata {
        roots.extend(
            metadata["packages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|package| package["source"].is_null())
                .filter_map(|package| Path::new(package["manifest_path"].as_str()?).parent())
                .map(|root| PathBuf::from(canonical_key(root))),
        );
    }
    roots
}

/// Whether a definition at `location` is a module file itself: the analyzer
/// places a module at the start of its file, where no item's name can be.
/// A reference to a module depends on that module, whatever the file's
/// first word is.
fn names_module(location: &DefinitionLocation) -> bool {
    location.line == 0 && location.character == 0
}

/// The last segment of a reference's path, the symbol it names.
fn reference_symbol(raw: &str) -> String {
    raw.trim_end_matches("::*")
        .trim_end_matches("::self")
        .rsplit("::")
        .next()
        .unwrap_or(raw)
        .to_string()
}

/// The identifier around UTF-16 `character` of `line`, if any.
fn identifier_in(line: &str, character: usize) -> Option<String> {
    let byte = utf16_column_to_byte(line, character);
    let bytes = line.as_bytes();
    let mut start = byte.min(bytes.len());
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = byte.min(bytes.len());
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    (start < end).then(|| line[start..end].to_string())
}

fn utf16_column_to_byte(line: &str, column: usize) -> usize {
    let mut units = 0;
    for (byte, character) in line.char_indices() {
        if units >= column {
            return byte;
        }
        units += character.len_utf16();
    }
    line.len()
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::{DefinitionIndex, identifier_in, resolved_definitions, utf16_column_to_byte};
    use crate::config::LensConfig;
    use crate::facts::{DependencyReferenceFact, FileFacts};
    use crate::semantic::{DefinitionLocation, ResolutionCounts, file_uri};
    use anyhow::Context;
    use serde_json::json;
    use std::fs;

    #[test]
    fn unindexed_project_and_relocated_build_files_are_not_external() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let sibling = root.path().join("sibling");
        let target = root.path().join("shared-target");
        let mut config = LensConfig::test_config("project", &project);
        config.cargo_metadata = Some(json!({
            "target_directory": target,
            "packages": [{"manifest_path": sibling.join("Cargo.toml"), "source": null}]
        }));
        let mut index = DefinitionIndex::new(&config, &[]);
        let reference = DependencyReferenceFact {
            raw_path: "Alias".into(),
            line: 1,
            column: 0,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        };
        let cases = [
            (
                project.join("src/omitted.rs"),
                "unindexed_project_definition",
            ),
            (
                sibling.join("src/omitted.rs"),
                "unindexed_project_definition",
            ),
            (
                target.join("debug/build/package-hash/out/config.rs"),
                "unmapped_generated_definition",
            ),
            (
                root.path().join("project-other/src/lib.rs"),
                "resolved_external",
            ),
        ];
        for (path, status) in cases {
            fs::create_dir_all(path.parent().context("fixture path has a parent")?)?;
            fs::write(&path, "pub const VALUE: u32 = 1;")?;
            let location = DefinitionLocation {
                uri: file_uri(&path),
                line: 0,
                character: 10,
            };
            let resolved = resolved_definitions(&reference, vec![location], &mut index);
            assert_eq!(resolved.status, status);
            assert_eq!(resolved.target_path.as_deref(), path.to_str());
            assert!(resolved.target_module_id.is_none());
            let mut counts = ResolutionCounts::default();
            counts.record(&resolved);
            assert_eq!(
                counts.unresolved,
                usize::from(status != "resolved_external")
            );
            if status != "resolved_external" {
                assert_eq!(counts.unresolved_by_status[status], 1);
            }
        }
        Ok(())
    }

    /// A local definition's symbol is the identifier at its UTF-16 column,
    /// read from a copy of the file kept for the run; an external
    /// definition's file is not read at all.
    #[test]
    fn local_symbols_come_from_one_read_per_file_and_external_files_are_not_read()
    -> anyhow::Result<()> {
        assert_eq!(utf16_column_to_byte("a🦀b", 3), 5);
        assert_eq!(identifier_in("let 🦀x = 1;", 6).as_deref(), Some("x"));
        let root = tempfile::tempdir()?;
        let source = root.path().join("project/src/lib.rs");
        let external = root.path().join("registry/lib.rs");
        for path in [&source, &external] {
            fs::create_dir_all(path.parent().context("fixture path has a parent")?)?;
            fs::write(path, "pub fn first() {}\npub fn 🦀_second() {}\n")?;
        }
        let config = LensConfig::test_config("project", &root.path().join("project"));
        let facts = [FileFacts::test_fact(&source.to_string_lossy(), "lib")];
        let mut index = DefinitionIndex::new(&config, &facts);
        let reference = DependencyReferenceFact {
            raw_path: "crate::fallback".into(),
            line: 1,
            column: 0,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        };
        let mut symbol = |path: &std::path::Path, line, character| {
            let location = DefinitionLocation {
                uri: file_uri(path),
                line,
                character,
            };
            resolved_definitions(&reference, vec![location], &mut index).symbol_identity
        };
        assert_eq!(
            symbol(&source, 0, 7).as_deref(),
            Some("test::shared::lib::first")
        );
        // The start of a file is the module itself, not the file's first word.
        assert_eq!(symbol(&source, 0, 0).as_deref(), Some("test::shared::lib"));
        fs::write(&source, "")?;
        assert_eq!(
            symbol(&source, 1, 9).as_deref(),
            Some("test::shared::lib::_second")
        );
        assert_eq!(
            symbol(&source, 9, 0).as_deref(),
            Some("test::shared::lib::fallback")
        );
        assert!(symbol(&external, 0, 7).is_none());
        assert_eq!(index.lines.len(), 1, "only the local file was read");
        Ok(())
    }

    #[test]
    fn indexed_origin_wins_but_unknown_build_output_never_uses_external_generator()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let project = root.path().join("project");
        let source = project.join("src/lib.rs");
        let generated = project.join("target/debug/build/pkg/out/config.rs");
        let external = root.path().join("registry/generator.rs");
        for path in [&source, &generated, &external] {
            fs::create_dir_all(path.parent().context("fixture path has a parent")?)?;
            fs::write(path, "include!(\"config.rs\");")?;
        }
        let config = LensConfig::test_config("project", &project);
        let mut index = DefinitionIndex::new(
            &config,
            &[FileFacts::test_fact(&source.to_string_lossy(), "lib")],
        );
        let reference = DependencyReferenceFact {
            raw_path: "crate::VALUE".into(),
            line: 1,
            column: 0,
            cfg: None,
            inline_module: String::new(),
            inactive: None,
        };
        for reversed in [false, true] {
            let mut locations = vec![&external, &generated];
            if reversed {
                locations.reverse();
            }
            let locations = locations
                .into_iter()
                .map(|path| DefinitionLocation {
                    uri: file_uri(path),
                    line: 0,
                    character: 1,
                })
                .collect::<Vec<_>>();
            let result = resolved_definitions(&reference, locations, &mut index);
            assert_eq!(result.status, "unmapped_generated_definition");
            let locations = [&generated, &source, &external]
                .into_iter()
                .map(|path| DefinitionLocation {
                    uri: file_uri(path),
                    line: 0,
                    character: 1,
                })
                .collect();
            let result = resolved_definitions(&reference, locations, &mut index);
            assert_eq!(result.status, "resolved_local");
            assert_eq!(
                result.symbol_identity.as_deref(),
                Some("test::shared::lib::VALUE")
            );
        }
        Ok(())
    }
}

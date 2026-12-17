use anyhow::{Context, Result, anyhow};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use tempfile::NamedTempFile;

use crate::config::LensConfig;
use crate::facts::{AstCloneFact, FileFacts};
use crate::util::{absolutize, canonical_or_original, normalize_slashes};

mod classes;
mod instrumented;
mod stamp;
mod targets;
pub(crate) use classes::CodeClass;
pub(super) use targets::cargo_targets;
use targets::{CargoTarget, CargoTargets, target_metadata};

type BinaryCache = HashMap<(PathBuf, String), PathBuf>;
static HELPER_BINARIES: OnceLock<Mutex<BinaryCache>> = OnceLock::new();

/// Rust facts from the helper, kept by the path string it was given, so one
/// helper pass can serve several file sets. A file's record depends only on
/// the file, the crate roots and the source roots, never on the other files
/// in the pass.
pub(super) struct Extraction<'a> {
    config: &'a LensConfig,
    targets: &'a CargoTargets,
    roots: Vec<PathBuf>,
    raw: HashMap<String, FileFacts>,
}

impl<'a> Extraction<'a> {
    pub(super) fn new(config: &'a LensConfig, targets: &'a CargoTargets) -> Self {
        let roots = targets.targets.iter().map(|target| target.src_path.clone());
        Self {
            config,
            targets,
            roots: roots.collect(),
            raw: HashMap::new(),
        }
    }

    /// Runs the helper once over the files not extracted yet.
    pub(super) fn extract(&mut self, files: &[PathBuf]) -> Result<()> {
        let mut pending = HashSet::new();
        let missing = files
            .iter()
            .filter(|file| {
                let key = normalize_slashes(file);
                !self.raw.contains_key(&key) && pending.insert(key)
            })
            .cloned()
            .collect::<Vec<_>>();
        let label = "Rust fact extraction";
        let facts: Vec<FileFacts> =
            helper_json_for_files(self.config, &missing, "rust_facts", label, &self.roots)?;
        anyhow::ensure!(
            facts.len() == missing.len(),
            "rust_facts returned {} records for {} files",
            facts.len(),
            missing.len()
        );
        let keys = missing.iter().map(normalize_slashes);
        self.raw.extend(keys.zip(facts));
        Ok(())
    }

    /// The source facts, from one helper pass that also parses the
    /// correctness candidates the sources do not already hold, named as the
    /// correctness set will name them. Each set is annotated on its own.
    pub(super) fn source_facts(
        &mut self,
        source_files: &[PathBuf],
        candidates: &[String],
    ) -> Result<Vec<FileFacts>> {
        let roots = self.config.source_roots.iter().chain(candidates).cloned();
        let files = crate::util::iter_rust_files(&roots.collect::<Vec<_>>());
        let mut extracting = crate::runs::phase("source-facts");
        extracting.detail(format!("{} files", files.len()));
        self.extract(&files)?;
        self.annotated(source_files)
    }

    /// The facts of `files`, in order, annotated as one set; extracts any
    /// file not extracted yet.
    pub(super) fn annotated(&mut self, files: &[PathBuf]) -> Result<Vec<FileFacts>> {
        self.extract(files)?;
        let facts = files
            .iter()
            .map(|file| {
                let fact = self.raw.get(&normalize_slashes(file));
                fact.cloned()
                    .context("extracted Rust facts are missing a file")
            })
            .collect::<Result<Vec<_>>>()?;
        let mut annotating = crate::runs::phase("facts-annotate");
        annotating.detail(format!("{} files", facts.len()));
        Ok(annotate(self.config, facts, self.targets))
    }
}

/// Cargo target identity, documentation scope, test-module findings and
/// code classes, which depend on every file of the set.
fn annotate(
    config: &LensConfig,
    mut facts: Vec<FileFacts>,
    targets: &CargoTargets,
) -> Vec<FileFacts> {
    let paths = DocumentationPaths::new(&facts);
    for (fact, path) in facts.iter_mut().zip(&paths.facts) {
        let metadata = target_metadata(config, &fact.path, targets);
        fact.target_kind = metadata.target_kind;
        fact.entrypoint_kind = metadata.entrypoint_kind;
        fact.is_entrypoint = fact.entrypoint_kind.is_some();
        fact.is_crate_root = matches!(
            fact.target_kind.as_str(),
            "lib" | "bin" | "test" | "bench" | "example"
        );
        fact.package_name = metadata.package_name;
        fact.target_name = metadata.target_name;
        fact.module_id = format!(
            "{}::{}::{}",
            fact.package_name, fact.target_name, fact.module_key
        );
        fact.identity_backend = metadata.identity_backend;
        documentation_target_scope(fact, &targets.documentation_roots(path));
    }
    mark_documentation_scopes(&mut facts, &paths);
    mark_test_module_findings(&mut facts);
    classes::mark(&config.project_root, &mut facts, &paths);
    facts
}

fn documentation_target_scope(fact: &mut FileFacts, roots: &[&CargoTarget]) {
    fact.is_crate_root = roots.iter().any(|target| {
        matches!(
            target.kind.as_str(),
            "lib" | "bin" | "test" | "bench" | "example"
        )
    });
    fact.graph.documentation_cargo_roots = roots.iter().map(|target| serde_json::json!({"package_name": target.package_name,
        "target_name": target.target_name, "kind": target.kind, "identity_backend": target.identity_backend})).collect();
    let production = roots
        .iter()
        .any(|target| matches!(target.kind.as_str(), "lib" | "bin"));
    let only_tests = !roots.is_empty()
        && roots.iter().all(|target| {
            matches!(target.kind.as_str(), "test" | "bench" | "example")
                && target.identity_backend == "cargo_metadata"
        });
    fact.graph.documentation_test_scope |= !production && only_tests;
    if roots
        .iter()
        .any(|target| target.package_name != fact.package_name)
    {
        fact.graph.documentation_scope_unknown = true;
        fact.graph
            .documentation_limitations
            .push("shared source root has multiple Cargo package owners".into());
        fact.graph
            .documentation_production_limitations
            .push("shared source root has multiple Cargo package owners".into());
    }
}

/// The documentation path of every fact and of every module file it mounts,
/// canonicalised once; positions follow the facts and their `module_files`.
struct DocumentationPaths {
    facts: Vec<String>,
    modules: Vec<Vec<String>>,
}

impl DocumentationPaths {
    fn new(facts: &[FileFacts]) -> Self {
        let modules = |fact: &FileFacts| {
            let files = fact.graph.module_files.iter();
            files
                .map(|module| documentation_path(&module.path))
                .collect()
        };
        Self {
            facts: facts
                .iter()
                .map(|fact| documentation_path(&fact.path))
                .collect(),
            modules: facts.iter().map(modules).collect(),
        }
    }

    /// Each fact with its own path and its module files paired with theirs.
    fn mounts<'s, 'f>(
        &'s self,
        facts: &'f [FileFacts],
    ) -> impl Iterator<Item = (&'f FileFacts, &'s str, &'s [String])> {
        let paths = self.facts.iter().zip(&self.modules);
        facts
            .iter()
            .zip(paths)
            .map(|(fact, (path, modules))| (fact, path.as_str(), modules.as_slice()))
    }
}

fn mark_documentation_scopes(facts: &mut [FileFacts], paths: &DocumentationPaths) {
    let tests = documentation_paths(
        facts,
        paths,
        |fact| fact.graph.documentation_test_scope,
        |module| module.documentation_test_scope,
    );
    let mounts = ambiguous_documentation_mounts(facts, paths, &tests);
    for (fact, path) in facts.iter_mut().zip(&paths.facts) {
        fact.graph.documentation_mount_ambiguous |= mounts.contains(path.as_str());
    }
    let ambiguous = documentation_paths(
        facts,
        paths,
        |fact| fact.graph.documentation_mount_ambiguous,
        |_| false,
    );
    let hidden = documentation_paths(
        facts,
        paths,
        |fact| fact.graph.documentation_hidden,
        |module| module.documentation_hidden,
    );
    let unknown = documentation_paths(
        facts,
        paths,
        |fact| fact.graph.documentation_scope_unknown,
        |module| module.documentation_scope_unknown,
    );
    for (fact, path) in facts.iter_mut().zip(&paths.facts) {
        let path = path.as_str();
        fact.graph.documentation_hidden |= hidden.contains(path);
        fact.graph.documentation_mount_ambiguous |= ambiguous.contains(path);
        fact.graph.documentation_test_scope |= tests.contains(path);
        if (unknown.contains(path) || fact.graph.documentation_mount_ambiguous)
            && !fact.graph.documentation_scope_unknown
        {
            fact.graph.documentation_scope_unknown = true;
            let reason = if fact.graph.documentation_mount_ambiguous {
                "source file has aliased module/Cargo mounts; contextual documentation scope is unknown"
            } else {
                "ancestor documentation/cfg/attribute scope is unknown"
            };
            fact.graph.documentation_limitations.push(reason.into());
            fact.graph
                .documentation_production_limitations
                .push(reason.into());
        }
    }
}
fn documentation_path(path: &str) -> String {
    normalize_slashes(canonical_or_original(&absolutize(path)))
}
/// Files mounted more than once (as a Cargo root or a module), unless every
/// mount is test-only: then the file is test code whichever mount compiles it.
fn ambiguous_documentation_mounts<'a>(
    facts: &[FileFacts],
    paths: &'a DocumentationPaths,
    tests: &BTreeSet<&str>,
) -> BTreeSet<&'a str> {
    // Path -> (mount count, whether every mount is test-only).
    let mut mounts = BTreeMap::<&str, (usize, bool)>::new();
    let mut mount = |path: &'a str, test_only: bool| {
        let entry = mounts.entry(path).or_insert((0, true));
        *entry = (entry.0 + 1, entry.1 && test_only);
    };
    for (fact, path, modules) in paths.mounts(facts) {
        if !fact.graph.documentation_cargo_roots.is_empty() {
            mount(path, fact.graph.documentation_test_scope);
        }
        let parent_test = tests.contains(path);
        for (module, module_path) in fact.graph.module_files.iter().zip(modules) {
            mount(module_path, parent_test || module.documentation_test_scope);
        }
    }
    mounts
        .into_iter()
        .filter(|(_, (count, test_only))| *count > 1 && !test_only)
        .map(|(path, _)| path)
        .collect()
}

/// Paths of the facts that satisfy `root`, closed over the module files that
/// satisfy `link` or are mounted by a file already in the set.
fn documentation_paths<'a>(
    facts: &[FileFacts],
    paths: &'a DocumentationPaths,
    root: fn(&FileFacts) -> bool,
    link: fn(&crate::facts::ModuleFileFact) -> bool,
) -> BTreeSet<&'a str> {
    let roots = paths
        .mounts(facts)
        .filter(|(fact, _, _)| root(fact))
        .map(|(_, path, _)| path)
        .collect::<BTreeSet<_>>();
    crate::util::closure(roots, |found| {
        paths
            .mounts(facts)
            .flat_map(|(fact, path, modules)| {
                let parent = found.contains(path);
                let files = fact.graph.module_files.iter().zip(modules);
                files
                    .filter(move |(module, _)| parent || link(module))
                    .map(|(_, module_path)| module_path.as_str())
            })
            .collect()
    })
}

/// Marks the quality findings of files in a test module of their package, or
/// in a module below one, as test code.
fn mark_test_module_findings(facts: &mut [FileFacts]) {
    let mut test_modules = HashMap::<String, HashSet<String>>::new();
    for fact in facts.iter() {
        let files = fact.graph.module_files.iter();
        let tests = files.filter(|module| module.test_code);
        let modules = test_modules.entry(fact.package_name.clone()).or_default();
        modules.extend(tests.map(|module| module.module_key.clone()));
    }
    for fact in facts {
        let Some(modules) = test_modules.get(&fact.package_name) else {
            continue;
        };
        if module_and_ancestors(&fact.module_key).any(|module| modules.contains(module)) {
            for finding in &mut fact.items.quality_findings {
                finding.test_code = true;
            }
        }
    }
}

/// `key` and every prefix of it that is followed by `::`.
fn module_and_ancestors(key: &str) -> impl Iterator<Item = &str> {
    let ancestors = (0..key.len())
        .filter(|&end| key.is_char_boundary(end) && key[end..].starts_with("::"))
        .map(|end| &key[..end]);
    std::iter::once(key).chain(ancestors)
}

pub(crate) fn ast_clone_facts_for_files(
    config: &LensConfig,
    files: &[PathBuf],
) -> Result<Vec<AstCloneFact>> {
    helper_json_for_files(config, files, "ast_hasher", "AST clone extraction", &[])
}

/// Fewest files worth a helper process of their own.
const MIN_HELPER_CHUNK: usize = 64;

/// Files per helper process: one process per `MIN_HELPER_CHUNK` files, at
/// most one per core.
fn helper_chunk_size(files: usize, cores: usize) -> usize {
    let processes = (files / MIN_HELPER_CHUNK).clamp(1, cores.max(1));
    files.div_ceil(processes)
}

/// Runs `bin` over `files` split across concurrent helper processes; their
/// outputs are concatenated in file order.
fn helper_json_for_files<T: serde::de::DeserializeOwned + Send>(
    config: &LensConfig,
    files: &[PathBuf],
    bin: &str,
    label: &str,
    crate_roots: &[PathBuf],
) -> Result<Vec<T>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let helper = helper_binary(config, bin)?;
    // Keep the file alive until the helpers exit. Cargo metadata can include enough
    // dependency targets to exceed the OS limit for a single environment value.
    let crate_roots_file = if bin == "rust_facts" {
        let mut roots = NamedTempFile::new()?;
        serde_json::to_writer(&mut roots, crate_roots)?;
        Some(roots)
    } else {
        None
    };
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let chunks = files.chunks(helper_chunk_size(files.len(), cores));
    let outputs = std::thread::scope(|scope| {
        let (helper, roots) = (&helper, crate_roots_file.as_ref());
        let runs = chunks
            .map(|chunk| scope.spawn(move || run_helper(config, helper, chunk, roots, label)))
            .collect::<Vec<_>>();
        let joined = runs.into_iter().map(|run| {
            run.join()
                .unwrap_or_else(|_| Err(anyhow!("{label} helper thread panicked")))
        });
        joined.collect::<Result<Vec<Vec<T>>>>()
    })?;
    Ok(outputs.into_iter().flatten().collect())
}

fn run_helper<T: serde::de::DeserializeOwned>(
    config: &LensConfig,
    helper: &Path,
    files: &[PathBuf],
    crate_roots: Option<&NamedTempFile>,
    label: &str,
) -> Result<Vec<T>> {
    let mut paths = NamedTempFile::new()?;
    let list = files.iter().map(|file| normalize_slashes(file) + "\n");
    paths.write_all(list.collect::<String>().as_bytes())?;
    let mut command = Command::new(helper);
    command.arg(paths.path()).current_dir(&config.project_root);
    if let Some(roots) = crate_roots {
        command
            .env("RQLENS_CRATE_ROOTS_FILE", roots.path())
            .env_remove("RQLENS_CRATE_ROOTS");
        command.env(
            "RQLENS_SOURCE_ROOTS",
            env::join_paths(config.source_roots.iter().map(PathBuf::from))?,
        );
    }
    let output = crate::command_runner::checked_output(
        &mut command,
        std::time::Duration::from_secs(config.verification.timeout_seconds),
    )
    .with_context(|| format!("running {label} helper {}", helper.display()))?;
    let mut decoding = crate::runs::phase("helper-decode");
    decoding.detail(helper.file_stem().unwrap_or_default().to_string_lossy());
    Ok(serde_json::from_str(&output.stdout)?)
}

fn helper_binary(config: &LensConfig, bin: &str) -> Result<PathBuf> {
    let manifest = canonical_or_original(&config.helper_manifest);
    let key = (manifest.clone(), bin.to_string());
    let cache = HELPER_BINARIES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(path) = cache
        .lock()
        .map_err(|_| anyhow!("helper binary cache is poisoned"))?
        .get(&key)
        .cloned()
    {
        return Ok(path);
    }

    let place = instrumented::Place::current();
    let digest = manifest_digest(&manifest);
    let target = place.target_dir(&digest);
    let binary = target
        .join("release")
        .join(format!("{bin}{}", env::consts::EXE_SUFFIX));
    if !current(config, &manifest, bin, &binary) {
        let inputs = stamp::BuildInputs::of(config, &manifest, bin);
        let mut building = crate::runs::phase("helper-build");
        building.detail(bin);
        build_helper(config, &manifest, bin, &target)?;
        drop(building);
        // Stamp only a build whose inputs did not change while it ran.
        if let Some(inputs) = inputs
            && stamp::BuildInputs::of(config, &manifest, bin).as_ref() == Some(&inputs)
        {
            inputs.stamp(&binary);
        }
    }
    if !binary.exists() {
        return Err(anyhow!(
            "helper binary {bin} was built but not found at {}",
            binary.display()
        ));
    }
    place
        .publish(&digest, &binary)
        .with_context(|| format!("linking helper {bin} for the coverage report"))?;

    cache
        .lock()
        .map_err(|_| anyhow!("helper binary cache is poisoned"))?
        .insert(key, binary.clone());
    Ok(binary)
}

/// Whether `binary` is a build of `bin` from `manifest` as its inputs are
/// now, as its stamp records, so that Cargo need not be asked.
fn current(config: &LensConfig, manifest: &Path, bin: &str, binary: &Path) -> bool {
    let mut checking = crate::runs::phase("helper-stamp");
    let inputs = stamp::BuildInputs::of(config, manifest, bin);
    let current = inputs.is_some_and(|inputs| inputs.built(binary));
    checking.detail(format!(
        "{bin}: {}",
        if current { "current" } else { "build" }
    ));
    current
}

/// Builds `bin` optimised. `--release` rather than a profile setting, so the
/// checkout, the generated manifest of installs and a configured
/// `helper_manifest` all get the same optimised build from their own target
/// directory, whatever their development profile says.
fn build_helper(config: &LensConfig, manifest: &Path, bin: &str, target: &Path) -> Result<()> {
    crate::command_runner::checked_output(
        Command::new("cargo")
            .args(["build", "--release", "--quiet", "--manifest-path"])
            .arg(manifest)
            .args(["--locked", "--bin", bin, "--target-dir"])
            .arg(target)
            .current_dir(&config.project_root),
        std::time::Duration::from_secs(config.verification.timeout_seconds),
    )
    .with_context(|| format!("building helper binary {bin}"))?;
    Ok(())
}

// Ordinary project builds can contain same-named helper executables from another
// checkout. Keep each manifest's Cargo cache and executable paths isolated.
fn manifest_digest(manifest: &Path) -> String {
    crate::util::stable_hash(&normalize_slashes(canonical_or_original(manifest)))
}

/// Where helpers from `manifest` are built: in the cache, or inside a
/// coverage run in that run's target directory ([`instrumented`]).
#[cfg(test)]
fn helper_target_dir(manifest: &Path) -> PathBuf {
    instrumented::Place::current().target_dir(&manifest_digest(manifest))
}

#[cfg(test)]
mod tests;

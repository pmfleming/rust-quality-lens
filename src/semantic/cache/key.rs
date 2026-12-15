//! The cache key: what rust-analyzer's answers, and rqlens's reading of
//! them, depend on, with paths inside the project written relative to it.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::LensConfig;
use crate::facts::{DependencyReferenceFact, FileFacts};
use crate::fingerprint::InputFiles;
use crate::util::{FNV_SEED, canonical_key, fnv1a, normalize_slashes, stable_hash};

/// Version of the key and entry format; a change makes every entry a miss.
pub(super) const FORMAT: u64 = 20;

/// What the key is made of besides the configuration and the facts: what
/// the input snapshot read, and what resolution would send the analyzer.
pub(in crate::semantic) struct Inputs<'a> {
    /// The snapshot's source digest, when every source was read.
    pub(in crate::semantic) sources: Option<&'a str>,
    /// The snapshot's digest of each input file.
    pub(in crate::semantic) files: &'a InputFiles,
    /// The snapshot's toolchain versions.
    pub(in crate::semantic) toolchain: Value,
    pub(in crate::semantic) analyzer_version: Option<&'a str>,
    /// The settings sent to the analyzer, without linked projects.
    pub(in crate::semantic) settings: Value,
    /// The Cargo projects linked when Cargo loads the project.
    pub(in crate::semantic) projects: BTreeSet<String>,
    /// The roots under which a definition belongs to the project.
    pub(in crate::semantic) local_roots: BTreeSet<PathBuf>,
}

/// The key of one resolution: its entry's name, a second digest that a
/// restored entry must also match, and how paths are written.
pub(in crate::semantic) struct Key {
    /// Groups the entries of one project for eviction: its package names.
    pub(super) tag: String,
    pub(super) digest: String,
    pub(super) check: String,
    pub(super) places: Places,
    /// Absolute roots the key covers: a stored absolute path under none of
    /// them binds the entry to this checkout.
    pub(super) covered: Vec<PathBuf>,
}

/// Writes a path relative to the project root when inside it, so that a
/// checkout of the same content at another path has the same key and its
/// entry restores there.
pub(super) struct Places {
    raw: PathBuf,
    pub(super) canonical: PathBuf,
}

impl Places {
    fn new(root: &Path) -> Self {
        Self {
            raw: root.to_path_buf(),
            canonical: PathBuf::from(canonical_key(root)),
        }
    }

    /// `c:` and the path below the canonical root, `r:` and the path below
    /// the root as configured, or `a:` and the absolute path.
    pub(super) fn place(&self, path: &Path) -> String {
        if let Ok(rest) = path.strip_prefix(&self.canonical) {
            return format!("c:{}", normalize_slashes(rest));
        }
        if let Ok(rest) = path.strip_prefix(&self.raw) {
            return format!("r:{}", normalize_slashes(rest));
        }
        format!("a:{}", normalize_slashes(path))
    }

    /// The path [`Self::place`] wrote, in this checkout.
    pub(super) fn restore(&self, placed: &str) -> Option<String> {
        let (kind, rest) = placed.split_at_checked(2)?;
        let below = |root: &Path| normalize_slashes(root.join(rest));
        match kind {
            "c:" => Some(below(&self.canonical)),
            "r:" => Some(below(&self.raw)),
            "a:" => Some(rest.to_string()),
            _ => None,
        }
    }
}

/// The key of resolving `candidates` of `facts` on `inputs`, or `None` when
/// an input is unknown: a source that could not be read, the analyzer
/// version or the sysroot.
pub(in crate::semantic) fn key(
    config: &LensConfig,
    inputs: Inputs<'_>,
    facts: &[FileFacts],
    candidates: &[Vec<DependencyReferenceFact>],
) -> Option<Key> {
    inputs.sources?;
    let Surroundings {
        mut material,
        places,
        homes,
    } = surroundings(
        config,
        inputs.toolchain,
        inputs.analyzer_version,
        inputs.settings,
    )?;
    let projects = inputs.projects.iter().map(Path::new);
    let local_roots = inputs.local_roots.iter().map(PathBuf::as_path);
    material.extend([
        ("projects".into(), json!(placed(&places, projects))),
        ("local_roots".into(), json!(placed(&places, local_roots))),
        ("files".into(), json!(files(config, inputs.files, &places)?)),
        (
            "facts".into(),
            json!(fact_material(config, facts, candidates, &places)),
        ),
    ]);
    let text = Value::Object(material).to_string();
    let reversed = text.bytes().rev().collect::<Vec<_>>();
    let mut covered = homes.roots();
    covered.extend(absolute_roots(config));
    Some(Key {
        tag: tag(facts),
        digest: stable_hash(&text),
        check: format!("{:016x}", fnv1a(FNV_SEED, &reversed)),
        places,
        covered,
    })
}

/// What a resolution depends on besides the measured project's files and
/// facts, as key material, with where paths are written from.
struct Surroundings {
    material: serde_json::Map<String, Value>,
    places: Places,
    homes: Homes,
}

/// The analyzer and its executable, the toolchain and sysroot, the `CARGO*`
/// and `RUST*` environment, the Cargo home and the Cargo configuration
/// outside the project, the analyzer settings and the target directory;
/// `None` when the analyzer version or the sysroot is unknown.
fn surroundings(
    config: &LensConfig,
    toolchain: Value,
    analyzer_version: Option<&str>,
    settings: Value,
) -> Option<Surroundings> {
    let places = Places::new(&config.project_root);
    let sysroot = crate::toolchain::sysroot(&config.project_root)?;
    let environment = environment();
    let homes = Homes::new(&environment, &sysroot);
    let target_directory = canonical_key(config.target_directory());
    let material = json!({
        "format": FORMAT,
        "rqlens": env!("CARGO_PKG_VERSION"),
        "analyzer": analyzer_version?,
        "analyzer_executable": executable(&config.rust_analyzer),
        "toolchain": toolchain,
        "sysroot": sysroot,
        "environment": environment,
        "cargo_home": homes.cargo,
        "cargo_configuration": cargo_configuration(&places.canonical, &homes.cargo),
        "settings": settings,
        "target_directory": places.place(Path::new(&target_directory)),
    });
    let Value::Object(material) = material else {
        return None;
    };
    Some(Surroundings {
        material,
        places,
        homes,
    })
}

/// The digest of what resolutions in this project depend on outside its
/// files and facts ([`surroundings`]); `None` when it is not known.
pub(in crate::semantic) fn surroundings_digest(
    config: &LensConfig,
    toolchain: Value,
    analyzer_version: Option<&str>,
    settings: Value,
) -> Option<String> {
    let surroundings = surroundings(config, toolchain, analyzer_version, settings)?;
    Some(stable_hash(
        &Value::Object(surroundings.material).to_string(),
    ))
}

/// The file `program` runs, canonical: a wrapper there may set where the
/// analyzer finds the standard library's sources.
fn executable(program: &Path) -> Option<String> {
    if program.components().count() > 1 {
        return Some(canonical_key(program));
    }
    let path = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())?;
    Some(canonical_key(found))
}

/// Every variable of the environment rust-analyzer inherits whose name
/// starts with `CARGO` or `RUST`: toolchain selection, flags, wrappers,
/// homes and the standard library source.
fn environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            let relevant = name.starts_with("CARGO") || name.starts_with("RUST");
            relevant.then(|| (name, value.to_string_lossy().into_owned()))
        })
        .collect()
}

/// Where Cargo and the toolchain keep the sources of dependencies and of
/// the standard library: definitions there are stored as absolute paths.
struct Homes {
    cargo: String,
    others: Vec<String>,
}

impl Homes {
    fn new(environment: &BTreeMap<String, String>, sysroot: &str) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let under_home = |name: &str| home.as_ref().map(|home| normalize_slashes(home.join(name)));
        let cargo = environment
            .get("CARGO_HOME")
            .cloned()
            .or_else(|| under_home(".cargo"))
            .unwrap_or_default();
        let rustup = environment
            .get("RUSTUP_HOME")
            .cloned()
            .or_else(|| under_home(".rustup"));
        let sources = environment.get("RUST_SRC_PATH").cloned();
        let library = Path::new(sysroot).join("lib/rustlib/src/rust/library");
        let library = Some(normalize_slashes(library));
        let mut others = [Some(sysroot.to_string()), rustup, sources, library]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        // Immutable package stores: a path there never changes content, and
        // the analyzer executable in the key fixes which one it reads.
        others.extend(["/nix/store", "/gnu/store"].map(str::to_string));
        Self { cargo, others }
    }

    fn roots(&self) -> Vec<PathBuf> {
        let roots = std::iter::once(&self.cargo).chain(&self.others);
        let roots = roots.filter(|root| !root.is_empty());
        roots
            .flat_map(|root| [PathBuf::from(root), PathBuf::from(canonical_key(root))])
            .collect()
    }
}

/// Cargo configuration files outside the project that Cargo reads for it:
/// in the directories above it and in the Cargo home, with their digests.
fn cargo_configuration(root: &Path, cargo_home: &str) -> Vec<(String, Option<u64>)> {
    let above = root
        .ancestors()
        .skip(1)
        .map(|directory| directory.join(".cargo"));
    let directories = above.chain(std::iter::once(PathBuf::from(cargo_home)));
    directories
        .flat_map(|directory| [directory.join("config"), directory.join("config.toml")])
        .filter(|path| path.is_file())
        .map(|path| {
            let digest = fs::read(&path).ok().map(|bytes| fnv1a(FNV_SEED, &bytes));
            (normalize_slashes(path), digest)
        })
        .collect()
}

fn placed<'a>(places: &Places, paths: impl Iterator<Item = &'a Path>) -> Vec<String> {
    paths.map(|path| places.place(path)).collect()
}

/// The roots whose Rust and Cargo files rust-analyzer loads: the project,
/// its source roots and every local package of the loaded workspaces.
fn workspace_roots(config: &LensConfig) -> Vec<PathBuf> {
    let packages = config.cargo_metadata.iter().chain(&config.source_metadata);
    let packages =
        packages.flat_map(|metadata| metadata["packages"].as_array().into_iter().flatten());
    let local = packages
        .filter(|package| package["source"].is_null())
        .filter_map(|package| Path::new(package["manifest_path"].as_str()?).parent())
        .map(Path::to_path_buf);
    let configured = config.source_roots.iter().map(PathBuf::from);
    std::iter::once(config.project_root.clone())
        .chain(configured)
        .chain(local)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Local package roots outside the project: their absolute paths are in
/// the key through the files under them.
fn absolute_roots(config: &LensConfig) -> Vec<PathBuf> {
    let roots = workspace_roots(config).into_iter();
    roots
        .filter(|root| !root.starts_with(&config.project_root))
        .flat_map(|root| [PathBuf::from(canonical_key(&root)), root])
        .chain(std::iter::once(PathBuf::from(canonical_key(
            config.target_directory(),
        ))))
        .collect()
}

/// The digest of every Rust source, manifest, lockfile, toolchain file and
/// Cargo configuration in the loaded workspaces, as the snapshot read them,
/// and of the declared generator inputs when build scripts and procedural
/// macros run. `None` when one could not be read.
fn files(config: &LensConfig, read: &InputFiles, places: &Places) -> Option<Vec<(String, u64)>> {
    let roots = workspace_roots(config);
    let generators = if config.identity_build_macros {
        config
            .fingerprint_inputs
            .iter()
            .map(PathBuf::from)
            .collect()
    } else {
        Vec::new()
    };
    let mut chosen = Vec::new();
    for (path, digest) in read {
        let rust = is_rust_input(path) && roots.iter().any(|root| path.starts_with(root));
        if rust || generators.iter().any(|input| path.starts_with(input)) {
            chosen.push((places.place(path), (*digest)?));
        }
    }
    chosen.sort();
    Some(chosen)
}

fn is_rust_input(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let in_cargo_directory = path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|directory| directory == ".cargo");
    path.extension().is_some_and(|extension| extension == "rs")
        || matches!(
            name,
            "Cargo.toml" | "Cargo.lock" | "rust-toolchain" | "rust-toolchain.toml"
        )
        || (in_cargo_directory && matches!(name, "config" | "config.toml"))
}

/// Each file's place and identity and the references asked about, in order.
fn fact_material(
    config: &LensConfig,
    facts: &[FileFacts],
    candidates: &[Vec<DependencyReferenceFact>],
    places: &Places,
) -> Vec<Value> {
    let references = |references: &Vec<DependencyReferenceFact>| -> Vec<Value> {
        let reference = |reference: &DependencyReferenceFact| {
            json!([reference.raw_path, reference.line, reference.column])
        };
        references.iter().map(reference).collect()
    };
    facts
        .iter()
        .zip(candidates)
        .map(|(fact, candidates)| {
            json!([
                places.place(&config.project_root.join(&fact.path)),
                fact.module_id,
                fact.module_key,
                fact.package_name,
                fact.target_name,
                fact.target_kind,
                references(candidates),
            ])
        })
        .collect()
}

/// The project's package names: the same in every checkout of it.
fn tag(facts: &[FileFacts]) -> String {
    let packages = facts.iter().map(|fact| fact.package_name.as_str());
    let packages = packages.collect::<BTreeSet<_>>();
    stable_hash(&packages.into_iter().collect::<Vec<_>>().join("\n"))
}

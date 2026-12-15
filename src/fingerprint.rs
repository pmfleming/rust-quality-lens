use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;

use crate::command_runner::{CommandRequest, CommandStatus, run, run_once};
use crate::config::LensConfig;
use crate::util::{FNV_SEED, absolutize, fnv1a, normalize_slashes, stable_hash};

pub(crate) fn project(config: &LensConfig) -> Value {
    let toolchain = crate::toolchain::snapshot(&config.project_root);
    project_with_toolchain(config, &toolchain, None).fingerprint
}

/// A project fingerprint and what else was learnt computing it.
pub(crate) struct Observed {
    pub(crate) fingerprint: Value,
    /// The digest of the source inputs alone, when every one was read.
    pub(crate) sources: Option<String>,
}

/// The project fingerprint for `toolchain`. With `files`, also records each
/// source and helper input file's own digest there.
pub(crate) fn project_with_toolchain(
    config: &LensConfig,
    toolchain: &crate::toolchain::ToolchainSnapshot,
    mut files: Option<&mut InputFiles>,
) -> Observed {
    let source = config.source_inputs(files.as_deref_mut());
    let helper = config.helper_fingerprint(files);
    let mut errors = [&source, &helper]
        .into_iter()
        .flat_map(|input| input["read_errors"].as_array().into_iter().flatten())
        .cloned()
        .collect::<Vec<_>>();
    let git = git_state(config, &mut errors);
    if toolchain.rustc_version.is_none() || toolchain.cargo_version.is_none() {
        errors.push(json!("active Rust toolchain version is unavailable"));
    }
    let compilation_context = crate::lint_profiles::execution_context(&config.project_root);
    errors.extend(
        compilation_context["read_errors"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned(),
    );
    let inputs = json!({
        "source": source["digest"],
        "helper": helper["digest"],
        "config": {"configuration": config, "compilation_execution_context": compilation_context},
        "git": git,
        "toolchain": toolchain,
        "generator_version": env!("CARGO_PKG_VERSION"),
        "design_review": config.design_review.as_ref().map(|review| crate::design_review::freshness(&config.project_root,review)),
        "semantic_rustdoc_version": rustdoc_version(config),
    });
    let fingerprint = json!({
        "algorithm": "fnv1a64-quality-inputs-v7",
        "digest": stable_hash(&inputs.to_string()),
        "file_count": source["file_count"],
        "read_errors": errors,
        "complete": errors.is_empty(),
        "source_digest": source["digest"],
        "helper_digest": helper["digest"],
        "config_digest": stable_hash(&inputs["config"].to_string()),
        "git": git,
        "toolchain": toolchain,
    });
    let sources = (source["complete"] == true)
        .then(|| source["digest"].as_str().map(str::to_string))
        .flatten();
    Observed {
        fingerprint,
        sources,
    }
}

fn rustdoc_version(config: &LensConfig) -> Option<String> {
    if config.verification.public_api_backend.as_deref() != Some("rustdoc-json-v1") {
        return None;
    }
    let program = std::env::var("RUSTDOC").unwrap_or_else(|_| "rustdoc".into());
    let arguments = vec!["--version".into(), "--verbose".into()];
    let mut request = CommandRequest::new(&program, &arguments, &config.project_root);
    request.timeout = Duration::from_secs(3);
    let outcome = run_once(request);
    (outcome.status == CommandStatus::Passed && outcome.completed())
        .then(|| outcome.stdout.trim().to_string())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Freshness {
    Current,
    Stale,
    Incomplete,
}

pub(crate) fn freshness(document: &Value, current: &Value) -> Freshness {
    let recorded = &document["input_fingerprint"];
    if current["complete"] != true || recorded["complete"] != true {
        return Freshness::Incomplete;
    }
    if !current["digest"].is_string()
        || !current["algorithm"].is_string()
        || recorded["digest"] != current["digest"]
        || recorded["algorithm"] != current["algorithm"]
    {
        return Freshness::Stale;
    }
    Freshness::Current
}

/// Git state in three processes: whether this is a repository, whether it
/// is shallow and where its shallow file is (one `rev-parse`), `HEAD`, and
/// the replacement refs.
fn git_state(config: &LensConfig, errors: &mut Vec<Value>) -> Value {
    let probe = git(
        config,
        &[
            "rev-parse",
            "--is-inside-work-tree",
            "--is-shallow-repository",
            "--git-path",
            "shallow",
        ],
    );
    if probe.status != CommandStatus::Passed {
        // A source archive need not contain Git metadata. Other failures must
        // not certify a complete fingerprint (e.g. missing git or timeouts).
        if probe.stderr.contains("not a git repository") {
            return json!({"status": "not-a-repository"});
        }
        errors.push(json!(format!(
            "cannot inspect Git state: {}",
            probe.reason.as_deref().unwrap_or(&probe.stderr_tail)
        )));
        return json!({"status": "unavailable"});
    }
    let mut state = git_refs(config, errors);
    shallow_state(config, &probe.stdout, &mut state, errors);
    Value::Object(state)
}

/// `HEAD` and the replacement refs.
fn git_refs(config: &LensConfig, errors: &mut Vec<Value>) -> serde_json::Map<String, Value> {
    let mut state = serde_json::Map::new();
    for (key, args) in [
        ("head", vec!["rev-parse", "--verify", "HEAD"]),
        (
            "replacements",
            vec![
                "for-each-ref",
                "--format=%(refname):%(objectname)",
                "refs/replace",
            ],
        ),
    ] {
        let output = git(config, &args);
        if output.status == CommandStatus::Passed {
            state.insert(key.to_string(), json!(output.stdout.trim()));
        } else {
            errors.push(json!(format!(
                "cannot inspect Git {key}: {}",
                output.stderr_tail
            )));
        }
    }
    state
}

/// Whether the repository is shallow and, if so, a digest of its boundary,
/// from the probe's answers after the first.
fn shallow_state(
    config: &LensConfig,
    answers: &str,
    state: &mut serde_json::Map<String, Value>,
    errors: &mut Vec<Value>,
) {
    let mut answers = answers.lines().skip(1).map(str::trim);
    let (Some(shallow), Some(shallow_file)) = (answers.next(), answers.next()) else {
        errors.push(json!("cannot inspect Git shallow: no answer"));
        return;
    };
    state.insert("shallow".to_string(), json!(shallow));
    if shallow == "true" {
        match std::fs::read_to_string(config.project_root.join(shallow_file)) {
            Ok(text) => {
                state.insert("shallow_boundary".to_string(), json!(stable_hash(&text)));
            }
            Err(_) => errors.push(json!("cannot inspect Git shallow boundary")),
        }
    }
}

fn git(config: &LensConfig, args: &[&str]) -> crate::command_runner::CommandOutcome {
    let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
    let mut request = CommandRequest::new("git", &args, &config.project_root);
    request.timeout = Duration::from_secs(3);
    request
        .environment
        .insert("LC_ALL".to_string(), "C".to_string());
    run(request)
}

fn quality_input_inventory(
    project_root: &Path,
    source_roots: &[String],
    extra_inputs: &[String],
    excluded: &[PathBuf],
) -> (BTreeSet<PathBuf>, Vec<String>) {
    let mut files = BTreeSet::new();
    let mut read_errors = Vec::new();
    for (root, explicit) in std::iter::once((project_root, false))
        .chain(source_roots.iter().map(|root| (Path::new(root), false)))
        .chain(extra_inputs.iter().map(|root| (Path::new(root), true)))
    {
        for entry in WalkDir::new(root).into_iter().filter_entry(|entry| {
            !ignored_input_directory(entry.path(), root)
                && (explicit || !excluded.iter().any(|path| entry.path().starts_with(path)))
        }) {
            match entry {
                Ok(entry)
                    if entry.path().is_file() && (explicit || is_quality_input(entry.path())) =>
                {
                    files.insert(absolutize(entry.path()));
                }
                Ok(_) => {}
                Err(error) => read_errors.push(error.to_string()),
            }
        }
    }
    read_errors.sort();
    read_errors.dedup();
    (files, read_errors)
}

/// Each quality input file's own content digest, by absolute path; `None`
/// when it could not be read. Two of these name the files that changed.
pub(crate) type InputFiles = BTreeMap<PathBuf, Option<u64>>;

/// Digest of the quality inputs' project-relative paths and contents. With
/// `files`, also records each file's own content digest there; the digest
/// itself is the same either way.
pub(crate) fn quality_input_fingerprint(
    project_root: &Path,
    source_roots: &[String],
    extra_inputs: &[String],
    excluded: &[PathBuf],
    mut files: Option<&mut InputFiles>,
) -> Value {
    let (inventory, mut read_errors) =
        quality_input_inventory(project_root, source_roots, extra_inputs, excluded);
    let mut hash = 1469598103934665603;
    let mut observed = 0usize;
    for path in inventory {
        let relative = path.strip_prefix(project_root).unwrap_or(&path);
        hash = fnv1a(hash, normalize_slashes(relative).as_bytes());
        hash = fnv1a(hash, &[0]);
        let content = match fs::read(&path) {
            Ok(bytes) => {
                hash = fnv1a(hash, &bytes);
                observed += 1;
                Some(bytes)
            }
            Err(error) => {
                read_errors.push(format!("{}: {error}", path.display()));
                None
            }
        };
        hash = fnv1a(hash, &[0xff]);
        if let Some(files) = files.as_deref_mut() {
            files.insert(path, content.map(|bytes| fnv1a(FNV_SEED, &bytes)));
        }
    }
    json!({
        "algorithm": "fnv1a64-path-and-content-v1",
        "digest": format!("{hash:016x}"),
        "file_count": observed,
        "read_errors": read_errors,
        "complete": read_errors.is_empty(),
    })
}

fn ignored_input_directory(path: &Path, project_root: &Path) -> bool {
    path != project_root
        && path
            .file_name()
            .is_some_and(|name| matches!(name.to_str(), Some(".git" | ".direnv" | "target")))
}

fn is_quality_input(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
        || matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some(
                "Cargo.toml"
                    | "Cargo.lock"
                    | "rust-toolchain"
                    | "rust-toolchain.toml"
                    | "rqlens.toml"
                    | "deny.toml"
                    | "rustfmt.toml"
                    | ".rustfmt.toml"
                    | "clippy.toml"
                    | ".clippy.toml"
                    | "LICENSE"
                    | "LICENSE.md"
                    | "LICENSE-MIT"
                    | "LICENSE-APACHE"
                    | "CONTRIBUTING.md"
                    | "CODE_OF_CONDUCT.md"
                    | "SECURITY.md"
                    | "CHANGELOG.md"
                    | "CHANGES.md"
            )
        )
        || (path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == ".cargo")
            && matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("config" | "config.toml")
            ))
}

#[cfg(test)]
mod tests {
    use super::{Freshness, freshness, git, project};
    use crate::{command_runner::CommandStatus, config::LensConfig};
    use serde_json::{Value, json};
    use std::fs;

    #[test]
    fn shallow_clones_record_their_boundary() -> anyhow::Result<()> {
        let origin = tempfile::tempdir()?;
        fs::create_dir(origin.path().join("src"))?;
        fs::write(origin.path().join("src/lib.rs"), "pub fn value() {}")?;
        fs::write(
            origin.path().join("rqlens.toml"),
            "source_roots = [\"src\"]\n",
        )?;
        let config = LensConfig::load(Some(origin.path().join("rqlens.toml")))?;
        let commit = [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ];
        assert_eq!(git(&config, &["init", "-q"]).status, CommandStatus::Passed);
        assert_eq!(git(&config, &["add", "."]).status, CommandStatus::Passed);
        for message in ["first", "second"] {
            let args = [&commit[..], &["commit", "--allow-empty", "-qm", message]].concat();
            assert_eq!(git(&config, &args).status, CommandStatus::Passed);
        }
        let full = project(&config);
        assert_eq!(full["git"]["shallow"], "false");
        assert!(full["git"].get("shallow_boundary").is_none());
        let clone = origin.path().join("clone");
        let url = format!("file://{}", origin.path().display());
        let cloned = clone.to_string_lossy();
        let args = ["clone", "-q", "--depth", "1", &url, &cloned];
        assert_eq!(git(&config, &args).status, CommandStatus::Passed);
        let shallow = project(&LensConfig::load(Some(clone.join("rqlens.toml")))?);
        assert_eq!(shallow["complete"], true, "{shallow}");
        assert_eq!(shallow["git"]["shallow"], "true");
        assert!(shallow["git"]["shallow_boundary"].is_string(), "{shallow}");
        assert_eq!(shallow["git"]["head"], full["git"]["head"]);
        Ok(())
    }

    #[test]
    fn custom_effective_configuration_and_git_history_change_fingerprints() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("src"))?;
        fs::write(root.path().join("src/lib.rs"), "pub fn value() {}")?;
        let config_path = root.path().join("custom-settings.toml");
        fs::write(&config_path, "source_roots = [\"src\"]\n")?;
        let config = LensConfig::load(Some(config_path.clone()))?;
        let initial = project(&config);
        assert_eq!(initial["complete"], true);
        fs::write(
            &config_path,
            "source_roots = [\"src\"]\n[verification]\nall_features = true\n",
        )?;
        let changed = project(&LensConfig::load(Some(config_path))?);
        assert_ne!(initial["digest"], changed["digest"]);
        assert_eq!(initial["source_digest"], changed["source_digest"]);
        for args in [
            vec!["init", "-q"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-qm",
                "first",
            ],
        ] {
            assert_eq!(git(&config, &args).status, CommandStatus::Passed);
        }
        let first_commit = project(&config);
        assert_eq!(
            git(
                &config,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "second"
                ]
            )
            .status,
            CommandStatus::Passed
        );
        let second_commit = project(&config);
        assert_ne!(first_commit["digest"], second_commit["digest"]);
        assert_eq!(
            first_commit["source_digest"],
            second_commit["source_digest"]
        );
        Ok(())
    }

    #[test]
    fn sibling_dependency_and_inherited_workspace_inputs_invalidate_evidence() -> anyhow::Result<()>
    {
        let root = tempfile::tempdir()?;
        let app = root.path().join("app");
        let shared = root.path().join("framework/core");
        fs::create_dir_all(app.join("src"))?;
        fs::create_dir_all(shared.join("src"))?;
        fs::write(
            app.join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nshared = { path = \"../framework/core\" }\n",
        )?;
        let workspace = root.path().join("framework/Cargo.toml");
        fs::write(
            &workspace,
            "[workspace]\nmembers = [\"core\"]\n[workspace.package]\nversion = \"0.1.0\"\n",
        )?;
        fs::write(
            shared.join("Cargo.toml"),
            "[package]\nname = \"shared\"\nversion.workspace = true\n",
        )?;
        fs::write(app.join("src/lib.rs"), "pub fn app() {}")?;
        let source = shared.join("src/lib.rs");
        fs::write(&source, "pub fn before() {}")?;
        let config_path = app.join("rqlens.toml");
        fs::write(&config_path, "source_roots = [\"src\"]\n")?;
        let config = LensConfig::load(Some(config_path))?;
        assert_eq!(
            config.source_roots.len(),
            1,
            "dependency code must not inflate daemon metrics"
        );
        let initial = config.source_fingerprint();
        assert_eq!(initial["complete"], true);
        crate::util::write_preserving_mtime(&source, "pub fn after_() {}")?;
        let changed = config.source_fingerprint();
        assert_ne!(initial["digest"], changed["digest"]);
        fs::write(
            &workspace,
            fs::read_to_string(&workspace)?.replace("0.1.0", "0.2.0"),
        )?;
        assert_ne!(changed["digest"], config.source_fingerprint()["digest"]);
        let mut unresolved = config.clone();
        let metadata = unresolved
            .cargo_metadata
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("missing fixture metadata"))?;
        metadata["resolve"] = Value::Null;
        assert_eq!(unresolved.source_fingerprint()["complete"], false);
        Ok(())
    }

    #[test]
    fn incomplete_or_legacy_fingerprints_are_never_current() {
        let current = json!({"algorithm": "v2", "digest": "same", "complete": true});
        assert_eq!(
            freshness(&json!({"input_fingerprint": current}), &current),
            Freshness::Current
        );
        for recorded in [
            json!({"digest": "same"}),
            json!({"algorithm": "v2", "digest": "same", "complete": false}),
        ] {
            assert_eq!(
                freshness(&json!({"input_fingerprint": recorded}), &current),
                Freshness::Incomplete
            );
        }
        assert_eq!(
            freshness(
                &json!({"input_fingerprint": {"algorithm": "v1", "digest": "same", "complete": true}}),
                &current
            ),
            Freshness::Stale
        );
    }
}

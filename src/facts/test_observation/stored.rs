//! A passed plain test run stored for later commands: what it depended on,
//! where it is kept and when it may stand for a new execution.
use anyhow::Result;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::command_runner::{CommandOutcome, CommandRequest, CommandStatus};
use crate::schema::{PracticeMetric, TestObservation};
use crate::store::Transaction;
use crate::util::{FNV_SEED, fnv1a, stable_hash};

/// The pseudo-tool whose rows hold the stored observation.
const STORED: &str = "test-observation";
/// Larger standard output is not stored.
const STORED_OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
/// Environment variables a shell changes between commands that no build or
/// test reads for its result.
const SHELL_BOOKKEEPING: [&str; 3] = ["_", "OLDPWD", "SHLVL"];
/// Environment variables that name a directory for temporary files. A
/// shell may give every command a new one: `nix develop --command` exports
/// a fresh `/tmp/nix-shell.XXXXXX` per invocation as all five, which kept
/// any key from matching. Where a test keeps its scratch files does not
/// decide its result (the directory's contents are no input either: a
/// test that reads what an earlier run left there is not reproducible
/// anyway), so they are left out of the key.
const TEMPORARY_DIRECTORIES: [&str; 5] = ["TMPDIR", "TMP", "TEMP", "TEMPDIR", "NIX_BUILD_TOP"];

/// Where the project's files are: its root, and the evidence and Cargo
/// target directories, which the tests do not read as inputs.
pub(super) struct Project<'a> {
    pub(super) root: &'a Path,
    pub(super) excluded: [PathBuf; 2],
}

/// An observation's key and the project files' digest it includes, taken
/// before the tests run.
pub(super) struct Key {
    key: String,
    tree: String,
}

impl Key {
    /// The key of the inputs as they are now, from `material`
    /// ([`key_material`]); `None` when a part is unknown.
    pub(super) fn now(project: &Project<'_>, material: Option<&str>) -> Option<Self> {
        let tree = tree_digest(project)?;
        let key = stable_hash(&format!("{}\0{tree}", material?));
        Some(Self { key, tree })
    }
}

/// What the plain test run depends on that rqlens can name, besides the
/// project's files ([`Key`]): the request (program, arguments, working
/// directory, added environment, timeout and output bounds), the source
/// digest without Git state, the toolchain, the configuration digest of the
/// fingerprint (lens settings, the build environment Cargo reads and its
/// configuration files), every environment variable except shell
/// bookkeeping and temporary directories ([`keyed_environment`]), the
/// evidence store children are told about, OS and architecture.
pub(super) fn key_material(
    request: &CommandRequest,
    sources: &str,
    toolchain: &Value,
    configuration: &str,
) -> String {
    let material = json!({
        "format": 2,
        "program": request.program,
        "arguments": request.args,
        "working_directory": request.current_dir,
        "added_environment": request.environment,
        "timeout_ms": request.timeout.as_millis().to_string(),
        "tail_lines": request.tail_lines,
        "max_output_bytes": request.max_output_bytes,
        "sources": sources,
        "toolchain": toolchain,
        "configuration": configuration,
        "environment": keyed_environment(std::env::vars_os()),
        "store": crate::store::writing(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    });
    stable_hash(&material.to_string())
}

/// The environment `variables` as the key includes them: every variable
/// whose name is Unicode, except shell bookkeeping and temporary
/// directories.
fn keyed_environment(
    variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> std::collections::BTreeMap<String, String> {
    variables
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            let ignored = SHELL_BOOKKEEPING.contains(&name.as_str())
                || TEMPORARY_DIRECTORIES.contains(&name.as_str());
            (!ignored).then(|| (name, value.to_string_lossy().into_owned()))
        })
        .collect()
}

/// Digest of every file Git lists in the project (tracked, and untracked
/// but not ignored), path and content, outside the evidence directory and
/// Cargo's target directory: what tests may read that the source digest
/// does not cover, such as fixtures and `include_str!` assets. `None`
/// outside a Git work tree or when a file cannot be read.
fn tree_digest(project: &Project<'_>) -> Option<String> {
    let mut command = std::process::Command::new("git");
    command
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(project.root);
    let listing =
        crate::command_runner::checked_output(&mut command, Duration::from_secs(60)).ok()?;
    let mut hash = FNV_SEED;
    for relative in listing.stdout.split('\0').filter(|path| !path.is_empty()) {
        let path = project.root.join(relative);
        if project
            .excluded
            .iter()
            .any(|directory| path.starts_with(directory))
        {
            continue;
        }
        hash = fnv1a(fnv1a(hash, relative.as_bytes()), &[0]);
        hash = fnv1a(hash, &file_content(&path)?);
        hash = fnv1a(hash, &[0xff]);
    }
    Some(format!("{hash:016x}"))
}

/// What a listed path holds: a file's bytes, a link's target, or a marker
/// for a tracked file that is missing. `None` for anything else (a
/// submodule's directory) or a read error.
fn file_content(path: &Path) -> Option<Vec<u8>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_symlink() => {
            let target = std::fs::read_link(path).ok()?;
            Some([b"link\0", target.to_string_lossy().as_bytes()].concat())
        }
        Ok(metadata) if metadata.is_file() => std::fs::read(path).ok(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(b"\x01missing".to_vec()),
        _ => None,
    }
}

/// Whether the slow tier's repeated runs found a flaky test: then no passed
/// observation stands for the suite.
pub(super) fn flaky(evidence: &Transaction<'_>) -> bool {
    evidence
        .unlogged_rows::<PracticeMetric>("practices-slow")
        .map_or(true, |metrics| {
            metrics.iter().any(|metric| {
                metric.rule_id == "rust.tests.flaky-repeat"
                    && metric.name.ends_with("flaky_test_count")
                    && metric.value > 0.0
            })
        })
}

/// The stored observation under `key`, as the outcome it recorded.
pub(super) fn find(evidence: &Transaction<'_>, key: &Key) -> Option<CommandOutcome> {
    let rows = evidence.unlogged_rows::<TestObservation>(STORED).ok()?;
    let row = rows.into_iter().find(|row| row.key == key.key)?;
    Some(CommandOutcome {
        status: CommandStatus::Passed,
        command: serde_json::from_str(&row.command).ok()?,
        working_directory: row.working_directory,
        exit_code: i32::try_from(row.exit_code).ok(),
        duration_ms: u128::try_from(row.duration_ms).unwrap_or_default(),
        stdout_tail: row.stdout_tail,
        stderr_tail: row.stderr_tail,
        stdout: row.stdout,
        started_at: row.observed_at,
        run: row.observed_run,
        ..CommandOutcome::default()
    })
}

/// Replaces any stored observation with `outcome`, the new execution: under
/// `key` when it passed and is complete, its output fits, no test is known
/// to be flaky and the project's files are as they were before it ran
/// (`tree`); otherwise with none, so an earlier pass never outlives a later
/// failure.
pub(super) fn replace(
    project: &Project<'_>,
    evidence: &Transaction<'_>,
    before: Option<Key>,
    outcome: &CommandOutcome,
) -> Result<()> {
    evidence.clear(STORED)?;
    let Some(Key { key, tree }) = before else {
        return Ok(());
    };
    let storable = outcome.status == CommandStatus::Passed
        && outcome.completed()
        && outcome.stdout.len() <= STORED_OUTPUT_LIMIT
        && !flaky(evidence)
        && tree_digest(project).as_deref() == Some(tree.as_str());
    if !storable {
        return Ok(());
    }
    let row = TestObservation {
        key,
        command: serde_json::to_string(&outcome.command)?,
        working_directory: outcome.working_directory.clone(),
        observed_at: outcome.started_at.clone(),
        observed_run: outcome.run.clone(),
        exit_code: i64::from(outcome.exit_code.unwrap_or_default()),
        duration_ms: i64::try_from(outcome.duration_ms).unwrap_or(i64::MAX),
        stdout: outcome.stdout.clone(),
        stdout_tail: outcome.stdout_tail.clone(),
        stderr_tail: outcome.stderr_tail.clone(),
    };
    evidence.insert_provenance(STORED, &[row])
}

#[cfg(test)]
mod tests {
    use super::{flaky, key_material, keyed_environment};
    use crate::command_runner::CommandRequest;
    use crate::schema::PracticeMetric;
    use std::path::Path;

    #[test]
    fn a_new_temporary_directory_per_shell_keeps_the_key() {
        let keyed = |temporary: &str| {
            let variables = [
                ("RUST_TEST_THREADS", "4"),
                ("TMPDIR", temporary),
                ("TMP", temporary),
                ("TEMP", temporary),
                ("TEMPDIR", temporary),
                ("NIX_BUILD_TOP", temporary),
                ("SHLVL", temporary),
            ];
            keyed_environment(
                variables
                    .into_iter()
                    .map(|(name, value)| (name.into(), value.into())),
            )
        };
        let first = keyed("/tmp/nix-shell.FsQbj5");
        assert_eq!(keyed("/tmp/nix-shell.tHTPde"), first);
        let names = first.keys().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(names, ["RUST_TEST_THREADS"], "other variables stay keyed");
    }

    #[test]
    fn the_key_follows_the_request_and_a_flaky_count_blocks_reuse() -> anyhow::Result<()> {
        let root = Path::new("/project");
        let toolchain = serde_json::json!({"rustc_version": "rustc 1.95.0"});
        let key = |arguments: &[&str], timeout: u64| {
            let arguments = arguments.iter().map(|argument| argument.to_string());
            let arguments = arguments.collect::<Vec<_>>();
            let mut request = CommandRequest::new("cargo", &arguments, root);
            request.timeout = std::time::Duration::from_secs(timeout);
            key_material(&request, "sources", &toolchain, "configuration")
        };
        let plain = key(&["test", "--workspace"], 600);
        assert_eq!(key(&["test", "--workspace"], 600), plain);
        let ignored = key(&["test", "--workspace", "--", "--include-ignored"], 600);
        assert_ne!(ignored, plain, "another argument vector");
        assert_ne!(key(&["test", "--workspace"], 601), plain, "another timeout");

        let directory = tempfile::tempdir()?;
        let store = crate::store::Store::open(directory.path())?;
        store.scratch(|evidence| {
            assert!(!flaky(evidence));
            let metric = |value| PracticeMetric {
                rule_id: "rust.tests.flaky-repeat".into(),
                name: "summary.flaky_test_count".into(),
                value,
            };
            evidence.insert("practices-slow", &[metric(0.0)])?;
            assert!(!flaky(evidence), "repeated runs found none");
            evidence.insert("practices-slow", &[metric(2.0)])?;
            assert!(flaky(evidence));
            Ok(())
        })
    }
}

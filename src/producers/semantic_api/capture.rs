use crate::{
    command_runner::{CommandOutcome, CommandRequest, CommandStatus, run},
    config::LensConfig,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) fn command(config: &LensConfig, program: &str, args: &[String]) -> CommandOutcome {
    let mut request = CommandRequest::new(program, args, &config.project_root);
    request.timeout = Duration::from_secs(config.verification.timeout_seconds);
    run(request)
}
pub(crate) fn successful(outcome: &CommandOutcome) -> bool {
    outcome.status == CommandStatus::Passed && outcome.completed()
}
pub(crate) fn probes(config: &LensConfig) -> Value {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let rustdoc = std::env::var("RUSTDOC").unwrap_or_else(|_| "rustdoc".into());
    let version = vec!["--version".into(), "--verbose".into()];
    let rustc_version = command(config, &rustc, &version);
    let rustdoc_version = command(config, &rustdoc, &version);
    let sysroot = command(config, &rustc, &["--print".into(), "sysroot".into()]);
    json!({"rustc": rustc_version, "rustdoc": rustdoc_version, "sysroot": sysroot,
        "sysroot_path": if successful(&sysroot) { Some(sysroot.stdout.trim()) } else { None },
        "rustdoc_release": if successful(&rustdoc_version) { rustdoc_version.stdout.split_whitespace().nth(1) } else { None },
        "host": rustc_version.stdout.lines().find_map(|line| line.strip_prefix("host: "))})
}
pub(crate) fn metadata(config: &LensConfig, target: Option<&str>) -> (Value, CommandOutcome) {
    let Some(target) = target else {
        return (
            Value::Null,
            CommandOutcome {
                reason: Some("concrete metadata target unavailable".into()),
                ..Default::default()
            },
        );
    };
    let mut args = vec![
        "metadata".into(),
        "--format-version=1".into(),
        "--filter-platform".into(),
        target.into(),
    ];
    if config.identity_offline {
        args.push("--offline".into());
    }
    args.extend(config.verification.cargo_feature_arguments());
    if config.verification.locked {
        args.push("--locked".into());
    }
    let outcome = command(config, "cargo", &args);
    let data = if successful(&outcome) {
        serde_json::from_str(&outcome.stdout).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    (data, outcome)
}
pub(crate) fn selected_target(
    config: &LensConfig,
    environment: &Value,
    probes: &Value,
) -> Result<(String, &'static str)> {
    if let Some(target) = &config.verification.public_api_target {
        return Ok((target.clone(), "explicit-public-api-target"));
    }
    if let Some(target) = environment["environment"]["CARGO_BUILD_TARGET"].as_str() {
        return Ok((target.into(), "CARGO_BUILD_TARGET"));
    }
    let mut configured = BTreeSet::new();
    for file in environment["configuration_files"]
        .as_object()
        .context("configuration inventory")?
        .keys()
        .filter(|path| {
            Path::new(path)
                .file_name()
                .is_some_and(|name| name == "config" || name == "config.toml")
        })
    {
        let text = std::fs::read_to_string(file)?;
        let value: toml::Value = toml::from_str(&text)?;
        if let Some(target) = value.get("build").and_then(|build| build.get("target")) {
            configured.insert(target.as_str().context("multiple/structured Cargo target selection requires explicit public_api_target")?.to_string());
        }
    }
    ensure!(
        configured.len() <= 1,
        "conflicting Cargo targets require explicit public_api_target"
    );
    if let Some(target) = configured.into_iter().next() {
        return Ok((target, "single-Cargo-config-target"));
    }
    Ok((
        probes["host"]
            .as_str()
            .context("compiler host unavailable")?
            .into(),
        "probed-host",
    ))
}
pub(crate) fn libraries<'a>(
    config: &LensConfig,
    metadata: &'a Value,
) -> Result<Vec<(&'a Value, &'a Value)>> {
    let packages = metadata["packages"]
        .as_array()
        .context("Cargo packages unavailable")?;
    let members = metadata["workspace_members"]
        .as_array()
        .context("workspace membership unavailable")?;
    let selected = selected_packages(config, metadata, members)?;
    let mut libraries = Vec::new();
    for package in packages
        .iter()
        .filter(|package| selected.contains(package["id"].as_str().unwrap_or_default()))
    {
        if config
            .verification
            .exclude
            .iter()
            .any(|name| package["name"] == *name)
            && config.verification.workspace
        {
            continue;
        }
        libraries.extend(
            library_targets(package)?
                .into_iter()
                .map(|target| (package, target)),
        );
    }
    ensure!(
        !libraries.is_empty(),
        "selected Cargo scope contains no library targets"
    );
    Ok(libraries)
}
fn library_targets(package: &Value) -> Result<Vec<&Value>> {
    let mut libraries = Vec::new();
    for target in package["targets"]
        .as_array()
        .context("Cargo targets unavailable")?
    {
        if target["kind"]
            .as_array()
            .context("target kinds unavailable")?
            .iter()
            .any(|kind| {
                matches!(
                    kind.as_str(),
                    Some("lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro")
                )
            })
        {
            libraries.push(target);
        }
    }
    Ok(libraries)
}
fn selected_packages(
    config: &LensConfig,
    metadata: &Value,
    members: &[Value],
) -> Result<BTreeSet<String>> {
    if config.verification.workspace {
        return Ok(members
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect());
    }
    if let Some(root) = metadata["resolve"]["root"].as_str() {
        return Ok(BTreeSet::from([root.to_string()]));
    }
    Ok(metadata["workspace_default_members"]
        .as_array()
        .context("default Cargo members unavailable")?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect())
}
pub(crate) fn arguments(
    config: &LensConfig,
    package: &Value,
    directory: &Path,
    selected_target: &str,
) -> Vec<String> {
    let mut args = vec![
        "rustdoc".into(),
        "--package".into(),
        package["id"].as_str().unwrap_or_default().into(),
        "--lib".into(),
        "--target-dir".into(),
        directory.to_string_lossy().into_owned(),
    ];
    args.extend(config.verification.cargo_feature_arguments());
    if config.verification.locked {
        args.push("--locked".into());
    }
    args.extend(["--target".into(), selected_target.into()]);
    if config.identity_offline {
        args.push("--offline".into());
    }
    args.push("--message-format=json".into());
    args.extend(["--", "-Z", "unstable-options", "--output-format", "json"].map(str::to_string));
    args
}
pub(crate) fn owned_output(
    directory: &Path,
    target: &Value,
    package: &Value,
    project: &Path,
) -> Result<(Value, PathBuf, String)> {
    let name = format!(
        "{}.json",
        target["name"]
            .as_str()
            .context("target name")?
            .replace('-', "_")
    );
    let paths = walkdir::WalkDir::new(directory)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry.file_type().is_file()
                && entry.file_name() == name.as_str()
                && entry
                    .path()
                    .parent()
                    .is_some_and(|parent| parent.ends_with("doc"))
        })
        .map(|entry| entry.into_path())
        .collect::<Vec<_>>();
    ensure!(
        paths.len() == 1,
        "fresh capture must own exactly one matching rustdoc output, found {}",
        paths.len()
    );
    let path = &paths[0];
    ensure!(
        std::fs::metadata(path)?.len() <= 64 * 1024 * 1024,
        "rustdoc JSON exceeds supported 64 MiB bound"
    );
    let bytes = std::fs::read(path)?;
    let document: Value = serde_json::from_slice(&bytes)?;
    let root = document["root"].as_u64().context("root id")?.to_string();
    ensure!(
        document["index"][&root]["name"]
            == target["name"]
                .as_str()
                .unwrap_or_default()
                .replace('-', "_"),
        "output crate name differs from selected library"
    );
    let filename = document["index"][&root]["span"]["filename"]
        .as_str()
        .context("root source attribution unavailable")?;
    let manifest = Path::new(package["manifest_path"].as_str().context("manifest path")?)
        .parent()
        .context("manifest directory")?;
    let source = std::fs::canonicalize(target["src_path"].as_str().context("target source")?)?;
    ensure!(
        [project.join(filename), manifest.join(filename)]
            .iter()
            .any(|candidate| std::fs::canonicalize(candidate).ok().as_ref() == Some(&source)),
        "rustdoc root span is not attributable to selected Cargo target"
    );
    Ok((
        document,
        path.clone(),
        crate::util::stable_hash(&String::from_utf8(bytes)?),
    ))
}

//! A minimal rust-analyzer client: start it on the measured projects, ask
//! where a reference is defined, and translate between paths and file URIs.
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use super::absolute_path;
use crate::config::LensConfig;
use crate::facts::FileFacts;
use crate::util::{canonical_key, normalize_slashes};

pub(super) struct DefinitionLocation {
    pub(super) uri: String,
    pub(super) line: usize,
    pub(super) character: usize,
}

/// A place in a source file to ask the definition of.
pub(super) struct Position {
    pub(super) uri: String,
    pub(super) line: usize,
    pub(super) character: usize,
}

/// What a definition request produced.
pub(super) enum Answer {
    /// Not sent: the deadline had passed.
    Skipped,
    /// Sending or receiving failed, or the server answered with an error.
    Failed(String),
    /// The definitions the server named, possibly none.
    Located(Vec<DefinitionLocation>),
}

/// The unit positions are counted in, both ways: the protocol's default, and
/// the only one the client offers.
const POSITION_ENCODING: &str = "utf-16";

/// How many definition requests may wait for their responses at once.
/// rust-analyzer answers them on its worker threads.
pub(super) const DEFINITION_WINDOW: usize = 64;

/// The state of [`LspClient::definitions`]: an answer slot per position,
/// the request ids still waiting with their slot, and the next to send.
struct Pipeline {
    answers: Vec<Option<Answer>>,
    waiting: BTreeMap<u64, usize>,
    next: usize,
}

fn definition_answer(message: &Value) -> Answer {
    if !message["error"].is_null() {
        return Answer::Failed(format!(
            "rust-analyzer textDocument/definition error: {}",
            message["error"]
        ));
    }
    let result = message.get("result").unwrap_or(&Value::Null);
    let locations = result
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(result));
    Answer::Located(locations.iter().filter_map(definition_location).collect())
}

type LspReceiver = Receiver<Result<Value, String>>;
type LspTransport = (Child, ChildStdin, LspReceiver);

pub(super) struct LspClient {
    pub(super) child: Child,
    pub(super) stdin: ChildStdin,
    pub(super) receiver: LspReceiver,
    pub(super) next_id: u64,
    pub(super) configuration: Value,
}

pub(super) fn lsp_transport(config: &LensConfig) -> Result<LspTransport> {
    let mut child = Command::new(&config.rust_analyzer)
        .current_dir(&config.project_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", config.rust_analyzer.display()))?;
    let stdin = child
        .stdin
        .take()
        .context("rust-analyzer stdin unavailable")?;
    let stdout = child
        .stdout
        .take()
        .context("rust-analyzer stdout unavailable")?;
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let message = match read_lsp_message(&mut reader) {
                Ok(Some(message)) => Ok(message),
                Ok(None) => return,
                Err(error) => Err(error.to_string()),
            };
            let failed = message.is_err();
            if sender.send(message).is_err() || failed {
                return;
            }
        }
    });
    Ok((child, stdin, receiver))
}

/// The actual Cargo projects of the measured files, not just the enclosing
/// workspace (Cargo and rust-analyzer retain each manifest's workspace and
/// toolchain configuration), in the order to link them. rust-analyzer
/// answers for a file from the first loaded crate that contains it. A local
/// package that a loaded workspace has only as a dependency, no member, is
/// linked as a project of its own and comes first: in the workspace that
/// depends on it, its dev-dependencies are not resolved, so its tests'
/// references through them went unresolved although its own project
/// resolves them. Otherwise projects are in path order.
pub(super) fn cargo_projects(config: &LensConfig, facts: &[FileFacts]) -> Vec<String> {
    let (workspaces, dependencies) = memberships(config);
    let mut projects = BTreeMap::<String, bool>::new();
    let manifests = facts
        .iter()
        .filter_map(|fact| crate::config::nearest_manifest(&absolute_path(config, &fact.path)));
    for manifest in manifests {
        let key = canonical_key(&manifest);
        let first = dependencies.contains(&key);
        let project = workspaces.get(&key).cloned().unwrap_or(key);
        *projects.entry(project).or_default() |= first;
    }
    let (mut first, rest): (Vec<_>, Vec<_>) = projects.into_iter().partition(|(_, first)| *first);
    first.extend(rest);
    first.into_iter().map(|(project, _)| project).collect()
}

/// From the loaded Cargo metadata: the workspace manifest of each member's
/// manifest, and the manifests of local packages a workspace has only as
/// dependencies, no members.
fn memberships(config: &LensConfig) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut workspaces = BTreeMap::new();
    let mut dependencies = BTreeSet::new();
    for metadata in config.cargo_metadata.iter().chain(&config.source_metadata) {
        let Some(root) = metadata["workspace_root"].as_str() else {
            continue;
        };
        let workspace = canonical_key(Path::new(root).join("Cargo.toml"));
        let members = metadata["workspace_members"].as_array();
        for package in metadata["packages"].as_array().into_iter().flatten() {
            let Some(manifest) = package["manifest_path"].as_str() else {
                continue;
            };
            if members.is_some_and(|ids| ids.contains(&package["id"])) {
                workspaces.insert(canonical_key(manifest), workspace.clone());
            } else if package["source"].is_null() {
                dependencies.insert(canonical_key(manifest));
            }
        }
    }
    (workspaces, dependencies)
}

pub(super) fn analyzer_configuration(config: &LensConfig, linked_project: Option<&Path>) -> Value {
    let extra_args = if config.identity_offline {
        json!(["--offline"])
    } else {
        json!([])
    };
    let mut configuration = json!({
        "cargo": {
            "buildScripts": {"enable": config.builds_macros()},
            "extraArgs": extra_args,
            "features": "all",
            "allTargets": true
        },
        "procMacro": {"enable": config.builds_macros()},
        "checkOnSave": false
    });
    if let Some(project) = linked_project {
        configuration["linkedProjects"] = json!([canonical_key(project)]);
    }
    configuration
}

impl LspClient {
    pub(super) fn start(
        config: &LensConfig,
        facts: &[FileFacts],
        linked_project: Option<&Path>,
        deadline: Instant,
    ) -> Result<Self> {
        let mut configuration = analyzer_configuration(config, linked_project);
        if linked_project.is_none() {
            configuration["linkedProjects"] = json!(cargo_projects(config, facts));
        }
        Self::start_configured(config, configuration, deadline)
    }

    pub(super) fn start_configured(
        config: &LensConfig,
        configuration: Value,
        deadline: Instant,
    ) -> Result<Self> {
        let (child, stdin, receiver) = lsp_transport(config)?;
        let mut client = Self {
            child,
            stdin,
            receiver,
            next_id: 1,
            configuration,
        };
        client.initialize(config, deadline)?;
        client.wait_until_ready(deadline)?;
        Ok(client)
    }

    /// Initializes the server, offering UTF-16 positions only: the facts
    /// helper counts reference columns, and [`super::definitions`] reads
    /// answers, in UTF-16 units.
    pub(super) fn initialize(&mut self, config: &LensConfig, deadline: Instant) -> Result<()> {
        let root_uri = file_uri(&config.project_root);
        let initialized = self.request(
            "initialize",
            json!({
                "processId": Value::Null,
                "rootUri": root_uri,
                "workspaceFolders": [{"uri": root_uri, "name": config.project_name}],
                "capabilities": {
                    "general": {"positionEncodings": [POSITION_ENCODING]},
                    "experimental": {"serverStatusNotification": true},
                },
                "initializationOptions": self.configuration,
            }),
            deadline,
        )?;
        let encoding = &initialized["capabilities"]["positionEncoding"];
        if !(encoding.is_null() || encoding == POSITION_ENCODING) {
            bail!("rust-analyzer chose position encoding {encoding}, not {POSITION_ENCODING}");
        }
        self.notify("initialized", json!({}))?;
        self.notify(
            "workspace/didChangeConfiguration",
            json!({"settings": {"rust-analyzer": self.configuration}}),
        )
    }

    /// Asks where each of `positions` is defined, with at most
    /// [`DEFINITION_WINDOW`] requests waiting for their responses at once,
    /// and answers in the order of `positions`. A request that cannot be sent
    /// before `deadline` is [`Answer::Skipped`]; one still waiting at the
    /// deadline fails as timed out. Requests the server sends meanwhile are
    /// answered.
    pub(super) fn definitions(&mut self, positions: &[Position], deadline: Instant) -> Vec<Answer> {
        let mut pipeline = Pipeline {
            answers: positions.iter().map(|_| None).collect(),
            waiting: BTreeMap::new(),
            next: 0,
        };
        while pipeline.next < positions.len() || !pipeline.waiting.is_empty() {
            self.send_window(positions, deadline, &mut pipeline);
            if !pipeline.waiting.is_empty() {
                self.receive_answer(deadline, &mut pipeline);
            }
        }
        let answers = pipeline.answers.into_iter();
        answers
            .map(|answer| answer.unwrap_or(Answer::Skipped))
            .collect()
    }

    fn send_window(&mut self, positions: &[Position], deadline: Instant, pipeline: &mut Pipeline) {
        while pipeline.waiting.len() < DEFINITION_WINDOW && pipeline.next < positions.len() {
            if Instant::now() >= deadline {
                // Unsent requests stay `None`, which is `Skipped`.
                pipeline.next = positions.len();
                return;
            }
            let index = pipeline.next;
            pipeline.next += 1;
            let position = &positions[index];
            let id = self.next_id;
            self.next_id += 1;
            let request = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": {"uri": position.uri},
                    "position": {"line": position.line, "character": position.character},
                },
            });
            match self.send(&request) {
                Ok(()) => {
                    pipeline.waiting.insert(id, index);
                }
                Err(error) => pipeline.answers[index] = Some(Answer::Failed(error.to_string())),
            }
        }
    }

    /// Takes one message: a response settles its request; a failure to
    /// receive, or to answer a server request, fails the oldest waiting one.
    fn receive_answer(&mut self, deadline: Instant, pipeline: &mut Pipeline) {
        let failure = match self.receive(deadline, "request") {
            Ok(message) if message.get("method").is_none() => {
                let id = message["id"].as_u64();
                if let Some(index) = id.and_then(|id| pipeline.waiting.remove(&id)) {
                    pipeline.answers[index] = Some(definition_answer(&message));
                }
                return;
            }
            Ok(message) if message.get("id").is_some() => match self.respond_to_server(&message) {
                Ok(()) => return,
                Err(error) => error,
            },
            Ok(_) => return,
            Err(error) => error,
        };
        if let Some((_, index)) = pipeline.waiting.pop_first() {
            pipeline.answers[index] = Some(Answer::Failed(failure.to_string()));
        }
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let message = self.wait_for(deadline, "request", |message| {
            message["id"].as_u64() == Some(id)
        })?;
        if !message["error"].is_null() {
            bail!("rust-analyzer {method} error: {}", message["error"]);
        }
        Ok(message.get("result").cloned().unwrap_or(Value::Null))
    }

    pub(super) fn respond_to_server(&mut self, message: &Value) -> Result<()> {
        let result = match message["method"].as_str().unwrap_or_default() {
            "workspace/configuration" => {
                let values = message["params"]["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| {
                        item["section"]
                            .as_str()
                            .map(|section| configuration_value(&self.configuration, section))
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                Value::Array(values)
            }
            "workspace/workspaceFolders" => json!([]),
            _ => Value::Null,
        };
        self.send(&json!({"jsonrpc": "2.0", "id": message["id"], "result": result}))
    }

    pub(super) fn wait_until_ready(&mut self, deadline: Instant) -> Result<()> {
        let message = self.wait_for(deadline, "project loading", |message| {
            message["method"] == "experimental/serverStatus"
                && message["params"]["quiescent"] == true
        })?;
        if message["params"]["health"] == "error" {
            bail!(
                "rust-analyzer project loading failed: {}",
                message["params"]["message"]
            );
        }
        Ok(())
    }

    pub(super) fn wait_for(
        &mut self,
        deadline: Instant,
        operation: &str,
        accepts: impl Fn(&Value) -> bool,
    ) -> Result<Value> {
        loop {
            let message = self.receive(deadline, operation)?;
            if accepts(&message) {
                return Ok(message);
            }
            if message.get("method").is_some() && message.get("id").is_some() {
                self.respond_to_server(&message)?;
            }
        }
    }

    pub(super) fn receive(&self, deadline: Instant, operation: &str) -> Result<Value> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("rust-analyzer {operation} timed out");
        }
        self.receiver
            .recv_timeout(remaining)
            .map_err(|_| anyhow!("rust-analyzer {operation} timed out"))?
            .map_err(|error| anyhow!(error))
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub(super) fn send(&mut self, message: &Value) -> Result<()> {
        let body = serde_json::to_vec(message)?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len())?;
        self.stdin.write_all(&body)?;
        self.stdin.flush()?;
        Ok(())
    }

    pub(super) fn shutdown(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let _ = self.request("shutdown", Value::Null, deadline);
        let _ = self.notify("exit", Value::Null);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn configuration_value(configuration: &Value, section: &str) -> Value {
    let section = section.strip_prefix("rust-analyzer.").unwrap_or(section);
    let mut value = configuration;
    for part in section.split('.') {
        let Some(next) = value.get(part) else {
            return Value::Null;
        };
        value = next;
    }
    value.clone()
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn read_lsp_message(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut content_length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            return Ok(None);
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
        if let Some(length) = header
            .strip_prefix("Content-Length:")
            .and_then(|value| value.trim().parse::<usize>().ok())
        {
            content_length = Some(length);
        }
    }
    let length = content_length.context("LSP message omitted Content-Length")?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

pub(super) fn definition_location(value: &Value) -> Option<DefinitionLocation> {
    let location = value
        .as_array()
        .and_then(|locations| locations.first())
        .unwrap_or(value);
    let uri = location["targetUri"]
        .as_str()
        .or_else(|| location["uri"].as_str())?;
    let range = location
        .get("targetSelectionRange")
        .or_else(|| location.get("range"))?;
    Some(DefinitionLocation {
        uri: uri.to_string(),
        line: range["start"]["line"].as_u64()? as usize,
        character: range["start"]["character"].as_u64()? as usize,
    })
}

pub(super) fn file_uri(path: &Path) -> String {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let normalized = normalize_slashes(path);
    #[cfg(windows)]
    let normalized = if let Some(path) = normalized.strip_prefix("//?/UNC/") {
        format!("//{path}")
    } else {
        normalized
            .strip_prefix("//?/")
            .unwrap_or(&normalized)
            .to_string()
    };
    let encoded = percent_encode(&normalized);
    if normalized.starts_with("//") {
        format!("file:{encoded}")
    } else if normalized.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

pub(super) fn uri_path(uri: &str) -> Option<PathBuf> {
    let encoded = uri.strip_prefix("file://")?;
    let decoded = percent_decode(encoded)?;
    #[cfg(windows)]
    let decoded = if decoded
        .as_bytes()
        .get(1)
        .is_some_and(u8::is_ascii_alphabetic)
        && decoded.as_bytes().get(2) == Some(&b':')
    {
        decoded[1..].to_string()
    } else if !decoded.starts_with('/') {
        format!("//{decoded}")
    } else {
        decoded
    };
    Some(PathBuf::from(decoded))
}

pub(super) fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric()
                || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.' | b'~')
            {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

pub(super) fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(all(test, unix))]
pub(super) mod tests;

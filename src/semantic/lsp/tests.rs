//! The client against a scripted incoming stream: what it writes goes to a
//! child that discards it, and what it reads is what the test sends.
use super::{Answer, DEFINITION_WINDOW, LspClient, Position};
use anyhow::Context;
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

pub(in crate::semantic) type Script = Sender<Result<Value, String>>;

/// A client whose responses are what the test sends on the returned script.
pub(in crate::semantic) fn scripted_client() -> anyhow::Result<(LspClient, Script)> {
    let mut child = Command::new("cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()?;
    let (sender, receiver) = mpsc::channel();
    let client = LspClient {
        stdin: child.stdin.take().context("script transport stdin")?,
        child,
        receiver,
        next_id: 1,
        configuration: json!({"cargo": {"offline": true}}),
    };
    Ok((client, sender))
}

#[test]
fn waiter_handles_interleaved_requests_errors_and_deadlines() -> anyhow::Result<()> {
    let (mut client, sender) = scripted_client()?;
    for message in [
        json!({"id": "config", "method": "workspace/configuration", "params": {"items": [{"section": "rust-analyzer.cargo"}]}}),
        json!({"id": 99, "result": "unrelated"}),
        json!({"method": "notification"}),
        json!({"id": 1, "result": "accepted"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": false}}),
        json!({"id": "folders", "method": "workspace/workspaceFolders"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": true, "health": "ok"}}),
        json!({"id": 2, "error": "scripted failure"}),
        json!({"method": "experimental/serverStatus", "params": {"quiescent": true, "health": "error", "message": "loading failed"}}),
        json!({"id": 3}),
    ] {
        sender.send(Ok(message))?;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    assert_eq!(client.request("test", json!({}), deadline)?, "accepted");
    client.wait_until_ready(deadline)?;
    assert!(client.request("test", json!({}), deadline).is_err());
    assert!(client.wait_until_ready(deadline).is_err());
    assert!(client.request("test", json!({}), deadline)?.is_null());
    assert!(client.wait_until_ready(Instant::now()).is_err());
    drop(sender);
    assert!(client.wait_until_ready(deadline).is_err());
    Ok(())
}

/// Responses to definition requests `1..=count`: the first window
/// backwards, then the rest in order. Request 3 fails, 4 is never answered,
/// 5 finds nothing, every other names line `id - 1`. After 40 come a server
/// request, a notification and a response to a request never sent.
fn script_responses(script: &Script, count: usize) -> anyhow::Result<()> {
    let window = DEFINITION_WINDOW as u64;
    let ids = (1..=window).rev().chain(window + 1..=count as u64);
    for id in ids.filter(|id| *id != 4) {
        let result = json!([{
            "targetUri": "file:///tmp/lib.rs",
            "targetSelectionRange": {"start": {"line": id - 1, "character": 0}},
        }]);
        script.send(Ok(match id {
            3 => json!({"id": 3, "error": {"code": -32801, "message": "content modified"}}),
            5 => json!({"id": 5, "result": null}),
            _ => json!({"id": id, "result": result}),
        }))?;
        if id == 40 {
            let items = json!({"items": [{"section": "rust-analyzer.cargo"}]});
            script.send(Ok(
                json!({"id": 0, "method": "workspace/configuration", "params": items}),
            ))?;
            script.send(Ok(json!({"method": "$/progress"})))?;
            script.send(Ok(json!({"id": 999, "result": null})))?;
        }
    }
    Ok(())
}

fn positions(count: usize) -> Vec<Position> {
    let position = |line| Position {
        uri: "file:///tmp/main.rs".into(),
        line,
        character: 4,
    };
    (0..count).map(position).collect()
}

/// Answers come back in request order whatever order the responses arrive
/// in, more requests than the window are all sent, a server request in
/// between is answered, and errors and an unanswered request fail only
/// their own position.
#[test]
fn pipelined_definitions_answer_in_request_order() -> anyhow::Result<()> {
    let (mut client, script) = scripted_client()?;
    let count = DEFINITION_WINDOW + 6;
    script_responses(&script, count)?;
    let deadline = Instant::now() + Duration::from_millis(500);
    let answers = client.definitions(&positions(count), deadline);
    assert_eq!(answers.len(), count);
    for (index, answer) in answers.iter().enumerate() {
        match (index, answer) {
            (2, Answer::Failed(error)) => assert!(error.contains("content modified")),
            (3, Answer::Failed(error)) => assert!(error.ends_with("request timed out")),
            (4, Answer::Located(locations)) => assert!(locations.is_empty()),
            (_, Answer::Located(locations)) => assert_eq!(locations[0].line, index),
            _ => panic!("unexpected answer for position {index}"),
        }
    }
    Ok(())
}

/// Nothing is sent once the deadline has passed: every position is skipped.
#[test]
fn definitions_after_the_deadline_are_skipped_unsent() -> anyhow::Result<()> {
    let (mut client, _script) = scripted_client()?;
    let answers = client.definitions(&positions(3), Instant::now());
    assert!(
        answers
            .iter()
            .all(|answer| matches!(answer, Answer::Skipped))
    );
    assert_eq!(client.next_id, 1, "no request was sent");
    Ok(())
}

/// Positions are UTF-16 both ways: a server that answers without choosing
/// an encoding, or chooses UTF-16, is used; one that chooses another is not.
#[test]
fn initialization_accepts_only_utf16_positions() -> anyhow::Result<()> {
    let config = crate::config::LensConfig::test_config("encoding", std::path::Path::new("/tmp"));
    let deadline = Instant::now() + Duration::from_secs(2);
    for (encoding, accepted) in [
        (Value::Null, true),
        (json!("utf-16"), true),
        (json!("utf-8"), false),
    ] {
        let (mut client, script) = scripted_client()?;
        let capabilities = json!({"positionEncoding": encoding});
        script.send(Ok(
            json!({"id": 1, "result": {"capabilities": capabilities}}),
        ))?;
        assert_eq!(
            client.initialize(&config, deadline).is_ok(),
            accepted,
            "{encoding}"
        );
    }
    Ok(())
}

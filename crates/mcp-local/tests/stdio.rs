//! The `hearth-mcp` helper against a stand-in engine socket.

use serde_json::{Value, json};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

struct Helper {
    _child: Child,
    stdin: ChildStdin,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
}

impl Helper {
    fn start(socket: &Path, token: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hearth-mcp"))
            .args(["--socket", &socket.to_string_lossy()])
            .env("HEARTH_MCP_TOKEN", token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            _child: child,
            stdin,
            stdout,
        }
    }

    async fn call(&mut self, message: Value) -> Value {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        let line = self.stdout.next_line().await.unwrap().expect("no reply");
        serde_json::from_str(&line).unwrap()
    }
}

#[tokio::test]
async fn lists_exactly_the_two_hearth_tools_after_initialize() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Helper::start(&dir.path().join("none.sock"), "t");
    let init = helper
        .call(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}))
        .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "hearth");
    let list = helper
        .call(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .await;
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["thread_info", "handoff"]);
    let unknown = helper
        .call(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"shell"}}))
        .await;
    assert_eq!(
        unknown["error"]["code"], -32602,
        "fails if an extra tool is callable"
    );
}

#[tokio::test]
async fn forwards_a_call_with_the_token_and_returns_the_engine_reply() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("e.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let engine = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut line = String::new();
        BufReader::new(read).read_line(&mut line).await.unwrap();
        write
            .write_all(b"{\"ok\":true,\"result\":{\"branch\":\"hearth/x\"}}\n")
            .await
            .unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    });
    let mut helper = Helper::start(&socket, "secret-token");
    let reply = helper
        .call(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"thread_info","arguments":{}}}))
        .await;
    let seen = engine.await.unwrap();
    assert_eq!(
        seen,
        json!({"token":"secret-token","tool":"thread_info","arguments":{}})
    );
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(
        reply["result"]["content"][0]["text"],
        "{\"branch\":\"hearth/x\"}"
    );
}

#[tokio::test]
async fn a_missing_socket_is_a_tool_error_and_the_helper_keeps_serving() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Helper::start(&dir.path().join("gone.sock"), "t");
    let reply = helper
        .call(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"thread_info"}}))
        .await;
    assert_eq!(
        reply["result"]["isError"], true,
        "fails if an unreachable engine crashes the helper"
    );
    let ping = helper
        .call(json!({"jsonrpc":"2.0","id":2,"method":"ping"}))
        .await;
    assert_eq!(ping["result"], json!({}));
}

#[tokio::test]
async fn refuses_to_start_without_a_token_in_its_environment() {
    // Fails if the helper serves without HEARTH_MCP_TOKEN, or still accepts --token on argv.
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("none.sock");
    let socket = socket.to_string_lossy();
    for extra in [vec![], vec!["--token", "from-argv"]] {
        let status = Command::new(env!("CARGO_BIN_EXE_hearth-mcp"))
            .args(["--socket", &socket])
            .args(extra)
            .env_remove("HEARTH_MCP_TOKEN")
            .stdin(Stdio::null())
            .status()
            .await
            .unwrap();
        assert_eq!(status.code(), Some(2));
    }
}

// Fails if answering tools/list does not tell the engine, or tells it more than once.
#[tokio::test]
async fn announces_ready_once_after_the_first_tools_list() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("e.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let engine = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            BufReader::new(read).read_line(&mut line).await.unwrap();
            seen.push(serde_json::from_str::<Value>(&line).unwrap());
            write.write_all(b"{\"ok\":true}\n").await.unwrap();
            if seen.len() == 2 {
                break;
            }
        }
        seen
    });
    let mut helper = Helper::start(&socket, "secret-token");
    for id in 1..=2 {
        helper
            .call(json!({"jsonrpc":"2.0","id":id,"method":"tools/list"}))
            .await;
    }
    // A tool call is the second thing the engine hears: no second ready line before it.
    helper
        .call(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"thread_info"}}))
        .await;
    let seen = engine.await.unwrap();
    assert_eq!(seen[0], json!({"token":"secret-token","ready":true}));
    assert_eq!(seen[1]["tool"], "thread_info", "{seen:?}");
}

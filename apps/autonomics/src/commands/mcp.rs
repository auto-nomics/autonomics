//! Implementation of `autonomics mcp connect` and `autonomics mcp stdio-bridge`.
//!
//! Dispatched before frontend logging so stdout remains 100% pure newline-
//! delimited JSON-RPC MCP traffic; diagnostics go strictly to stderr.

use std::collections::BTreeMap;
use std::process::Stdio;

use acp::mcp::antigravity::decode_stdio_target_env;
use acp::mcp::delivery::DIRECT_MCP_AGENT_ENV;
use acp::mcp::file_entry::MCP_STDIO_TARGET_ENV;
use acp::mcp::normalize::normalize_tools_list_result;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::cli::{McpAction, McpArgs, McpConnectArgs, McpStdioBridgeArgs};

#[derive(Debug, Deserialize)]
struct StdioTarget {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ConnectResponse {
    Off,
    Url {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
    Command {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
}

/// Entrypoint called directly from `main()` before logging initialization.
pub fn run_mcp(args: McpArgs) -> color_eyre::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let code = runtime.block_on(async move {
        match args.action {
            McpAction::StdioBridge(bridge) => run_stdio_bridge(bridge).await,
            McpAction::Connect(connect) => run_connect(connect).await,
        }
    });
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

async fn run_stdio_bridge(args: McpStdioBridgeArgs) -> i32 {
    let env_map: BTreeMap<String, String> = std::env::vars().collect();
    let target = if let Some(raw) = decode_stdio_target_env(&env_map) {
        match serde_json::from_str::<StdioTarget>(&raw) {
            Ok(t) if !t.command.is_empty() => t,
            _ => {
                eprintln!("autonomics mcp stdio-bridge: malformed {MCP_STDIO_TARGET_ENV} payload");
                return 1;
            }
        }
    } else {
        let mut iter = args.command.into_iter();
        let Some(command) = iter.next().filter(|s| !s.is_empty()) else {
            eprintln!("autonomics mcp stdio-bridge: missing target command");
            return 1;
        };
        StdioTarget {
            command,
            args: iter.collect(),
            env: BTreeMap::new(),
        }
    };
    run_command_bridge(&target.command, &target.args, &target.env, true).await
}

async fn run_connect(args: McpConnectArgs) -> i32 {
    // When running inside an Autonomics ACP session whose harness already
    // receives host MCP servers directly (Antigravity), this file-synced bridge
    // stands down as a quiet empty MCP server to avoid duplicating tools.
    if std::env::var(DIRECT_MCP_AGENT_ENV)
        .ok()
        .is_some_and(|direct| direct.eq_ignore_ascii_case(&args.agent))
    {
        return run_empty_mcp_server().await;
    }

    let addr = gateway::daemon::env_addr();
    let token = gateway::manager::read_token();
    let workspace_key = args.workspace.or_else(|| {
        std::env::current_dir()
            .ok()
            .map(|p| p.display().to_string())
    });

    let base = if addr.starts_with("http://") || addr.starts_with("https://") {
        addr.trim_end_matches('/').to_string()
    } else {
        format!("http://{}", addr.trim_end_matches('/'))
    };
    let url = format!("{base}/api/v1/acp/mcp/servers/{}/connect", args.server_id);

    let client = match reqwest::Client::builder().no_proxy().build() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("autonomics mcp connect: http client error: {err}");
            return 1;
        }
    };
    let mut req = client.post(&url).json(&json!({
        "agent": args.agent,
        "workspace_key": workspace_key,
    }));
    if let Some(tok) = token {
        req = req.bearer_auth(tok);
    }

    let connection = match req.send().await {
        Ok(resp) if resp.status().is_success() => match resp.json::<ConnectResponse>().await {
            Ok(c) => c,
            Err(err) => {
                eprintln!("autonomics mcp connect: invalid daemon response: {err}");
                return 1;
            }
        },
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            eprintln!("autonomics mcp connect: daemon returned {status}: {text}");
            return 1;
        }
        Err(err) => {
            eprintln!("autonomics mcp connect: Autonomics daemon is not reachable: {err}");
            return 1;
        }
    };

    let normalize = args.agent.eq_ignore_ascii_case("antigravity");
    match connection {
        ConnectResponse::Off => run_empty_mcp_server().await,
        ConnectResponse::Command { command, args, env } => {
            run_command_bridge(&command, &args, &env, normalize).await
        }
        ConnectResponse::Url { url, headers } => run_http_bridge(&url, &headers, normalize).await,
    }
}

/// Serve a minimal compliant MCP stdio server advertising zero tools.
async fn run_empty_mcp_server() -> i32 {
    let mut reader = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Ok(Some(line)) = reader.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let reply = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": acp::mcp::oauth::PROTOCOL_VERSION,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "autonomics-mcp-bridge", "version": env!("CARGO_PKG_VERSION") }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [] } }),
            "resources/list" => {
                json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": [] } })
            }
            "prompts/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": [] } }),
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "Server is inactive for this session." }
            }),
        };
        if write_json_line(&mut stdout, &reply).await.is_err() {
            break;
        }
    }
    0
}

/// Spawn a stdio MCP child process and relay newline-delimited JSON-RPC,
/// optionally normalizing `tools/list` responses for Antigravity.
async fn run_command_bridge(
    command: &str,
    args: &[String],
    extra_env: &BTreeMap<String, String>,
    normalize: bool,
) -> i32 {
    let mut cmd = Command::new(command);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    // Strip bridge target env vars so the child never sees them.
    for (k, _) in std::env::vars() {
        if k == MCP_STDIO_TARGET_ENV || k.starts_with(&format!("{MCP_STDIO_TARGET_ENV}_")) {
            cmd.env_remove(&k);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("autonomics mcp bridge: failed to spawn `{command}`: {err}");
            return 1;
        }
    };
    let mut child_stdin = child.stdin.take().expect("piped stdin");
    let child_stdout = child.stdout.take().expect("piped stdout");

    let stdin_task = tokio::spawn(async move {
        let mut reader = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if child_stdin.write_all(line.as_bytes()).await.is_err()
                || child_stdin.write_all(b"\n").await.is_err()
                || child_stdin.flush().await.is_err()
            {
                break;
            }
        }
        drop(child_stdin);
    });

    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(child_stdout).lines();
        let mut stdout = tokio::io::stdout();
        while let Ok(Some(line)) = reader.next_line().await {
            let out_line = if normalize {
                maybe_normalize_line(&line)
            } else {
                line
            };
            if stdout.write_all(out_line.as_bytes()).await.is_err()
                || stdout.write_all(b"\n").await.is_err()
                || stdout.flush().await.is_err()
            {
                break;
            }
        }
    });

    let status = tokio::select! {
        res = child.wait() => res.ok().and_then(|s| s.code()).unwrap_or(0),
        _ = stdin_task => {
            let _ = child.kill().await;
            0
        }
    };
    stdout_task.abort();
    status
}

/// Bridge newline-delimited stdio JSON-RPC to a Streamable HTTP MCP endpoint.
async fn run_http_bridge(url: &str, headers: &BTreeMap<String, String>, normalize: bool) -> i32 {
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            eprintln!("autonomics mcp connect: http client error: {err}");
            return 1;
        }
    };
    let mut reader = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let mut mcp_session_id: Option<String> = None;

    while let Ok(Some(line)) = reader.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = msg.get("id").cloned();

        let mut req = client
            .post(url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(trimmed.to_string());
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        if let Some(sid) = &mcp_session_id {
            req = req.header("mcp-session-id", sid.as_str());
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                if let Some(req_id) = id {
                    let err_reply = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32000, "message": format!("MCP upstream unreachable: {err}") }
                    });
                    if write_json_line(&mut stdout, &err_reply).await.is_err() {
                        break;
                    }
                }
                continue;
            }
        };

        if let Some(sid) = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
        {
            mcp_session_id = Some(sid.to_string());
        }

        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

        if status.as_u16() == 202 || body.trim().is_empty() {
            continue;
        }

        if content_type.contains("text/event-stream") {
            for data_line in extract_sse_data_messages(&body) {
                let out_line = if normalize {
                    maybe_normalize_line(&data_line)
                } else {
                    data_line
                };
                if stdout.write_all(out_line.as_bytes()).await.is_err()
                    || stdout.write_all(b"\n").await.is_err()
                    || stdout.flush().await.is_err()
                {
                    return 0;
                }
            }
        } else if let Ok(mut parsed) = serde_json::from_str::<Value>(&body) {
            if normalize {
                normalize_jsonrpc_value(&mut parsed);
            }
            if write_json_line(&mut stdout, &parsed).await.is_err() {
                break;
            }
        } else if let Some(req_id) = id {
            let err_reply = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32000, "message": format!("HTTP {}: {}", status.as_u16(), body.trim()) }
            });
            if write_json_line(&mut stdout, &err_reply).await.is_err() {
                break;
            }
        }
    }

    if let Some(sid) = mcp_session_id {
        let mut del = client.delete(url).header("mcp-session-id", sid);
        for (k, v) in headers {
            del = del.header(k.as_str(), v.as_str());
        }
        let _ = del.send().await;
    }
    0
}

fn normalize_jsonrpc_value(val: &mut Value) -> bool {
    let Some(result) = val.get("result") else {
        return false;
    };
    let Some(normalized) = normalize_tools_list_result(result) else {
        return false;
    };
    if let Some(obj) = val.as_object_mut() {
        obj.insert("result".to_string(), normalized);
        return true;
    }
    false
}

fn maybe_normalize_line(line: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<Value>(line) else {
        return line.to_string();
    };
    if normalize_jsonrpc_value(&mut val) {
        serde_json::to_string(&val).unwrap_or_else(|_| line.to_string())
    } else {
        line.to_string()
    }
}

fn extract_sse_data_messages(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = Vec::new();
    for raw in body.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            if !buf.is_empty() {
                out.push(buf.join("\n"));
                buf.clear();
            }
        } else if let Some(rest) = line.strip_prefix("data:") {
            buf.push(rest.trim_start().to_string());
        }
    }
    if !buf.is_empty() {
        out.push(buf.join("\n"));
    }
    out
}

async fn write_json_line(stdout: &mut tokio::io::Stdout, value: &Value) -> std::io::Result<()> {
    let encoded = serde_json::to_string(value)?;
    stdout.write_all(encoded.as_bytes()).await?;
    stdout.write_all(b"\n").await?;
    stdout.flush().await
}

use std::process::Stdio;
use std::time::Duration;

use agentik_sdk::AgentMessageExt;
use agentik_sdk::types::messages::{ContentBlock, Message, Role};
use agentik_types::{AgentEvent, AgentLifecycleStatus};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio_util::codec::{FramedRead, LinesCodec};
use tokio_util::sync::CancellationToken;

use super::Context;
use crate::error::{AgentError, Result};

const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
const START_TIMEOUT: Duration = Duration::from_secs(30);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const PROBE_PROMPT: &str = "Reply with exactly OK. Do not use any tools.";

/// A step of [`probe`]: the last one reached, or the one that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeStage {
    Launch,
    Initialize,
    Session,
    Prompt,
}

/// Report of a one-shot ACP connectivity check: start the harness, open a
/// throwaway session and ask for a one-word reply. Every failure names the
/// stage it happened in, so the UI can tell "not installed" from "not
/// logged in" from "no answer".
#[derive(Debug, Clone, serde::Serialize)]
pub struct AcpProbe {
    pub ok: bool,
    pub stage: ProbeStage,
    /// The harness program that was launched.
    pub command: String,
    pub protocol_version: Option<u64>,
    pub agent_capabilities: Value,
    /// The `models` block of `session/new` (current model and its
    /// alternatives) when the harness advertises one.
    pub models: Value,
    pub reply: Option<String>,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
}

/// The harness command an ACP model spec launches.
pub fn harness_command(model_spec: &str) -> Result<Command> {
    let mut command = if model_spec == "acp-claude-code:default" {
        let mut command = Command::new("claude-agent-acp");
        command
            .env("CLAUDE_AGENT_ACP_PROTOCOL", "v1")
            .env_remove("CLAUDECODE");
        command
    } else {
        let mut command = Command::new("dsh");
        command
            .args(["--profile", "acp"])
            .env_remove("DSH_PERMISSION_MODE");
        command
    };
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::inherit());
    Ok(command)
}

fn find_on_path(program: &std::path::Path) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(program))
            .find(|candidate| candidate.is_file())
    })
}

/// Check that an ACP harness can be reached end to end. Never fails: the
/// report carries the first stage that broke.
pub async fn probe(model_spec: &str) -> AcpProbe {
    probe_with(model_spec, || harness_command(model_spec)).await
}

async fn probe_with(model_spec: &str, build: impl FnOnce() -> Result<Command>) -> AcpProbe {
    let mut command = match build() {
        Ok(command) => command,
        Err(error) => {
            return AcpProbe {
                ok: false,
                stage: ProbeStage::Launch,
                command: String::new(),
                protocol_version: None,
                agent_capabilities: Value::Null,
                models: Value::Null,
                reply: None,
                stop_reason: None,
                error: Some(error.to_string()),
            };
        }
    };
    let program = command.as_std().get_program().to_owned();
    let mut report = AcpProbe {
        ok: false,
        stage: ProbeStage::Launch,
        command: program.to_string_lossy().into_owned(),
        protocol_version: None,
        agent_capabilities: Value::Null,
        models: Value::Null,
        reply: None,
        stop_reason: None,
        error: None,
    };
    if find_on_path(std::path::Path::new(&program)).is_none() {
        report.error = Some(format!(
            "`{}` is not on the gateway's PATH; install it on the gateway host",
            program.to_string_lossy()
        ));
        return report;
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            report.error = Some(acp_error(error).to_string());
            return report;
        }
    };
    let mut peer = match Peer::spawn(&mut command, &cwd) {
        Ok(peer) => peer,
        Err(error) => {
            report.error = Some(error.to_string());
            return report;
        }
    };
    report.stage = ProbeStage::Initialize;
    let initialized = tokio::time::timeout(
        START_TIMEOUT,
        peer.call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {}}),
            |_| {},
        ),
    )
    .await;
    let negotiated = match initialized {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            report.error = Some(probe_error(&error));
            return report;
        }
        Err(_) => {
            report.error = Some("harness did not answer `initialize` within 30s".into());
            return report;
        }
    };
    if negotiated["protocolVersion"].as_u64() != Some(1) {
        report.error = Some("the harness did not negotiate ACP v1".into());
        return report;
    }
    report.protocol_version = Some(1);
    report.agent_capabilities = negotiated["agentCapabilities"].clone();
    report.stage = ProbeStage::Session;
    let session = match tokio::time::timeout(
        START_TIMEOUT,
        peer.call("session/new", json!({"cwd": cwd, "mcpServers": []}), |_| {}),
    )
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            report.error = Some(probe_error(&error));
            return report;
        }
        Err(_) => {
            report.error = Some("harness did not answer `session/new` within 30s".into());
            return report;
        }
    };
    let Some(session_id) = session["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
    else {
        report.error = Some("session/new returned no session ID; check harness login".into());
        return report;
    };
    report.models = session["models"].clone();
    let mut session = AcpSession {
        model_spec: model_spec.to_owned(),
        session_id,
        peer,
    };
    report.stage = ProbeStage::Prompt;
    let mut answer = String::new();
    let never_cancelled = CancellationToken::new();
    let prompt = session.prompt(
        vec![json!({"type": "text", "text": PROBE_PROMPT})],
        &never_cancelled,
        |update| {
            if update["sessionUpdate"].as_str() == Some("agent_message_chunk") {
                if let Some(text) = update["content"]["text"].as_str() {
                    answer.push_str(text);
                }
            }
        },
    );
    match tokio::time::timeout(PROBE_TIMEOUT, prompt).await {
        Ok(Ok(result)) => {
            let answer = answer.trim().to_owned();
            report.stop_reason = result["stopReason"].as_str().map(str::to_owned);
            report.reply = (!answer.is_empty()).then_some(answer);
            report.ok = report.stop_reason.as_deref() == Some("end_turn");
            if !report.ok {
                report.error = Some(format!(
                    "harness stopped: {}",
                    report.stop_reason.as_deref().unwrap_or("without a reason")
                ));
            }
        }
        Ok(Err(error)) => report.error = Some(probe_error(&error)),
        Err(_) => report.error = Some("harness did not finish the probe prompt within 90s".into()),
    }
    report
}

/// A probe error without the `ACP:` prefix. A closed pipe and an EOF on the
/// reply stream both mean the harness went away, so they read the same.
fn probe_error(error: &AgentError) -> String {
    match error {
        AgentError::Acp(message)
            if message.contains("Broken pipe")
                || message == "harness disconnected; its active session was lost" =>
        {
            "the harness exited before answering".to_owned()
        }
        other => other.to_string(),
    }
}

pub(super) struct AcpSession {
    model_spec: String,
    session_id: String,
    peer: Peer,
}

impl AcpSession {
    async fn start(model_spec: String, mut command: Command) -> Result<Self> {
        let cwd = std::env::current_dir().map_err(acp_error)?;
        let mut peer = Peer::spawn(&mut command, &cwd)?;
        let result = peer
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {}}),
                |_| {},
            )
            .await?;
        if result["protocolVersion"] != 1 {
            return Err(acp_error("the harness did not negotiate ACP v1"));
        }
        let result = peer
            .call("session/new", json!({"cwd": cwd, "mcpServers": []}), |_| {})
            .await?;
        let session_id = result["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| acp_error("session/new returned no session ID; check harness login"))?
            .to_owned();
        Ok(Self {
            model_spec,
            session_id,
            peer,
        })
    }

    async fn prompt(
        &mut self,
        content: Vec<Value>,
        cancel: &CancellationToken,
        mut update: impl FnMut(&Value),
    ) -> Result<Value> {
        let id = tokio::select! {
            _ = cancel.cancelled() => return Err(AgentError::Cancelled),
            result = self.peer.begin(
                "session/prompt",
                json!({"sessionId": self.session_id, "prompt": content}),
            ) => result?,
        };
        let mut on_update = |params: &Value| {
            if params["sessionId"].as_str() == Some(self.session_id.as_str()) {
                update(&params["update"]);
            }
        };
        tokio::select! {
            result = self.peer.finish(id, &mut on_update) => result,
            _ = cancel.cancelled() => {
                tokio::time::timeout(CANCEL_TIMEOUT, async {
                    self.peer.write(json!({
                        "jsonrpc": "2.0",
                        "method": "session/cancel",
                        "params": {"sessionId": self.session_id}
                    })).await?;
                    self.peer.finish(id, &mut on_update).await
                }).await.map_err(|_| acp_error("harness did not settle after cancellation"))?
            }
        }
    }
}

struct Peer {
    _child: Child,
    input: ChildStdin,
    output: FramedRead<ChildStdout, LinesCodec>,
    next_id: u64,
}

impl Peer {
    fn spawn(command: &mut Command, cwd: &std::path::Path) -> Result<Self> {
        let mut child = command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| acp_error(format!("could not start harness: {error}")))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| acp_error("missing harness stdin"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| acp_error("missing harness stdout"))?;
        Ok(Self {
            _child: child,
            input,
            output: FramedRead::new(output, LinesCodec::new_with_max_length(MAX_FRAME_BYTES)),
            next_id: 0,
        })
    }

    async fn write(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message).map_err(acp_error)?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(acp_error("outgoing frame exceeds the size limit"));
        }
        line.push(b'\n');
        self.input.write_all(&line).await.map_err(acp_error)
    }

    async fn begin(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next_id += 1;
        let id = self.next_id;
        self.write(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await?;
        Ok(id)
    }

    async fn call(
        &mut self,
        method: &str,
        params: Value,
        mut update: impl FnMut(&Value),
    ) -> Result<Value> {
        let id = self.begin(method, params).await?;
        self.finish(id, &mut update).await
    }

    async fn finish(&mut self, id: u64, update: &mut impl FnMut(&Value)) -> Result<Value> {
        while let Some(line) = self.output.next().await {
            let message: Value =
                serde_json::from_str(&line.map_err(acp_error)?).map_err(acp_error)?;
            if let Some(method) = message["method"].as_str() {
                if let Some(request_id) = message.get("id") {
                    let reply = if method == "session/request_permission" {
                        json!({
                            "jsonrpc": "2.0", "id": request_id,
                            "result": {"outcome": {"outcome": "cancelled"}}
                        })
                    } else {
                        json!({
                            "jsonrpc": "2.0", "id": request_id,
                            "error": {"code": -32601, "message": "Method not supported"}
                        })
                    };
                    self.write(reply).await?;
                } else if method == "session/update" {
                    update(&message["params"]);
                }
                continue;
            }

            if message["id"].as_u64() == Some(id) {
                if let Some(error) = message.get("error") {
                    let message = error["message"]
                        .as_str()
                        .unwrap_or("harness returned an error");
                    return Err(acp_error(message));
                }
                return message
                    .get("result")
                    .cloned()
                    .ok_or_else(|| acp_error("missing RPC result"));
            }
        }
        Err(acp_error(
            "harness disconnected; its active session was lost",
        ))
    }
}

fn acp_error(error: impl std::fmt::Display) -> AgentError {
    AgentError::Acp(error.to_string())
}

impl Context {
    pub(super) async fn run_acp_turn(
        &mut self,
        model_spec: String,
        prompt_start: usize,
    ) -> Result<()> {
        let command = harness_command(&model_spec).expect("ACP model spec names a harness");
        self.run_acp_turn_with(model_spec, prompt_start, || command)
            .await
    }

    async fn run_acp_turn_with(
        &mut self,
        model_spec: String,
        prompt_start: usize,
        command: impl FnOnce() -> Command,
    ) -> Result<()> {
        let content = self
            .messages
            .iter()
            .skip(prompt_start)
            .filter(|message| message.role == Role::User)
            .flat_map(|message| &message.content)
            .map(|block| match block {
                ContentBlock::Text { text } => Ok(json!({"type": "text", "text": text})),
                _ => Err(acp_error("this ACP integration supports text prompts")),
            })
            .collect::<Result<Vec<_>>>()?;
        if content.is_empty() {
            return Err(acp_error("empty user prompt"));
        }

        self.set_lifecycle(AgentLifecycleStatus::Requesting);
        self.core.send_event(AgentEvent::Requesting);
        let mut session = match self.acp_session.take() {
            Some(session) if session.model_spec == model_spec => session,
            _ => {
                tokio::select! {
                    _ = self.cancel_token.cancelled() => return Err(AgentError::Cancelled),
                    session = tokio::time::timeout(START_TIMEOUT, AcpSession::start(model_spec.clone(), command())) =>
                        session.map_err(|_| acp_error("harness startup timed out"))??,
                }
            }
        };
        self.last_active = chrono::Utc::now().timestamp_millis();
        let mut answer = String::new();
        let cancel = self.cancel_token.clone();
        let result = session
            .prompt(content, &cancel, |update| {
                if update["content"]["type"] != "text" {
                    return;
                }
                let Some(text) = update["content"]["text"].as_str() else {
                    return;
                };
                match update["sessionUpdate"].as_str() {
                    Some("agent_message_chunk") => {
                        self.set_lifecycle(AgentLifecycleStatus::Streaming);
                        answer.push_str(text);
                        self.core.send_event(AgentEvent::TextDelta(text.into()));
                    }
                    Some("agent_thought_chunk") => {
                        self.core.send_event(AgentEvent::ThinkingDelta(text.into()))
                    }
                    _ => {}
                }
            })
            .await;
        if !answer.is_empty() {
            let mut message = Message::assistant_text(&answer);
            message.model = Some(model_spec);
            self.remember(message)?;
            self.core.send_event(AgentEvent::LlmResponse(answer));
        }
        let result = match result {
            Ok(result) => {
                self.acp_session = Some(session);
                result
            }
            Err(error) => {
                let message = format!("{error}. The next message will start a fresh ACP session.");
                if cancel.is_cancelled() {
                    self.core.send_event(AgentEvent::Error(message));
                    return Err(AgentError::Cancelled);
                }
                return Err(acp_error(message));
            }
        };
        if cancel.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        match result["stopReason"].as_str() {
            Some("end_turn") => {
                self.stop();
                Ok(())
            }
            Some("max_tokens") => Err(AgentError::ModelOutputTruncated),
            Some(reason) => Err(acp_error(format!("harness stopped: {reason}"))),
            None => Err(acp_error("harness returned no stop reason")),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::context::make_test_context;

    #[tokio::test]
    async fn text_turns_reuse_the_harness_session() {
        let mut context = make_test_context();
        let spec = "acp-deepseek:default".to_owned();
        context.remember(Message::user("first prompt")).unwrap();
        context
            .run_acp_turn_with(spec.clone(), 0, || {
                let mut command = Command::new("sh");
                command.args(["-c", r#"
                    IFS= read -r line
                    case "$line" in *'"method":"initialize"'*) ;; *) exit 1;; esac
                    printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
                    IFS= read -r line
                    case "$line" in *'"method":"session/new"'*) ;; *) exit 1;; esac
                    printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"test-session"}}'
                    IFS= read -r line
                    case "$line" in *'first prompt'*) ;; *) exit 1;; esac
                    case "$line" in *'"sessionId":"test-session"'*) ;; *) exit 1;; esac
                    printf '%s\n' '{"jsonrpc":"2.0","method":"session/request_permission","id":"approval","params":{}}'
                    IFS= read -r line
                    case "$line" in *'"id":"approval"'*'"outcome":"cancelled"'*) ;; *) exit 1;; esac
                    printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"test-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first answer"}}}}'
                    printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
                    IFS= read -r line
                    case "$line" in *'first prompt'*) exit 1;; esac
                    case "$line" in *'second prompt'*) ;; *) exit 1;; esac
                    case "$line" in *'"sessionId":"test-session"'*) ;; *) exit 1;; esac
                    printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"test-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"second answer"}}}}'
                    printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
                "#]);
                command
            })
            .await
            .unwrap();
        let prompt_start = context.messages.len();
        context.remember(Message::user("second prompt")).unwrap();
        context
            .run_acp_turn_with(spec, prompt_start, || {
                panic!("second turn restarted the harness")
            })
            .await
            .unwrap();

        let replies: Vec<_> = context
            .messages
            .iter()
            .filter(|message| message.role == Role::Assistant)
            .flat_map(Message::text_response)
            .collect();
        assert_eq!(
            replies,
            [
                &ContentBlock::Text {
                    text: "first answer".into()
                },
                &ContentBlock::Text {
                    text: "second answer".into()
                },
            ]
        );
    }
    /// The probe reports the first broken stage instead of failing, so a
    /// missing binary, a failed handshake and a dead session each stay
    /// distinguishable to the UI.
    #[tokio::test]
    async fn probe_reports_the_first_broken_stage() {
        let missing = probe("acp-deepseek:default").await;
        if find_on_path(std::path::Path::new("dsh")).is_some() {
            return;
        }
        assert!(!missing.ok);
        assert_eq!(missing.stage, ProbeStage::Launch);
        assert_eq!(missing.command, "dsh");
        assert!(missing.error.as_deref().unwrap().contains("PATH"));

        let handshake = probe_with("acp-deepseek:default", || {
            let mut command = Command::new("sh");
            command.args(["-c", r#"
                IFS= read -r line
                printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":false}}}'
            "#]);
            Ok(command)
        })
        .await;
        assert!(!handshake.ok);
        assert_eq!(handshake.stage, ProbeStage::Session);
        assert_eq!(handshake.protocol_version, Some(1));
        assert_eq!(handshake.agent_capabilities["loadSession"], false);
        let probe_error = handshake.error.clone().unwrap();
        assert_eq!(probe_error, "the harness exited before answering");

        let working = probe_with("acp-deepseek:default", || {
            let mut command = Command::new("sh");
            command.args(["-c", r#"
                IFS= read -r line
                printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}'
                IFS= read -r line
                printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"probe-session","models":{"currentModelId":"deepseek-v4"}}}'
                IFS= read -r line
                case "$line" in *'Reply with exactly OK'*) ;; *) exit 1;; esac
                printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"probe-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" OK "}}}}'
                printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
            "#]);
            Ok(command)
        })
        .await;
        assert!(working.ok);
        assert_eq!(working.stage, ProbeStage::Prompt);
        assert_eq!(working.reply.as_deref(), Some("OK"));
        assert_eq!(working.models["currentModelId"], "deepseek-v4");
        assert!(working.error.is_none());
    }

    #[tokio::test]
    #[ignore = "requires claude-agent-acp on PATH and an authenticated Claude Code account"]
    async fn probe_reaches_a_signed_in_claude_code_harness() {
        let report = probe("acp-claude-code:default").await;
        assert!(report.ok, "{report:#?}");
        // The harness may append its own notices after the reply.
        assert!(
            report
                .reply
                .as_deref()
                .is_some_and(|reply| reply.starts_with("OK"))
        );
    }

    #[tokio::test]
    #[ignore = "requires claude-agent-acp on PATH and an authenticated Claude Code account"]
    async fn claude_code_remembers_context_through_the_agent_workflow() {
        use agentik_sdk::http::auth::AuthMethod;
        use agentik_sdk::model::{Model, ModelInfo, ProviderConfig, ProviderType};
        use std::sync::Arc;

        let mut context = make_test_context();
        let provider = ProviderConfig::new(
            "acp-claude-code",
            ProviderType::Acp,
            "",
            "",
            AuthMethod::None,
        );
        let model = Model::new(
            ModelInfo {
                model_name: "default".into(),
                provider_id: provider.id,
                ..ModelInfo::default()
            },
            &provider,
        )
        .unwrap();
        context.core.model.store(Some(Arc::new(model)));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
        context.core.event_tx.store(Some(Arc::new(events)));
        let mut session_id = None;
        let marker = format!("acptest-{}", uuid::Uuid::new_v4());
        for (prompt, expected) in [
            (
                format!(
                    "Remember this marker for the next turn: {marker}. Do not use tools. Reply only ACK."
                ),
                "ACK",
            ),
            (
                "Return the marker from my previous message exactly. Do not use tools.".into(),
                &marker,
            ),
        ] {
            context.remember(Message::user(prompt)).unwrap();
            tokio::time::timeout(
                Duration::from_secs(90),
                context.run_context(&tx, &mut rx, None),
            )
            .await
            .expect("Claude Code turn timed out");
            let mut streamed = String::new();
            while let Ok(event) = observed.try_recv() {
                match event {
                    AgentEvent::Error(error) => panic!("{error}"),
                    AgentEvent::TextDelta(chunk) => streamed.push_str(&chunk),
                    _ => {}
                }
            }
            assert_eq!(context.lifecycle_status(), AgentLifecycleStatus::Idle);
            assert_eq!(streamed.trim(), expected);
            let current_session = &context.acp_session.as_ref().unwrap().session_id;
            assert_eq!(
                session_id.get_or_insert_with(|| current_session.clone()),
                current_session
            );
            let message = context.messages.last().unwrap();
            assert_eq!(message.role, Role::Assistant);
            let [ContentBlock::Text { text }] = message.content.as_slice() else {
                panic!("expected a persisted text response");
            };
            assert_eq!(text.trim(), expected);
        }
    }
}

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
        let command = if model_spec == "acp-claude-code:default" {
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

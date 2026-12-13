//! Branching a conversation: a new agent whose context is a copy of its
//! parent's, up to one message in it.
//!
//! The copy is written to storage before the child starts. An agent restores
//! its bound context on start, so the child comes up already holding the
//! conversation, with nothing special in the agent itself.

use agentik_core::storage::{AgentRecord, AgentStorage, StorageError};
use agentik_sdk::types::messages::{ContentBlock, Role};
use agentik_types::AgentPath;
use uuid::Uuid;

use crate::control::{BRANCH_NAME_TAKEN, ForkRequest, ForkRole};

/// Write the branched context for `child_path` and return the child's id.
pub(super) async fn seed_branch(
    storage: &dyn AgentStorage,
    parent_path: &str,
    child_path: &AgentPath,
    fork: &ForkRequest,
) -> Result<Uuid, String> {
    let parent = storage
        .get_agent_by_name(parent_path)
        .await
        .map_err(|e| format!("could not read the parent agent: {e}"))?
        .ok_or_else(|| "the agent has no stored identity yet".to_string())?;
    let parent_context = storage
        .agent_context_id(parent.id)
        .await
        .map_err(|e| format!("could not read the agent's context: {e}"))?
        .ok_or_else(|| "the agent has not started a conversation yet".to_string())?;
    let conversation = storage
        .get_transcript_messages(parent_context)
        .await
        .map_err(|e| format!("could not read the conversation: {e}"))?;
    let prefix = cut(&conversation, fork)?;

    // Nothing is written until it is known the name is free.
    let child_id = match storage
        .get_agent_by_name(child_path.as_str())
        .await
        .map_err(|e| format!("could not read the agent registry: {e}"))?
    {
        Some(record) => {
            let bound = storage
                .agent_context_id(record.id)
                .await
                .map_err(|e| format!("could not read the agent's context: {e}"))?;
            if bound.is_some() {
                return Err(BRANCH_NAME_TAKEN.to_string());
            }
            record.id
        }
        None => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let id = Uuid::new_v4();
            storage
                .upsert_agent(AgentRecord {
                    id,
                    name: child_path.as_str().to_string(),
                    // The child is of the same kind and preferences as its parent.
                    config_json: parent.config_json.clone(),
                    created_at: now,
                    last_active: now,
                })
                .await
                .map_err(|e| format!("could not register the branch: {e}"))?;
            id
        }
    };

    let context = Uuid::new_v4();
    storage
        .start_session(child_id, context)
        .await
        .map_err(|e| format!("could not start the branch's context: {e}"))?;
    for message in &prefix {
        storage
            .append_message(context, message)
            .await
            .map_err(|e| format!("could not copy the conversation: {e}"))?;
    }
    let title = format!(
        "分支 · {}",
        parent_path.rsplit('/').next().unwrap_or(parent_path)
    );
    let _ = storage.update_session_title(context, &title).await;
    let fork_point = prefix
        .last()
        .map(|message| message.id.as_str())
        .unwrap_or("");
    storage
        .set_session_lineage(context, Some(parent_context), Some(fork_point))
        .await
        .map_err(|e| format!("could not record the branch's origin: {e}"))?;
    match storage.bind_agent_context(child_id, context).await {
        Ok(()) => Ok(child_id),
        Err(StorageError::RecoveryRequired(_)) => Err(BRANCH_NAME_TAKEN.to_string()),
        Err(e) => Err(format!("could not bind the branch's context: {e}")),
    }
}

/// The part of the conversation a branch at `fork` starts from.
///
/// A branch at a message holds the conversation up to and including that
/// message, and then goes on to the end of the exchange it belongs to: an
/// assistant's reply to it, the tool results answering that reply, and the
/// assistant's word after them. A conversation is not continued from the
/// middle of an exchange, where a message is still waiting for its answer.
fn cut(
    conversation: &[agentik_sdk::types::messages::Message],
    fork: &ForkRequest,
) -> Result<Vec<agentik_sdk::types::messages::Message>, String> {
    if conversation.is_empty() {
        return Err("the conversation has no messages to branch from".to_string());
    }
    let missing =
        || "that message is no longer in the conversation; reload it and try again".to_string();
    let mut end = match fork.message_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => conversation
            .iter()
            .position(|message| message.id == id)
            .ok_or_else(missing)?,
        None => {
            let role = match fork.role {
                ForkRole::User => Role::User,
                ForkRole::Assistant => Role::Assistant,
            };
            conversation
                .iter()
                .enumerate()
                .filter(|(_, message)| message.role == role)
                .nth(fork.ordinal.saturating_sub(1))
                .map(|(at, _)| at)
                .ok_or_else(missing)?
        }
    };
    // A message is settled when the turn has had its final word.
    let settled = |message: &agentik_sdk::types::messages::Message| {
        message.role == Role::Assistant
            && !message
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolUse { .. }))
    };
    while !settled(&conversation[end]) {
        match conversation.get(end + 1) {
            Some(_) => end += 1,
            None => break,
        }
    }
    Ok(conversation[..=end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentik_sdk::message_ext::AgentMessageExt;
    use agentik_sdk::types::messages::Message;

    fn user(text: &str) -> Message {
        Message::user(text)
    }

    fn tool_use(id: &str) -> Message {
        Message::assistant_tool_use(id, "lookup", serde_json::json!({}))
    }

    fn tool_result(id: &str) -> Message {
        Message::tool_result(id, "found", false)
    }

    #[test]
    fn a_branch_holds_the_conversation_up_to_its_message() {
        let conversation = vec![
            user("one"),
            Message::assistant_text("a"),
            user("two"),
            Message::assistant_text("b"),
        ];
        let at = |ordinal| ForkRequest {
            message_id: None,
            role: ForkRole::User,
            ordinal,
        };

        assert_eq!(
            cut(&conversation, &at(1)).unwrap().len(),
            2,
            "up to and including the first user message"
        );
        assert_eq!(cut(&conversation, &at(2)).unwrap().len(), 4);
        assert!(
            cut(&conversation, &at(3)).is_err(),
            "there is no third user message"
        );

        let assistant = ForkRequest {
            message_id: None,
            role: ForkRole::Assistant,
            ordinal: 1,
        };
        assert_eq!(cut(&conversation, &assistant).unwrap().len(), 2);
        assert!(cut(&[], &at(1)).is_err(), "nothing to branch from");
    }

    #[test]
    fn tool_results_answering_the_last_message_are_part_of_the_branch() {
        let conversation = vec![
            user("look it up"),
            tool_use("t1"),
            tool_result("t1"),
            Message::assistant_text("done"),
        ];
        let at = ForkRequest {
            message_id: None,
            role: ForkRole::Assistant,
            ordinal: 1,
        };
        // The first assistant message asked for a tool: its answer is kept,
        // so the branch does not end on an unanswered request.
        // The reply, its results, and the assistant's final word after them.
        assert_eq!(cut(&conversation, &at).unwrap().len(), 4);
        // A message id names the message exactly.
        let done = conversation[3].clone();
        let by_id = ForkRequest {
            message_id: Some(done.id.clone()),
            role: ForkRole::User,
            ordinal: 1,
        };
        assert_eq!(cut(&conversation, &by_id).unwrap().len(), 4);
        let missing = ForkRequest {
            message_id: Some("no-such-message".into()),
            role: ForkRole::User,
            ordinal: 1,
        };
        assert!(cut(&conversation, &missing).is_err());
    }

    /// End to end, in process: a conversation is branched at its first user
    /// message; the new agent comes up holding that part of it, and its
    /// context says where it came from.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_branched_agent_starts_with_the_copied_conversation() {
        use std::time::Duration;

        use agentik_types::{AgentEvent, AgentPath};

        use super::super::test_support::{activation_mock_model, config, register_agent_at};
        use crate::host::{HostEvent, NextEvent, RuntimeHost};

        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        cfg.use_memory = false;
        cfg.generate_memory = false;
        let mut host = RuntimeHost::open(&cfg).await.unwrap();
        let model = activation_mock_model("branch-test");
        host.set_model(model.clone());
        register_agent_at(&mut host, "/root/parent", model).await;

        // One turn, so the parent has something to branch from.
        let control = host.control();
        let delivery = tokio::spawn(async move {
            control
                .deliver_message_tracked("/root/parent", "hello")
                .await
        });
        host.recv_and_process_command().await;
        tokio::time::timeout(Duration::from_secs(20), async {
            while !matches!(host.recv_next().await, NextEvent::Agent((at, AgentEvent::Done)) if at == "/root/parent") {}
        })
        .await
        .expect("the parent's turn finishes");
        assert_eq!(delivery.await.unwrap(), Some(Ok(())));
        // The turn's messages are written by a background worker.
        tokio::time::sleep(Duration::from_millis(300)).await;

        let parent_path = AgentPath::try_from("/root/parent").unwrap();
        let control = host.control();
        let branch = tokio::spawn(async move {
            control
                .branch_agent(
                    "branch",
                    &parent_path,
                    agentik_core::AgentProfileConfig::new(agentik_core::AgentKind::Researcher),
                    None,
                    ForkRequest {
                        message_id: None,
                        role: ForkRole::User,
                        ordinal: 1,
                    },
                )
                .await
        });
        host.recv_and_process_command().await; // Spawn
        host.recv_and_process_command().await; // SpawnNotice::Activated
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match host.recv_next().await {
                    NextEvent::Host(HostEvent::AgentRegistered { path, .. })
                        if path.as_str() == "/root/parent/branch" =>
                    {
                        break;
                    }
                    NextEvent::Host(HostEvent::AgentRegistered { .. }) | NextEvent::Host(_) => {
                        continue;
                    }
                    _ => continue,
                }
            }
        })
        .await
        .expect("the branch is registered");
        assert_eq!(branch.await.unwrap().unwrap(), "/root/parent/branch");

        let storage = host.storage();
        let parent = storage
            .get_agent_by_name("/root/parent")
            .await
            .unwrap()
            .unwrap();
        let parent_context = storage.agent_context_id(parent.id).await.unwrap().unwrap();
        let child = storage
            .get_agent_by_name("/root/parent/branch")
            .await
            .unwrap()
            .unwrap();
        let context = storage.agent_context_id(child.id).await.unwrap().unwrap();
        let copied = storage.get_transcript_messages(context).await.unwrap();
        let original = storage
            .get_transcript_messages(parent_context)
            .await
            .unwrap();
        // The whole first exchange: the user's message and the assistant's
        // reply. The parent kept both.
        assert_eq!(copied.len(), 2, "the first exchange, whole");
        assert_eq!(copied.len(), original.len());
        assert_eq!(
            copied[0].id, original[0].id,
            "the copy keeps the message ids"
        );
        assert_eq!(copied[1].content, original[1].content);
        assert_eq!(copied[1].id, original[1].id);

        let record = storage
            .list_session_records(child.id)
            .await
            .unwrap()
            .remove(0);
        assert_eq!(record.parent_session_id, Some(parent_context));
        assert_eq!(
            record.fork_point_message_id.as_deref(),
            original.last().map(|message| message.id.as_str()),
            "the branch ends on the last message of the exchange"
        );

        // The name belongs to that conversation now — both in storage and while
        // the branch is still live in the registry.
        let again = seed_branch(
            storage.as_ref(),
            "/root/parent",
            &AgentPath::try_from("/root/parent/branch").unwrap(),
            &ForkRequest {
                message_id: None,
                role: ForkRole::User,
                ordinal: 1,
            },
        )
        .await;
        assert_eq!(again.unwrap_err(), BRANCH_NAME_TAKEN);

        let control = host.control();
        let parent_for_retry = AgentPath::try_from("/root/parent").unwrap();
        let live_conflict = tokio::spawn(async move {
            control
                .branch_agent(
                    "branch",
                    &parent_for_retry,
                    agentik_core::AgentProfileConfig::new(agentik_core::AgentKind::Researcher),
                    None,
                    ForkRequest {
                        message_id: None,
                        role: ForkRole::User,
                        ordinal: 1,
                    },
                )
                .await
        });
        host.recv_and_process_command().await; // Spawn rejects live collision
        assert_eq!(live_conflict.await.unwrap().unwrap_err(), BRANCH_NAME_TAKEN);
    }
}

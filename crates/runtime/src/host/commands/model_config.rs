//! Per-agent model and runtime-config commands: model hot-swap, runtime
//! override application (with the memory-pipeline kick on first enable),
//! and model introspection.

use std::sync::Arc;

use agentik_sdk::model::Model;

use super::super::RuntimeHost;
use super::super::relay::AgentCommand;

impl RuntimeHost {
    /// `HostCommand::SetAgentModel` — forward the new selection to the
    /// relay and broadcast the change on the host event stream.
    pub(super) fn handle_set_agent_model(
        &mut self,
        name: String,
        binding: crate::model_actor::ModelBinding,
    ) {
        // Capture the spec from the payload before the relay takes
        // ownership — the async slot store must not race the event.
        let model = binding.placeholder();
        let spec = model.model_spec();
        let context_length = model.model_info.context_length;
        let resolved = self.resolve_agent(&name);
        // Recorded host-side: the relay applies the binding asynchronously,
        // and the group must be reportable before the first turn runs.
        let group = binding.group_name().map(str::to_string);
        if let Some(key) = resolved.as_ref()
            && let Some(entry) = self.agents.get_mut(key)
        {
            entry.group = group;
        }
        self.send_agent_command(&name, AgentCommand::SetModel(binding));
        if let Some(path) = resolved {
            self.emit_host_event(crate::host::HostEvent::AgentModelChanged {
                path,
                spec,
                context_length,
            });
        }
    }

    /// `HostCommand::SetAgentRuntimeConfig` — merge the overrides into
    /// the effective runtime config; enabling memory generation on a
    /// root agent kicks a one-shot memory pipeline run.
    pub(super) fn handle_set_agent_runtime_config(
        &mut self,
        name: String,
        overrides: agentik_core::AgentRuntimeOverrides,
        reply_tx: tokio::sync::oneshot::Sender<
            std::result::Result<agentik_core::AgentRuntimeConfig, String>,
        >,
    ) {
        let defaults = self.infra.memory.runtime_config();
        let resolved = self.resolve_agent(&name).and_then(|key| {
            self.agents.get(&key).map(|entry| {
                let previous = entry.memory.runtime_config();
                let mut config = defaults;
                if let Some(enabled) = overrides.use_memory {
                    config.use_memory = enabled;
                }
                if let Some(enabled) = overrides.generate_memory {
                    config.generate_memory = enabled;
                }
                if let Some(effort) = overrides.reasoning_effort {
                    config.reasoning_effort = Some(effort);
                }
                entry.memory.set_runtime_config(config);
                if !previous.generate_memory
                    && config.generate_memory
                    && agentik_types::AgentPath::try_from(key.as_str()).is_ok_and(|path| {
                        self.infra
                            .memory
                            .effective_memory_config()
                            .is_root_agent(&path)
                    })
                    && let Some(agent_id) = entry.info.agent_id
                {
                    let storage = agentik_core::memory::agent_storage_memory_source(
                        self.infra.storage.clone(),
                    );
                    let memory = Arc::clone(&entry.memory);
                    let model = Arc::clone(&entry.model);
                    let task_name = format!("memory_runtime_update::{key}");
                    let _ = agentik_core::supervise::spawn_safe(
                        &self.infra.runtime_handle,
                        &task_name,
                        agentik_core::memory::run_memory_pipeline(agent_id, storage, memory, model),
                    );
                }
                config
            })
        });
        let reply = resolved.ok_or_else(|| format!("agent `{name}` not found"));
        let _ = reply_tx.send(reply);
    }

    /// `HostCommand::GetAgentModel` — the model serving requests, its
    /// context length, the effort a request would send, and the strategy
    /// group behind it when the agent runs on one.
    pub(super) fn handle_get_agent_model(
        &mut self,
        name: String,
        reply_tx: tokio::sync::oneshot::Sender<Option<crate::control::AgentModelInfo>>,
    ) {
        let resolved = self.resolve_agent(&name);
        let info = resolved
            .as_ref()
            .and_then(|key| self.agents.get(key))
            .and_then(|entry| {
                // A turn pinned to a group member reports that member.
                let route = entry.route.load_full();
                let (spec, context_length, effort) = match route.as_deref() {
                    Some(route) => (
                        route.member.clone(),
                        route.context_length,
                        effort_from_facts(
                            entry,
                            route.supports_thinking,
                            route.thinking_required,
                            route.thinking_enabled,
                        ),
                    ),
                    None => {
                        let model = entry.model.load_full()?;
                        let info = &model.model_info;
                        (
                            model.model_spec(),
                            info.context_length,
                            effective_reasoning_effort(entry, &model),
                        )
                    }
                };
                Some(crate::control::AgentModelInfo {
                    spec,
                    context_length,
                    reasoning_effort: effort,
                    // A turn that already ran names the group it routed
                    // through (the current name); before that, the one
                    // the agent was configured with.
                    group: route
                        .as_ref()
                        .map(|route| route.group_name.clone())
                        .or_else(|| entry.group.clone()),
                    switch_reason: route.as_ref().map(|route| route.reason.clone()),
                })
            });
        let _ = reply_tx.send(info);
    }
}

/// [`effective_reasoning_effort`] over facts copied off the model.
fn effort_from_facts(
    entry: &super::super::relay::AgentEntry,
    supports_thinking: bool,
    thinking_required: bool,
    thinking_enabled: bool,
) -> Option<agentik_types::ReasoningEffort> {
    if !supports_thinking {
        return None;
    }
    Some(
        entry
            .memory
            .runtime_config()
            .reasoning_effort
            .unwrap_or_else(|| {
                if thinking_required && !thinking_enabled {
                    agentik_types::ReasoningEffort::Low
                } else {
                    agentik_types::ReasoningEffort::default()
                }
            }),
    )
}

/// The effort a request from this agent would actually send — mirrors the
/// request layer's `inject_thinking` derivation: per-agent override first
/// (when the model supports thinking at all), else the standard medium
/// default. `None` when the model has no thinking support.
fn effective_reasoning_effort(
    entry: &super::super::relay::AgentEntry,
    model: &Model,
) -> Option<agentik_types::ReasoningEffort> {
    let info = &model.model_info;
    if !info.supports_thinking {
        return None;
    }
    Some(
        entry
            .memory
            .runtime_config()
            .reasoning_effort
            .unwrap_or_else(|| {
                if info.thinking_required && !info.thinking_enabled {
                    agentik_types::ReasoningEffort::Low
                } else {
                    agentik_types::ReasoningEffort::default()
                }
            }),
    )
}

#[cfg(test)]
mod route_tests {
    //! A live agent on a strategy group, observed through the host: the
    //! model endpoint reports the group and the member its turn failed
    //! over to, and observers hear about the new member.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use agentik_core::model_router::{
        ModelRouter, RouteDecision, RouteFailure, RouteRequest, RouteUnavailable,
    };
    use agentik_sdk::AgentMessageExt;
    use agentik_types::{AgentEvent, AnthropicError};

    use super::super::RuntimeHost;
    use super::super::test_support::{activation_mock_model, config, register_agent_at};
    use crate::model_actor::ModelBinding;

    /// Answers every request with `text`, counting the calls.
    fn answering_model(name: &'static str, text: &'static str) -> agentik_sdk::model::Model {
        let mut mock = agentik_sdk::provider::client::MockApiClient::new();
        mock.expect_request_stream_with_system()
            .times(..)
            .returning(move |_, _, _, _| {
                Ok(agentik_sdk::streaming::MessageStream::from_events(
                    Vec::new(),
                    Message::assistant_text(text),
                ))
            });
        agentik_sdk::model::Model::with_client(agentik_core::testing::dummy_model_info(name), mock)
    }

    fn failing_model(name: &'static str) -> (agentik_sdk::model::Model, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let mut mock = agentik_sdk::provider::client::MockApiClient::new();
        mock.expect_request_stream_with_system()
            .times(..)
            .returning(move |_, _, _, _| {
                counter.fetch_add(1, Ordering::SeqCst);
                Err(AnthropicError::from_status(429, "rate limited".into()))
            });
        (
            agentik_sdk::model::Model::with_client(
                agentik_core::testing::dummy_model_info(name),
                mock,
            ),
            Arc::clone(&calls),
        )
    }

    /// An ordered two-member group: the first member not excluded by the
    /// request.
    struct Ordered {
        primary: agentik_sdk::model::Model,
        backup: agentik_sdk::model::Model,
    }

    #[async_trait::async_trait]
    impl ModelRouter for Ordered {
        async fn select(
            &self,
            request: RouteRequest<'_>,
        ) -> Result<RouteDecision, RouteUnavailable> {
            let excluded = |member: &str| {
                request.sticky == Some(member) || request.tried.iter().any(|tried| tried == member)
            };
            for model in [&self.primary, &self.backup] {
                let member = model.model_spec();
                if !excluded(&member) {
                    return Ok(RouteDecision {
                        model: model.clone(),
                        group_id: "g".into(),
                        group_name: "主备".into(),
                        member,
                    });
                }
            }
            Err(RouteUnavailable {
                message: "no member left".into(),
                earliest_retry: None,
            })
        }

        async fn report_failure(&self, _failure: &RouteFailure) {}
    }

    use agentik_sdk::types::messages::Message;

    /// Deliver `go` to `path` and pump the host until the turn it opens
    /// finishes. The tracked delivery only resolves once the host has
    /// relayed the acknowledgement, so both are driven together. Returns
    /// the model changes announced for `path`, in order.
    async fn deliver_and_run_turn(host: &mut RuntimeHost, path: &str) -> Vec<String> {
        use crate::host::{HostEvent, NextEvent};

        let control = host.control();
        let target = path.to_string();
        let mut delivery =
            tokio::spawn(async move { control.deliver_message_tracked(&target, "go").await });
        host.recv_and_process_command().await;

        let mut changes = Vec::new();
        let (mut confirmed, mut finished) = (false, false);
        tokio::time::timeout(Duration::from_secs(20), async {
            while !(confirmed && finished) {
                tokio::select! {
                    reply = &mut delivery, if !confirmed => {
                        assert_eq!(reply.unwrap(), Some(Ok(())), "the delivery is confirmed");
                        confirmed = true;
                    }
                    event = host.recv_next() => match event {
                        NextEvent::Host(HostEvent::AgentModelChanged { path: at, spec, .. }) if at == path => {
                            changes.push(spec);
                        }
                        NextEvent::Agent((at, AgentEvent::Done)) if at == path => finished = true,
                        _ => {}
                    },
                }
            }
        })
        .await
        .expect("the routed turn must finish");
        changes
    }

    /// Ask the host for an agent's model info. The reply arrives only
    /// once the host processes the command, so the caller pumps it.
    async fn model_info_of(
        host: &mut RuntimeHost,
        path: &str,
    ) -> Option<crate::control::AgentModelInfo> {
        let control = host.control();
        let target = path.to_string();
        let ask = tokio::spawn(async move { control.agent_model_info(&target).await });
        host.recv_and_process_command().await;
        ask.await.unwrap()
    }

    /// The primary answers 429: the same inference fails over to the
    /// backup, the answer comes from the backup, and both the model
    /// endpoint and the host event stream name it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failover_is_reported_as_the_group_member_and_announced() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        cfg.use_memory = false;
        cfg.generate_memory = false;
        let mut host = RuntimeHost::open(&cfg).await.unwrap();
        let slot = activation_mock_model("slot");
        host.set_model(slot.clone());
        register_agent_at(&mut host, "/root/routed", slot).await;
        tokio::time::sleep(Duration::from_millis(250)).await;

        let (primary, primary_calls) = failing_model("primary");
        let backup = answering_model("backup", "answered by the backup");
        let primary_spec = primary.model_spec();
        let backup_spec = backup.model_spec();
        let binding = ModelBinding::Group {
            group_id: "g".into(),
            group_name: "主备".into(),
            placeholder: primary.clone(),
            router: Arc::new(Ordered { primary, backup }),
        };
        // The switch itself is announced with the group's stand-in member.
        host.control().set_agent_binding("/root/routed", binding);
        host.recv_and_process_command().await;

        let changes = deliver_and_run_turn(&mut host, "/root/routed").await;
        assert_eq!(
            primary_calls.load(Ordering::SeqCst),
            1,
            "the primary is tried exactly once"
        );
        assert_eq!(
            changes,
            vec![primary_spec, backup_spec.clone()],
            "the stand-in at the switch, then the member the turn failed over to"
        );

        let info = model_info_of(&mut host, "/root/routed")
            .await
            .expect("the agent is live");
        assert_eq!(info.spec, backup_spec, "requests are served by the backup");
        assert_eq!(info.group.as_deref(), Some("主备"));
        assert_eq!(
            info.switch_reason.as_deref(),
            Some("previous member failed"),
            "the reason for leaving the primary is reported"
        );
        assert!(
            info.reasoning_effort.is_none(),
            "facts come from the serving member"
        );
    }

    /// Switching the agent back to a plain model clears the group: the
    /// endpoint no longer reports a group or a switch reason.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn switching_back_to_a_plain_model_clears_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = config(&dir);
        cfg.use_memory = false;
        cfg.generate_memory = false;
        let mut host = RuntimeHost::open(&cfg).await.unwrap();
        let slot = activation_mock_model("slot");
        host.set_model(slot.clone());
        register_agent_at(&mut host, "/root/plain", slot).await;
        tokio::time::sleep(Duration::from_millis(250)).await;

        let backup = answering_model("backup", "group answer");
        let backup_spec = backup.model_spec();
        let binding = ModelBinding::Group {
            group_id: "g".into(),
            group_name: "主备".into(),
            placeholder: backup.clone(),
            router: Arc::new(Ordered {
                primary: backup.clone(),
                backup,
            }),
        };
        host.control().set_agent_binding("/root/plain", binding);
        host.recv_and_process_command().await;

        let plain = answering_model("plain", "plain answer");
        let plain_spec = plain.model_spec();
        host.control().set_agent_model("/root/plain", plain.clone());
        host.recv_and_process_command().await;

        let changes = deliver_and_run_turn(&mut host, "/root/plain").await;
        assert_eq!(
            changes,
            vec![backup_spec, plain_spec.clone()],
            "the group's stand-in, then the plain model"
        );
        let info = model_info_of(&mut host, "/root/plain").await.unwrap();
        assert_eq!(info.spec, plain_spec);
        assert_eq!(
            info.group, None,
            "no group after switching to a plain model"
        );
        assert_eq!(info.switch_reason, None);
    }
}

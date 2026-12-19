use crossterm::event::KeyEvent;

use super::*;
use crate::app_event::AppEvent;
use crate::widgets::acp_panel_widget::AcpPanelCommand;

impl App {
    pub(super) fn open_acp_panel(&mut self) {
        self.state.acp_panel.visible = true;
        self.state.acp_panel.loading = true;
        self.state.acp_panel.status = Some("Loading ACP harnesses and sessions…".into());
        self.dirty = true;
        self.fetch_acp_overview();
    }

    pub(super) fn fetch_acp_overview(&mut self) {
        let client = self.client.clone();
        let tx = self.app_event_tx.clone();
        self.spawn_client_task("acp_overview", move || async move {
            let res = tokio::try_join!(
                client.acp_presets(),
                client.acp_harnesses(),
                client.acp_sessions()
            )
            .map_err(|e| e.to_string());
            tx.send(AppEvent::AcpOverviewLoaded(res));
        });
    }

    pub(super) fn fetch_acp_session_detail(&mut self, session_id: String) {
        let client = self.client.clone();
        let tx = self.app_event_tx.clone();
        self.spawn_client_task("acp_session_detail", move || async move {
            let res = client
                .acp_session(&session_id)
                .await
                .map_err(|e| e.to_string());
            tx.send(AppEvent::AcpSessionLoaded(res));
        });
    }

    pub(super) fn handle_acp_panel_key(&mut self, key: &KeyEvent) {
        let cmd = self
            .state
            .acp_panel
            .handle_key(KeyEvent::new(key.code, key.modifiers));
        self.dirty = true;
        let Some(cmd) = cmd else { return };

        match cmd {
            AcpPanelCommand::Close => {
                self.state.acp_panel.visible = false;
                self.state.acp_panel.input_focused = false;
            }
            AcpPanelCommand::Refresh => {
                self.state.acp_panel.status = Some("Refreshing ACP…".into());
                self.fetch_acp_overview();
            }
            AcpPanelCommand::DiscoverHarnesses => {
                self.state.acp_panel.status = Some("Scanning local ACP harnesses…".into());
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_discover", move || async move {
                    let res = client
                        .acp_discover_harnesses()
                        .await
                        .map(|r| {
                            format!(
                                "Scanned {} presets: added {}, skipped {}",
                                r.scanned,
                                r.added.len(),
                                r.skipped_existing.len()
                            )
                        })
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::ToggleHarnessEnabled { harness, preset } => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_toggle_harness", move || async move {
                    let res = if let Some(h) = harness {
                        let input = acp::HarnessInput {
                            name: h.name,
                            preset: h.preset,
                            command: h.command,
                            args: h.args,
                            env: h.env,
                            env_remove: h.env_remove,
                            default_cwd: h.default_cwd,
                            auth_method: h.auth_method,
                            permission_mode: h.permission_mode,
                            description: h.description,
                            tags: h.tags,
                            attach_mcp: h.attach_mcp,
                            mcp_access: h.mcp_access,
                            enabled: !h.enabled,
                        };
                        client
                            .acp_update_harness(&h.id, &input)
                            .await
                            .map(|u| {
                                format!(
                                    "{} {}",
                                    u.name,
                                    if u.enabled { "enabled" } else { "disabled" }
                                )
                            })
                            .map_err(|e| e.to_string())
                    } else if let Some(p) = preset {
                        let use_fb =
                            !p.detected && p.availability == acp::PresetAvailability::Fallback;
                        let input = acp::presets::preset_to_harness_input(&p, use_fb);
                        client
                            .acp_create_harness(&input)
                            .await
                            .map(|c| format!("Added & enabled {}", c.name))
                            .map_err(|e| e.to_string())
                    } else {
                        Ok(String::new())
                    };
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::CyclePermissionMode(h) => {
                let next_mode = match h.permission_mode {
                    acp::PermissionMode::Ask => acp::PermissionMode::AutoAllowWorkspace,
                    acp::PermissionMode::AutoAllowWorkspace => acp::PermissionMode::AutoAllowAll,
                    acp::PermissionMode::AutoAllowAll => acp::PermissionMode::Ask,
                };
                let input = acp::HarnessInput {
                    name: h.name,
                    preset: h.preset,
                    command: h.command,
                    args: h.args,
                    env: h.env,
                    env_remove: h.env_remove,
                    default_cwd: h.default_cwd,
                    auth_method: h.auth_method,
                    permission_mode: next_mode,
                    description: h.description,
                    tags: h.tags,
                    attach_mcp: h.attach_mcp,
                    mcp_access: h.mcp_access,
                    enabled: h.enabled,
                };
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_cycle_perm", move || async move {
                    let res = client
                        .acp_update_harness(&h.id, &input)
                        .await
                        .map(|u| format!("{} permissions: {}", u.name, u.permission_mode.as_str()))
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::ProbeHarness(id) => {
                self.state.acp_panel.status = Some("Probing ACP harness…".into());
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_probe", move || async move {
                    let result = client
                        .acp_probe_harness(&id)
                        .await
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpProbeDone {
                        harness_id: id,
                        result,
                    });
                });
            }
            AcpPanelCommand::DeleteHarness(id) => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_delete_harness", move || async move {
                    let res = client
                        .acp_delete_harness(&id)
                        .await
                        .map(|()| "Harness deleted".to_string())
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::CreateSession { harness_id } => {
                self.state.acp_panel.status = Some("Creating ACP session…".into());
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_create_session", move || async move {
                    let req = acp::CreateSessionRequest {
                        workspace_id: None,
                        harness_id,
                        title: None,
                        cwd: None,
                        additional_dirs: Vec::new(),
                        permission_mode: None,
                        attach_mcp: None,
                        mcp_access: None,
                        created_by_agent: None,
                        wiki_entry_id: None,
                        linked_skill_roots: Vec::new(),
                        standing_instructions: None,
                        auto_start: true,
                    };
                    let res = client
                        .acp_create_session(&req)
                        .await
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpSessionLoaded(res));
                });
            }
            AcpPanelCommand::SelectSession(id) => {
                self.fetch_acp_session_detail(id);
            }
            AcpPanelCommand::SendPrompt { session_id, text } => {
                self.state.acp_panel.streaming_text.clear();
                self.state.acp_panel.streaming_thought.clear();
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_send_prompt", move || async move {
                    if let Err(e) = client.acp_send_prompt(&session_id, &text).await {
                        tx.send(AppEvent::AcpActionDone(Err(e.to_string())));
                    }
                });
            }
            AcpPanelCommand::CancelTurn(session_id) => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_cancel_turn", move || async move {
                    let res = client
                        .acp_cancel_turn(&session_id)
                        .await
                        .map(|()| "Turn cancelled".to_string())
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::StopSession(session_id) => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_stop_session", move || async move {
                    let res = client
                        .acp_stop_session(&session_id)
                        .await
                        .map(|s| format!("Stopped {}", s.title))
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::DeleteSession(session_id) => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_delete_session", move || async move {
                    let res = client
                        .acp_delete_session(&session_id)
                        .await
                        .map(|()| "Session deleted".to_string())
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
            AcpPanelCommand::RespondPermission {
                session_id,
                request_id,
                decision,
            } => {
                let client = self.client.clone();
                let tx = self.app_event_tx.clone();
                self.spawn_client_task("acp_respond_perm", move || async move {
                    let res = client
                        .acp_respond_permission(&session_id, &request_id, &decision)
                        .await
                        .map(|()| "Permission decision sent".to_string())
                        .map_err(|e| e.to_string());
                    tx.send(AppEvent::AcpActionDone(res));
                });
            }
        }
    }

    pub(super) fn apply_acp_gateway_event(&mut self, event: acp::AcpGatewayEvent) {
        let panel = &mut self.state.acp_panel;
        match event {
            acp::AcpGatewayEvent::HarnessesChanged => {
                if panel.visible {
                    self.fetch_acp_overview();
                }
            }
            acp::AcpGatewayEvent::SessionCreated { session }
            | acp::AcpGatewayEvent::SessionUpdated { session } => {
                if let Some(existing) = panel.sessions.iter_mut().find(|s| s.id == session.id) {
                    *existing = session.clone();
                } else {
                    panel.sessions.insert(0, session.clone());
                }
                if let Some(detail) = &mut panel.active_detail {
                    if detail.summary.id == session.id {
                        detail.summary.status = session.status;
                        detail.summary.title = session.title;
                        detail.summary.pending_permissions_count =
                            session.pending_permissions_count;
                    }
                }
                self.dirty = true;
            }
            acp::AcpGatewayEvent::SessionDeleted { session_id } => {
                panel.sessions.retain(|s| s.id != session_id);
                if panel
                    .active_detail
                    .as_ref()
                    .is_some_and(|d| d.summary.id == session_id)
                {
                    panel.active_detail = None;
                }
                self.dirty = true;
            }
            acp::AcpGatewayEvent::MessageChunk {
                session_id, text, ..
            } => {
                if panel
                    .active_detail
                    .as_ref()
                    .is_some_and(|d| d.summary.id == session_id)
                {
                    panel.streaming_text.push_str(&text);
                    self.dirty = true;
                }
            }
            acp::AcpGatewayEvent::ThoughtChunk {
                session_id, text, ..
            } => {
                if panel
                    .active_detail
                    .as_ref()
                    .is_some_and(|d| d.summary.id == session_id)
                {
                    panel.streaming_thought.push_str(&text);
                    self.dirty = true;
                }
            }
            acp::AcpGatewayEvent::SessionEvent { session_id, event } => {
                if let Some(detail) = &mut panel.active_detail {
                    if detail.summary.id == session_id {
                        if event.kind == "assistant_message" {
                            panel.streaming_text.clear();
                        } else if event.kind == "thought" {
                            panel.streaming_thought.clear();
                        }
                        if !detail.events.iter().any(|e| e.seq == event.seq) {
                            detail.events.push(event);
                        }
                        self.dirty = true;
                    }
                }
            }
            acp::AcpGatewayEvent::PermissionRequested {
                session_id,
                permission,
            } => {
                if let Some(detail) = &mut panel.active_detail {
                    if detail.summary.id == session_id {
                        detail.pending_permissions.push(permission);
                        self.dirty = true;
                    }
                }
            }
            acp::AcpGatewayEvent::PermissionResolved {
                session_id,
                request_id,
                ..
            }
            | acp::AcpGatewayEvent::QuestionResolved {
                session_id,
                request_id,
            } => {
                if let Some(detail) = &mut panel.active_detail {
                    if detail.summary.id == session_id {
                        detail
                            .pending_permissions
                            .retain(|p| p.request_id != request_id);
                        self.dirty = true;
                    }
                }
            }
            _ => {}
        }
    }
}

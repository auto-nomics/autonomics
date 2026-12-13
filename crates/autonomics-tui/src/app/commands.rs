//! Command palette dispatch and shortcut actions.

use super::history::compute_search_matches;
use super::*;
use i18n::t;

impl App {
    // ── Command palette ─────────────────────────────────

    /// Key handling while the command palette is open. Returns control to
    /// `handle_key`'s caller; the caller is responsible for closing on Esc
    /// (via [`CommandPaletteState::close`]).
    pub(super) fn handle_command_palette_key(&mut self, key: &KeyEvent) {
        use crate::widgets::command_palette::CommandPaletteKeyOutcome;

        match self.state.command_palette.handle_key(*key) {
            CommandPaletteKeyOutcome::Consumed => {}
            CommandPaletteKeyOutcome::Execute(action) => {
                self.state.command_palette.close();
                self.run_command_action(action);
            }
            CommandPaletteKeyOutcome::Close => self.state.command_palette.close(),
        }
    }

    /// Execute a command selected from the palette. Each action mirrors an
    /// existing key binding — the palette is just a discoverable shortcut to
    /// the same operations.
    pub(super) fn run_command_action(
        &mut self,
        action: crate::widgets::command_palette::CommandAction,
    ) {
        use crate::widgets::command_palette::CommandAction;

        match action {
            CommandAction::Quit => {
                self.should_quit = true;
            }
            CommandAction::OpenCommandPalette => {
                self.state.command_palette.toggle();
            }
            CommandAction::OpenPlanPopup => {
                if !self.state.sessions.is_empty() {
                    self.state.plan_popup.open();
                }
            }
            CommandAction::OpenTasksPopup => {
                if !self.state.sessions.is_empty() {
                    self.state.tasks_popup.open();
                }
            }
            CommandAction::CancelAgent => {
                if self.state.active_status().is_active() {
                    let agent_name = self
                        .state
                        .sessions
                        .get(self.state.active_agent_idx)
                        .map(|s| s.name.clone());
                    if let Some(an) = agent_name {
                        let client = self.client.clone();
                        self.spawn_client_task("cancel_agent", move || async move {
                            let _ = client.cancel_agent(&an).await;
                        });
                    }
                    self.cancel_requested_at = Some(Instant::now());
                    self.state.active_tab_state_mut().cancel_pending = true;
                }
            }
            CommandAction::ToggleAutoScroll => {
                if true {
                    let ts = self.state.active_tab_state_mut();
                    if ts.auto_scroll {
                        ts.auto_scroll = false;
                    } else {
                        ts.scroll_to_bottom();
                    }
                }
            }
            CommandAction::ScrollToBottom => {
                if true {
                    self.state.active_tab_state_mut().scroll_to_bottom();
                }
            }
            CommandAction::ScrollToTop => {
                if true {
                    let ts = self.state.active_tab_state_mut();
                    ts.scroll_offset = 0;
                    ts.auto_scroll = false;
                }
            }
            CommandAction::HistorySearch => {
                // Trigger the same flow as Ctrl+R: only meaningful in the
                // Agent tab when there is history and the agent is idle.
                let is_agent_tab = true;
                let ts = self.state.active_tab_state_mut();
                let can = is_agent_tab && !ts.status.is_active() && !ts.input_history.is_empty();
                if can {
                    ts.input_mode = InputMode::Input;
                    ts.in_history_search = true;
                    ts.history_search_query.clear();
                    ts.history_search_draft = Some(ts.input.value());
                    ts.history_search_matches.clear();
                    ts.history_search_selected = 0;
                }
            }
            CommandAction::ReloadConfig => {
                self.spawn_catalog_reload();
            }
            CommandAction::NewAgent | CommandAction::ResumeAgent => {
                // The unified agents popup covers both: "new <kind>"
                // entries on top, live + dormant identities below
                // (rename/delete included).
                self.toggle_agents_popup();
            }
            CommandAction::CloseAgent => {
                if !self.state.sessions.is_empty() {
                    self.close_active_agent();
                }
            }
            CommandAction::DeleteAgent => {
                if !self.state.sessions.is_empty() {
                    self.state.delete_agent_confirm = true;
                }
            }
            CommandAction::HpcPanel => {
                self.open_hpc_panel();
            }
            CommandAction::AcpPanel => {
                self.open_acp_panel();
            }
            CommandAction::VfsBrowser => {
                self.open_vfs_browser();
            }
            CommandAction::ModelConfig => {
                self.state.model_config_visible = true;
                // Align the ● marker with the active agent's real model
                // (provider-exact).
                self.sync_model_config_marker();
            }
            CommandAction::EmbeddingConfig => self.open_embedding_config(),
            CommandAction::AgentConfig => {
                self.open_agent_config();
            }
            CommandAction::ViewDag => {
                self.open_dag_view();
            }
            CommandAction::BibliographyPanel => {
                self.open_bibliography();
            }
            CommandAction::WikiBrowser => {
                self.open_wiki_browser();
            }
            CommandAction::ToggleCollapseThinking => {
                self.state.display_settings.toggle_thinking();
                self.persist_display_setting(
                    "collapse_thinking",
                    self.state.display_settings.collapse_thinking,
                );
            }
            CommandAction::ToggleCollapseToolCalls => {
                self.state.display_settings.toggle_tool_calls();
                self.persist_display_setting(
                    "collapse_tool_calls",
                    self.state.display_settings.collapse_tool_calls,
                );
            }
            CommandAction::ToggleCollapseToolResults => {
                self.state.display_settings.toggle_tool_results();
                self.persist_display_setting(
                    "collapse_tool_results",
                    self.state.display_settings.collapse_tool_results,
                );
            }
            CommandAction::ToggleChatOnly => {
                self.state.display_settings.toggle_chat_only();
                self.persist_display_setting("chat_only", self.state.display_settings.chat_only);
            }
            CommandAction::FocusAgentsPanel => {
                // No leaf needed — the popup browses all identities.
                self.toggle_agents_popup();
            }
            CommandAction::CopyMessage => {
                self.open_message_picker();
            }
            CommandAction::Compact => {
                let agent_name = self
                    .state
                    .sessions
                    .get(self.state.active_agent_idx)
                    .map(|s| s.name.clone());
                if let Some(an) = agent_name {
                    let client = self.client.clone();
                    self.spawn_client_task("compact_agent", move || async move {
                        let _ = client.compact_agent(&an).await;
                    });
                }
            }
            CommandAction::CycleTheme => {
                let name = crate::theme::cycle();
                self.state.display_settings.version =
                    self.state.display_settings.version.wrapping_add(1);
                // The whole surface re-renders from tokens on the next
                // frame; force one so the switch is visible immediately.
                self.dirty = true;
                self.state.toasts.info(
                    t!("tui.cmd.themeTitle").to_string(),
                    Some(
                        t!(
                            "tui.cmd.switchedTheme",
                            variant = crate::theme::active_label(),
                            name = name
                        )
                        .to_string(),
                    ),
                );
            }
            CommandAction::SplitVertical | CommandAction::SplitHorizontal => {
                let count = self.state.sessions.len();
                if count < 2 {
                    self.state.toasts.info(
                        t!("tui.cmd.splitTitle").to_string(),
                        Some(t!("tui.cmd.splitDetail").to_string()),
                    );
                } else {
                    let current = self.state.active_agent_idx;
                    let other = (current + 1) % count;
                    self.split_leaf = Some((
                        self.state.sessions[current].name.clone(),
                        self.state.sessions[other].name.clone(),
                        matches!(action, CommandAction::SplitVertical),
                    ));
                    self.dirty = true;
                }
            }
            CommandAction::FocusOtherSplit => {
                if let Some((first, second, _)) = &self.split_leaf {
                    let active = self
                        .state
                        .sessions
                        .get(self.state.active_agent_idx)
                        .map(|s| s.name.as_str());
                    let target = if active == Some(first.as_str()) {
                        second
                    } else {
                        first
                    };
                    if let Some(index) = self.state.sessions.iter().position(|s| &s.name == target)
                    {
                        self.state.active_agent_idx = index;
                    }
                }
            }
            CommandAction::CloseSplit => {
                self.split_leaf = None;
                self.dirty = true;
            }
        }
    }
}

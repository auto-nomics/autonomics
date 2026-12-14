use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, StatefulWidget, Widget, Wrap,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcpTab {
    #[default]
    Sessions,
    Harnesses,
}

#[derive(Debug, Clone)]
pub enum AcpHarnessEntry {
    Configured(acp::HarnessConfig),
    DetectedPreset(acp::HarnessPreset),
    AvailablePreset(acp::HarnessPreset),
}

impl AcpHarnessEntry {
    pub fn name(&self) -> &str {
        match self {
            Self::Configured(h) => &h.name,
            Self::DetectedPreset(p) | Self::AvailablePreset(p) => &p.name,
        }
    }

    pub fn command_preview(&self) -> String {
        match self {
            Self::Configured(h) => {
                let mut parts = vec![h.command.clone()];
                parts.extend(h.args.iter().cloned());
                parts.join(" ")
            }
            Self::DetectedPreset(p) | Self::AvailablePreset(p) => {
                let mut parts = vec![p.command.clone()];
                parts.extend(p.args.iter().cloned());
                parts.join(" ")
            }
        }
    }

    pub fn is_installed(&self) -> bool {
        matches!(self, Self::Configured(_) | Self::DetectedPreset(_))
    }
}

#[derive(Debug, Default)]
pub struct AcpPanelState {
    pub visible: bool,
    pub tab: AcpTab,
    pub loading: bool,
    pub status: Option<String>,
    pub presets: Vec<acp::HarnessPreset>,
    pub harnesses: Vec<acp::HarnessConfig>,
    pub sessions: Vec<acp::SessionSummary>,
    pub selected_session_idx: usize,
    pub active_detail: Option<acp::SessionDetail>,
    pub streaming_text: String,
    pub streaming_thought: String,
    pub selected_harness_idx: usize,
    pub input_focused: bool,
    pub input_buffer: String,
    pub transcript_scroll: u16,
    pub last_probe: Option<(String, acp::ProbeResult)>,
}

pub enum AcpPanelCommand {
    Close,
    Refresh,
    DiscoverHarnesses,
    ToggleHarnessEnabled {
        harness: Option<acp::HarnessConfig>,
        preset: Option<acp::HarnessPreset>,
    },
    CyclePermissionMode(acp::HarnessConfig),
    ProbeHarness(String),
    DeleteHarness(String),
    CreateSession {
        harness_id: String,
    },
    SelectSession(String),
    SendPrompt {
        session_id: String,
        text: String,
    },
    CancelTurn(String),
    StopSession(String),
    DeleteSession(String),
    RespondPermission {
        session_id: String,
        request_id: String,
        decision: acp::PermissionDecision,
    },
}

impl AcpPanelState {
    pub fn harness_entries(&self) -> Vec<AcpHarnessEntry> {
        let mut entries = Vec::new();
        let configured_presets: std::collections::HashSet<&str> = self
            .harnesses
            .iter()
            .filter_map(|h| h.preset.as_deref())
            .collect();

        for h in &self.harnesses {
            entries.push(AcpHarnessEntry::Configured(h.clone()));
        }
        for p in &self.presets {
            if configured_presets.contains(p.id.as_str()) {
                continue;
            }
            let ready = p.detected
                || (p.availability == acp::PresetAvailability::Fallback && p.host_cli_detected);
            if ready {
                entries.push(AcpHarnessEntry::DetectedPreset(p.clone()));
            }
        }
        for p in &self.presets {
            if configured_presets.contains(p.id.as_str()) {
                continue;
            }
            let ready = p.detected
                || (p.availability == acp::PresetAvailability::Fallback && p.host_cli_detected);
            if !ready {
                entries.push(AcpHarnessEntry::AvailablePreset(p.clone()));
            }
        }
        entries
    }

    pub fn selected_session_id(&self) -> Option<&str> {
        self.sessions
            .get(self.selected_session_idx)
            .map(|s| s.id.as_str())
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Option<AcpPanelCommand> {
        if self.input_focused {
            match key.code {
                KeyCode::Esc => {
                    self.input_focused = false;
                    return None;
                }
                KeyCode::Enter => {
                    let text = self.input_buffer.trim().to_string();
                    if !text.is_empty() {
                        if let Some(session_id) = self.selected_session_id().map(str::to_string) {
                            self.input_buffer.clear();
                            return Some(AcpPanelCommand::SendPrompt { session_id, text });
                        }
                    }
                    return None;
                }
                KeyCode::Backspace => {
                    self.input_buffer.pop();
                    return None;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(session_id) = self.selected_session_id().map(str::to_string) {
                        return Some(AcpPanelCommand::CancelTurn(session_id));
                    }
                    return None;
                }
                KeyCode::Char(c) => {
                    self.input_buffer.push(c);
                    return None;
                }
                _ => return None,
            }
        }

        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Some(AcpPanelCommand::Close),
            KeyCode::Tab => {
                self.tab = match self.tab {
                    AcpTab::Sessions => AcpTab::Harnesses,
                    AcpTab::Harnesses => AcpTab::Sessions,
                };
                return None;
            }
            KeyCode::Char('1') => {
                self.tab = AcpTab::Sessions;
                return None;
            }
            KeyCode::Char('2') => {
                self.tab = AcpTab::Harnesses;
                return None;
            }
            KeyCode::Char('r') => return Some(AcpPanelCommand::Refresh),
            KeyCode::Char('S') => return Some(AcpPanelCommand::DiscoverHarnesses),
            _ => {}
        }

        match self.tab {
            AcpTab::Sessions => self.handle_sessions_key(key),
            AcpTab::Harnesses => self.handle_harnesses_key(key),
        }
    }

    fn handle_sessions_key(&mut self, key: KeyEvent) -> Option<AcpPanelCommand> {
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.selected_session_idx > 0 {
                    self.selected_session_idx -= 1;
                    self.transcript_scroll = 0;
                    if let Some(id) = self.selected_session_id().map(str::to_string) {
                        return Some(AcpPanelCommand::SelectSession(id));
                    }
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected_session_idx + 1 < self.sessions.len() {
                    self.selected_session_idx += 1;
                    self.transcript_scroll = 0;
                    if let Some(id) = self.selected_session_id().map(str::to_string) {
                        return Some(AcpPanelCommand::SelectSession(id));
                    }
                }
            }
            KeyCode::Char('i') | KeyCode::Enter => {
                if self.selected_session_id().is_some() {
                    self.input_focused = true;
                }
            }
            KeyCode::Char('n') => {
                if let Some(h) = self.harnesses.iter().find(|h| h.enabled) {
                    return Some(AcpPanelCommand::CreateSession {
                        harness_id: h.id.clone(),
                    });
                }
                self.tab = AcpTab::Harnesses;
                self.status =
                    Some("Enable a harness first, then press Enter to launch a session.".into());
            }
            KeyCode::Char('s') => {
                if let Some(id) = self.selected_session_id().map(str::to_string) {
                    return Some(AcpPanelCommand::StopSession(id));
                }
            }
            KeyCode::Char('d') => {
                if let Some(id) = self.selected_session_id().map(str::to_string) {
                    return Some(AcpPanelCommand::DeleteSession(id));
                }
            }
            KeyCode::PageUp => {
                self.transcript_scroll = self.transcript_scroll.saturating_add(6);
            }
            KeyCode::PageDown => {
                self.transcript_scroll = self.transcript_scroll.saturating_sub(6);
            }
            KeyCode::Char('y') | KeyCode::Char('a') => {
                if let Some(detail) = &self.active_detail {
                    if let Some(perm) = detail.pending_permissions.first() {
                        let option_id = perm
                            .options
                            .iter()
                            .find(|o| o.kind.contains("allow"))
                            .or_else(|| perm.options.first())
                            .map(|o| o.option_id.clone());
                        if let Some(option_id) = option_id {
                            return Some(AcpPanelCommand::RespondPermission {
                                session_id: detail.summary.id.clone(),
                                request_id: perm.request_id.clone(),
                                decision: acp::PermissionDecision::Selected { option_id },
                            });
                        }
                    }
                }
            }
            KeyCode::Char('x') => {
                if let Some(detail) = &self.active_detail {
                    if let Some(perm) = detail.pending_permissions.first() {
                        return Some(AcpPanelCommand::RespondPermission {
                            session_id: detail.summary.id.clone(),
                            request_id: perm.request_id.clone(),
                            decision: acp::PermissionDecision::Cancelled,
                        });
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn handle_harnesses_key(&mut self, key: KeyEvent) -> Option<AcpPanelCommand> {
        let entries = self.harness_entries();
        if entries.is_empty() {
            return None;
        }
        if self.selected_harness_idx >= entries.len() {
            self.selected_harness_idx = entries.len().saturating_sub(1);
        }
        let current = entries[self.selected_harness_idx].clone();

        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                if self.selected_harness_idx > 0 {
                    self.selected_harness_idx -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected_harness_idx + 1 < entries.len() {
                    self.selected_harness_idx += 1;
                }
            }
            KeyCode::Char(' ') => match current {
                AcpHarnessEntry::Configured(h) => {
                    return Some(AcpPanelCommand::ToggleHarnessEnabled {
                        harness: Some(h),
                        preset: None,
                    });
                }
                AcpHarnessEntry::DetectedPreset(p) | AcpHarnessEntry::AvailablePreset(p) => {
                    return Some(AcpPanelCommand::ToggleHarnessEnabled {
                        harness: None,
                        preset: Some(p),
                    });
                }
            },
            KeyCode::Char('m') => {
                if let AcpHarnessEntry::Configured(h) = current {
                    return Some(AcpPanelCommand::CyclePermissionMode(h));
                }
            }
            KeyCode::Char('p') => {
                if let AcpHarnessEntry::Configured(h) = current {
                    return Some(AcpPanelCommand::ProbeHarness(h.id));
                }
            }
            KeyCode::Char('d') => {
                if let AcpHarnessEntry::Configured(h) = current {
                    return Some(AcpPanelCommand::DeleteHarness(h.id));
                }
            }
            KeyCode::Enter => {
                if let AcpHarnessEntry::Configured(h) = current {
                    if h.enabled {
                        self.tab = AcpTab::Sessions;
                        return Some(AcpPanelCommand::CreateSession { harness_id: h.id });
                    }
                }
            }
            _ => {}
        }
        None
    }
}

pub struct AcpPanelWidget;

impl StatefulWidget for AcpPanelWidget {
    type State = AcpPanelState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        Clear.render(area, buf);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(Line::from(vec![
                Span::styled(
                    " External ACP ",
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(" | "),
                Span::styled(
                    " [1] Sessions ",
                    if state.tab == AcpTab::Sessions {
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::DarkGray)
                    },
                ),
                Span::styled(
                    " [2] Harnesses ",
                    if state.tab == AcpTab::Harnesses {
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::DarkGray)
                    },
                ),
            ]));

        let inner = block.inner(area);
        block.render(area, buf);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(2)])
            .split(inner);

        match state.tab {
            AcpTab::Sessions => render_sessions_tab(rows[0], buf, state),
            AcpTab::Harnesses => render_harnesses_tab(rows[0], buf, state),
        }

        let status_text = state
            .status
            .as_deref()
            .unwrap_or(match state.tab {
                AcpTab::Sessions => "j/k: select  i: prompt  n: new session  y/x: permission  s: stop  d: delete  Tab: harnesses  q: close",
                AcpTab::Harnesses => "j/k: select  Space: toggle  m: permissions  p: probe  Enter: new session  S: scan local  r: refresh  q: close",
            });
        Paragraph::new(Line::from(Span::styled(
            status_text,
            Style::default().fg(Color::DarkGray),
        )))
        .render(rows[1], buf);
    }
}

fn render_sessions_tab(area: Rect, buf: &mut Buffer, state: &AcpPanelState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(area);

    let items: Vec<ListItem> = state
        .sessions
        .iter()
        .map(|s| {
            let status_dot = match s.status {
                acp::SessionStatus::Running => {
                    Span::styled("● ", Style::default().fg(Color::Green))
                }
                acp::SessionStatus::WaitingPermission => {
                    Span::styled("▲ ", Style::default().fg(Color::Yellow))
                }
                acp::SessionStatus::Error => Span::styled("✖ ", Style::default().fg(Color::Red)),
                _ => Span::styled("○ ", Style::default().fg(Color::DarkGray)),
            };
            ListItem::new(vec![
                Line::from(vec![status_dot, Span::raw(&s.title)]),
                Line::from(Span::styled(
                    format!("  {} · {:?}", s.harness_name, s.status),
                    Style::default().fg(Color::DarkGray),
                )),
            ])
        })
        .collect();

    let mut list_state = ListState::default();
    if !state.sessions.is_empty() {
        list_state.select(Some(
            state.selected_session_idx.min(state.sessions.len() - 1),
        ));
    }
    let list = List::new(items)
        .block(Block::default().borders(Borders::RIGHT).title(" Sessions "))
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );
    ratatui::widgets::StatefulWidget::render(list, cols[0], buf, &mut list_state);

    let right_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(4), Constraint::Length(3)])
        .split(cols[1]);

    let mut lines: Vec<Line> = Vec::new();
    if let Some(detail) = &state.active_detail {
        lines.push(Line::from(vec![
            Span::styled(
                &detail.summary.title,
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " ({}) · {}",
                    detail.summary.harness_name, detail.summary.cwd
                ),
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        lines.push(Line::from(""));

        for ev in &detail.events {
            match ev.kind.as_str() {
                "user_prompt" => {
                    let text = ev
                        .payload
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    lines.push(Line::from(vec![
                        Span::styled(
                            "You: ",
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(text),
                    ]));
                }
                "assistant_message" => {
                    let text = ev
                        .payload
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    lines.push(Line::from(vec![
                        Span::styled(
                            "ACP: ",
                            Style::default()
                                .fg(Color::Green)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(text),
                    ]));
                }
                "tool_call" => {
                    let title = ev
                        .payload
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("tool");
                    lines.push(Line::from(Span::styled(
                        format!("  [tool] {title}"),
                        Style::default().fg(Color::Yellow),
                    )));
                }
                "error" => {
                    let msg = ev
                        .payload
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("error");
                    lines.push(Line::from(Span::styled(
                        format!("  [error] {msg}"),
                        Style::default().fg(Color::Red),
                    )));
                }
                _ => {}
            }
        }

        if !state.streaming_text.is_empty() {
            lines.push(Line::from(vec![
                Span::styled("ACP: ", Style::default().fg(Color::Green)),
                Span::raw(&state.streaming_text),
            ]));
        }

        if let Some(perm) = detail.pending_permissions.first() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!(
                    "⚠ Permission required: {} ([y] Allow / [x] Reject)",
                    perm.title
                ),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No ACP session selected. Press `n` to create one.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .scroll((state.transcript_scroll, 0))
        .render(right_rows[0], buf);

    let input_title = if state.input_focused {
        " Prompt (Enter to send, Esc to unfocus) "
    } else {
        " Prompt (press i to type) "
    };
    let input_style = if state.input_focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    Paragraph::new(state.input_buffer.as_str())
        .block(
            Block::default()
                .borders(Borders::TOP)
                .border_style(input_style)
                .title(input_title),
        )
        .render(right_rows[1], buf);
}

fn render_harnesses_tab(area: Rect, buf: &mut Buffer, state: &AcpPanelState) {
    let entries = state.harness_entries();
    let items: Vec<ListItem> = entries
        .iter()
        .map(|entry| {
            let (badge, color) = match entry {
                AcpHarnessEntry::Configured(h) if h.enabled => ("[ON ]", Color::Green),
                AcpHarnessEntry::Configured(_) => ("[OFF]", Color::DarkGray),
                AcpHarnessEntry::DetectedPreset(_) => ("[DET]", Color::Cyan),
                AcpHarnessEntry::AvailablePreset(_) => ("[AVAIL]", Color::DarkGray),
            };
            let perm = match entry {
                AcpHarnessEntry::Configured(h) => format!(" · {}", h.permission_mode.as_str()),
                _ => String::new(),
            };
            ListItem::new(vec![
                Line::from(vec![
                    Span::styled(
                        format!("{badge} "),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(entry.name()),
                    Span::styled(perm, Style::default().fg(Color::Yellow)),
                ]),
                Line::from(Span::styled(
                    format!("      {}", entry.command_preview()),
                    Style::default().fg(Color::DarkGray),
                )),
            ])
        })
        .collect();

    let mut list_state = ListState::default();
    if !entries.is_empty() {
        list_state.select(Some(state.selected_harness_idx.min(entries.len() - 1)));
    }
    let list = List::new(items).highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    );
    ratatui::widgets::StatefulWidget::render(list, area, buf, &mut list_state);
}

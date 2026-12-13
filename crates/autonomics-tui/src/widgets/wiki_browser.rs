//! Wiki knowledge-base browser widget.
//!
//! Two-pane reader overlay for browsing, searching, and reading wiki entries
//! (`词条`) served by the gateway daemon (`/api/v1/wiki/*`), with Markdown
//! rendering (headings, tables, syntax-highlighted code blocks, LaTeX math)
//! and interactive incoming/outgoing link navigation.

use std::collections::HashMap;

use chrono::{Local, TimeZone};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gateway::proto::{WikiEntryDetail, WikiEntryLinks, WikiEntrySummary, WikiLinkRef};
use i18n::t;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    prelude::{Buffer, StatefulWidget, Widget},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState, Wrap,
    },
};
use unicode_width::UnicodeWidthStr;

use crate::widgets::chat_widget::md_renderer::render_markdown_to_lines;

/// Active pane inside the wiki browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WikiFocus {
    #[default]
    Entries,
    Reader,
    Search,
}

impl WikiFocus {
    fn next(self) -> Self {
        match self {
            Self::Entries => Self::Reader,
            Self::Reader => Self::Search,
            Self::Search => Self::Entries,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::Entries => Self::Search,
            Self::Search => Self::Reader,
            Self::Reader => Self::Entries,
        }
    }
}

/// Active tab in the right-hand reader pane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WikiReaderTab {
    #[default]
    Content,
    Links,
}

impl WikiReaderTab {
    const TABS: [Self; 2] = [Self::Content, Self::Links];

    fn toggle(self) -> Self {
        match self {
            Self::Content => Self::Links,
            Self::Links => Self::Content,
        }
    }
}

/// Side effect requested by [`WikiBrowserState::handle_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WikiBrowserAction {
    None,
    Close,
    Refresh,
    SearchServer,
    LoadEntry(String),
}

#[derive(Debug, Clone)]
struct RenderedContentCache {
    entry_id: String,
    mtime: i64,
    width: u16,
    theme_gen: u64,
    lines: Vec<Line<'static>>,
    total_rows: usize,
}

/// Mutable state for the wiki browser overlay.
#[derive(Debug, Default)]
pub struct WikiBrowserState {
    pub visible: bool,
    pub entries: Vec<WikiEntrySummary>,
    pub selected_id: Option<String>,
    pub query: String,
    /// Query corresponding to the server-provided `entries` list. When `query`
    /// equals `authoritative_query`, local refinement does not hide BM25 hits
    /// that matched body text rather than title/tags.
    pub authoritative_query: String,
    pub focus: WikiFocus,
    pub reader_tab: WikiReaderTab,
    pub reader_scroll: u16,
    /// Selected index across flattened `[out_links..., in_links...]` in the Links tab.
    pub link_selected: usize,
    /// Back-navigation stack populated when following a link.
    pub history: Vec<String>,
    pub details: HashMap<String, WikiEntryDetail>,
    pub links: HashMap<String, WikiEntryLinks>,
    pub loading_list: bool,
    pub loading_detail: bool,
    pub status: String,
    pub error: Option<String>,
    render_cache: Option<RenderedContentCache>,
    last_reader_height: u16,
}

impl WikiBrowserState {
    /// Apply a fresh entry list from the daemon, preserving selection if still present.
    pub fn set_entries(&mut self, query: String, entries: Vec<WikiEntrySummary>) {
        self.authoritative_query = query;
        self.entries = entries;
        self.loading_list = false;
        self.error = None;

        if let Some(id) = &self.selected_id {
            if !self.entries.iter().any(|e| &e.id == id) && !self.details.contains_key(id) {
                self.selected_id = None;
            }
        }
        if self.selected_id.is_none() {
            self.selected_id = self.first_visible_id();
            self.reader_scroll = 0;
            self.link_selected = 0;
        }
    }

    /// Store fetched full entry detail and links, invalidating any stale render cache.
    pub fn set_entry_detail(&mut self, detail: WikiEntryDetail, links: WikiEntryLinks) {
        let id = detail.id.clone();
        let summary = WikiEntrySummary {
            id: detail.id.clone(),
            title: detail.title.clone(),
            alias: detail.alias.clone(),
            tags: detail.tags.clone(),
            ctime: detail.ctime,
            mtime: detail.mtime,
        };
        if let Some(existing) = self.entries.iter_mut().find(|e| e.id == id) {
            *existing = summary;
        }
        if self
            .render_cache
            .as_ref()
            .is_some_and(|cache| cache.entry_id == id && cache.mtime != detail.mtime)
        {
            self.render_cache = None;
        }
        self.details.insert(id.clone(), detail);
        self.links.insert(id, links);
        self.loading_detail = false;
        self.error = None;
    }

    /// Entries visible in the left list after local search refinement.
    pub fn visible_entries(&self) -> Vec<&WikiEntrySummary> {
        let trimmed = self.query.trim();
        if trimmed.is_empty() || trimmed == self.authoritative_query.trim() {
            return self.entries.iter().collect();
        }
        let words: Vec<String> = trimmed.split_whitespace().map(str::to_lowercase).collect();
        self.entries
            .iter()
            .filter(|entry| {
                let title = entry.title.to_lowercase();
                words.iter().all(|word| {
                    title.contains(word)
                        || entry.alias.iter().any(|a| a.to_lowercase().contains(word))
                        || entry.tags.iter().any(|t| t.to_lowercase().contains(word))
                })
            })
            .collect()
    }

    fn first_visible_id(&self) -> Option<String> {
        self.visible_entries().first().map(|e| e.id.clone())
    }

    pub fn selected_summary(&self) -> Option<&WikiEntrySummary> {
        let id = self.selected_id.as_deref()?;
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn selected_detail(&self) -> Option<&WikiEntryDetail> {
        let id = self.selected_id.as_deref()?;
        self.details.get(id)
    }

    pub fn selected_links(&self) -> Option<&WikiEntryLinks> {
        let id = self.selected_id.as_deref()?;
        self.links.get(id)
    }

    /// Flattened `(is_outgoing, link)` rows for the Links tab.
    fn link_items(&self) -> Vec<(bool, &WikiLinkRef)> {
        let Some(links) = self.selected_links() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(links.out_links.len() + links.in_links.len());
        for link in &links.out_links {
            out.push((true, link));
        }
        for link in &links.in_links {
            out.push((false, link));
        }
        out
    }

    /// Select an entry by ID, resetting scroll and link cursor.
    pub fn select_entry(&mut self, id: String) {
        self.selected_id = Some(id);
        self.reader_scroll = 0;
        self.link_selected = 0;
    }

    /// Paste text into the search box when focused.
    pub fn paste(&mut self, text: &str) {
        if self.focus == WikiFocus::Search {
            for ch in text.chars() {
                if !ch.is_control() {
                    self.query.push(ch);
                }
            }
            self.refine_selection();
        }
    }

    fn refine_selection(&mut self) -> Option<String> {
        let visible = self.visible_entries();
        let still_valid = self
            .selected_id
            .as_deref()
            .is_some_and(|id| visible.iter().any(|e| e.id == id));
        if still_valid {
            return None;
        }
        let next = visible.first().map(|e| e.id.clone());
        self.selected_id = next.clone();
        self.reader_scroll = 0;
        self.link_selected = 0;
        next
    }

    fn move_entry(&mut self, delta: isize) -> Option<String> {
        let ids: Vec<String> = self
            .visible_entries()
            .into_iter()
            .map(|e| e.id.clone())
            .collect();
        if ids.is_empty() {
            self.selected_id = None;
            return None;
        }
        let current = self
            .selected_id
            .as_deref()
            .and_then(|id| ids.iter().position(|x| x == id))
            .unwrap_or(0);
        let len = ids.len();
        let next_idx = if delta >= 0 {
            (current + delta as usize).min(len - 1)
        } else {
            current.saturating_sub(delta.unsigned_abs())
        };
        let next_id = ids[next_idx].clone();
        if self.selected_id.as_deref() != Some(next_id.as_str()) {
            self.select_entry(next_id.clone());
            Some(next_id)
        } else {
            None
        }
    }

    /// Handle one keyboard event and return any async action required.
    pub fn handle_key(&mut self, key: KeyEvent) -> WikiBrowserAction {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return WikiBrowserAction::None;
        }

        // ── Search input mode ──
        if self.focus == WikiFocus::Search {
            match key.code {
                KeyCode::Esc => {
                    self.focus = WikiFocus::Entries;
                    return WikiBrowserAction::None;
                }
                KeyCode::Tab => {
                    self.focus = self.focus.next();
                    return WikiBrowserAction::None;
                }
                KeyCode::BackTab => {
                    self.focus = self.focus.previous();
                    return WikiBrowserAction::None;
                }
                KeyCode::Enter => {
                    self.focus = WikiFocus::Entries;
                    return WikiBrowserAction::SearchServer;
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    return self
                        .refine_selection()
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.query.clear();
                    return self
                        .refine_selection()
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry);
                }
                KeyCode::Char(ch) if !ch.is_control() => {
                    self.query.push(ch);
                    return self
                        .refine_selection()
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry);
                }
                KeyCode::Down => {
                    return self
                        .move_entry(1)
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry);
                }
                KeyCode::Up => {
                    return self
                        .move_entry(-1)
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry);
                }
                _ => return WikiBrowserAction::None,
            }
        }

        // ── Browse / Reader modes ──
        let page_step = self.last_reader_height.saturating_sub(2).max(6);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') if key.modifiers.is_empty() => {
                WikiBrowserAction::Close
            }
            KeyCode::Char('r' | 'R') if key.modifiers.is_empty() => WikiBrowserAction::Refresh,
            KeyCode::Char('/') if key.modifiers.is_empty() => {
                self.focus = WikiFocus::Search;
                WikiBrowserAction::None
            }
            KeyCode::Tab => {
                self.focus = self.focus.next();
                WikiBrowserAction::None
            }
            KeyCode::BackTab => {
                self.focus = self.focus.previous();
                WikiBrowserAction::None
            }
            KeyCode::Backspace | KeyCode::Char('[') => {
                if let Some(prev_id) = self.history.pop() {
                    self.select_entry(prev_id.clone());
                    self.reader_tab = WikiReaderTab::Content;
                    WikiBrowserAction::LoadEntry(prev_id)
                } else {
                    WikiBrowserAction::None
                }
            }
            KeyCode::Left | KeyCode::Char('h') => match self.focus {
                WikiFocus::Reader => {
                    self.reader_tab = self.reader_tab.toggle();
                    self.reader_scroll = 0;
                    self.link_selected = 0;
                    WikiBrowserAction::None
                }
                WikiFocus::Entries => {
                    self.focus = WikiFocus::Entries;
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            KeyCode::Right | KeyCode::Char('l') => match self.focus {
                WikiFocus::Entries => {
                    self.focus = WikiFocus::Reader;
                    WikiBrowserAction::None
                }
                WikiFocus::Reader => {
                    self.reader_tab = self.reader_tab.toggle();
                    self.reader_scroll = 0;
                    self.link_selected = 0;
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            KeyCode::Enter => match self.focus {
                WikiFocus::Entries => {
                    self.focus = WikiFocus::Reader;
                    WikiBrowserAction::None
                }
                WikiFocus::Reader if self.reader_tab == WikiReaderTab::Links => {
                    let target = self
                        .link_items()
                        .get(self.link_selected)
                        .map(|(_, link)| link.id.clone());
                    if let Some(target_id) = target {
                        if let Some(current) = self.selected_id.clone() {
                            if current != target_id {
                                self.history.push(current);
                            }
                        }
                        self.select_entry(target_id.clone());
                        self.reader_tab = WikiReaderTab::Content;
                        WikiBrowserAction::LoadEntry(target_id)
                    } else {
                        WikiBrowserAction::None
                    }
                }
                _ => WikiBrowserAction::None,
            },
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                WikiFocus::Entries => self
                    .move_entry(1)
                    .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                WikiFocus::Reader => {
                    match self.reader_tab {
                        WikiReaderTab::Content => {
                            self.reader_scroll = self.reader_scroll.saturating_add(1);
                        }
                        WikiReaderTab::Links => {
                            let len = self.link_items().len();
                            if len > 0 {
                                self.link_selected = (self.link_selected + 1).min(len - 1);
                            }
                        }
                    }
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                WikiFocus::Entries => self
                    .move_entry(-1)
                    .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                WikiFocus::Reader => {
                    match self.reader_tab {
                        WikiReaderTab::Content => {
                            self.reader_scroll = self.reader_scroll.saturating_sub(1);
                        }
                        WikiReaderTab::Links => {
                            self.link_selected = self.link_selected.saturating_sub(1);
                        }
                    }
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            KeyCode::PageDown | KeyCode::Char('d')
                if key.code == KeyCode::PageDown
                    || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                match self.focus {
                    WikiFocus::Entries => self
                        .move_entry(10)
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                    WikiFocus::Reader => {
                        if self.reader_tab == WikiReaderTab::Content {
                            self.reader_scroll = self.reader_scroll.saturating_add(page_step);
                        }
                        WikiBrowserAction::None
                    }
                    WikiFocus::Search => WikiBrowserAction::None,
                }
            }
            KeyCode::PageUp | KeyCode::Char('u')
                if key.code == KeyCode::PageUp || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                match self.focus {
                    WikiFocus::Entries => self
                        .move_entry(-10)
                        .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                    WikiFocus::Reader => {
                        if self.reader_tab == WikiReaderTab::Content {
                            self.reader_scroll = self.reader_scroll.saturating_sub(page_step);
                        }
                        WikiBrowserAction::None
                    }
                    WikiFocus::Search => WikiBrowserAction::None,
                }
            }
            KeyCode::Char('g') | KeyCode::Home => match self.focus {
                WikiFocus::Entries => self
                    .move_entry(isize::MIN / 2)
                    .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                WikiFocus::Reader => {
                    self.reader_scroll = 0;
                    self.link_selected = 0;
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            KeyCode::Char('G') | KeyCode::End => match self.focus {
                WikiFocus::Entries => self
                    .move_entry(isize::MAX / 2)
                    .map_or(WikiBrowserAction::None, WikiBrowserAction::LoadEntry),
                WikiFocus::Reader => {
                    match self.reader_tab {
                        WikiReaderTab::Content => {
                            self.reader_scroll = u16::MAX;
                        }
                        WikiReaderTab::Links => {
                            let len = self.link_items().len();
                            if len > 0 {
                                self.link_selected = len - 1;
                            }
                        }
                    }
                    WikiBrowserAction::None
                }
                WikiFocus::Search => WikiBrowserAction::None,
            },
            _ => WikiBrowserAction::None,
        }
    }

    fn ensure_rendered_content(&mut self, width: u16) -> Option<(&[Line<'static>], usize)> {
        let detail = self.selected_detail()?.clone();
        let links = self.selected_links().cloned().unwrap_or_default();
        let theme_gen = crate::theme::generation();

        let cache_hit = self.render_cache.as_ref().is_some_and(|c| {
            c.entry_id == detail.id
                && c.mtime == detail.mtime
                && c.width == width
                && c.theme_gen == theme_gen
        });

        if !cache_hit {
            let lines = build_entry_content_lines(&detail, &links, width);
            let total_rows = lines
                .iter()
                .map(|line| crate::widgets::chat_widget::visual_row_count(line, width))
                .sum();
            self.render_cache = Some(RenderedContentCache {
                entry_id: detail.id,
                mtime: detail.mtime,
                width,
                theme_gen,
                lines,
                total_rows,
            });
        }

        self.render_cache
            .as_ref()
            .map(|c| (c.lines.as_slice(), c.total_rows))
    }
}

/// Root widget for the wiki browser overlay.
#[derive(Debug, Clone)]
pub struct WikiBrowserWidget {
    pub accent: Color,
}

impl Default for WikiBrowserWidget {
    fn default() -> Self {
        Self {
            accent: crate::theme::current().accent,
        }
    }
}

impl StatefulWidget for WikiBrowserWidget {
    type State = WikiBrowserState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        let theme = crate::theme::current();
        if area.width < 48 || area.height < 12 {
            let compact = Paragraph::new(
                t!(
                    "tui.wiki.tooSmall",
                    width = area.width,
                    height = area.height
                )
                .to_string(),
            )
            .style(Style::new().fg(theme.warning));
            compact.render(area, buf);
            return;
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(5),
                Constraint::Length(1),
            ])
            .split(area);

        let list_width = (area.width / 3).clamp(24, 42);
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(list_width), Constraint::Min(24)])
            .split(rows[1]);

        let visible_ids: Vec<String> = state
            .visible_entries()
            .into_iter()
            .map(|e| e.id.clone())
            .collect();

        render_search_bar(
            rows[0],
            buf,
            &state.query,
            state.focus == WikiFocus::Search,
            visible_ids.len(),
            self.accent,
        );

        render_entry_list(
            columns[0],
            buf,
            &state.entries,
            &visible_ids,
            state.selected_id.as_deref(),
            state.focus == WikiFocus::Entries,
            state.loading_list,
            self.accent,
        );

        render_reader_pane(columns[1], buf, state, self.accent);

        render_status_bar(rows[2], buf, state, self.accent);
    }
}

fn render_search_bar(
    area: Rect,
    buf: &mut Buffer,
    query: &str,
    focused: bool,
    result_count: usize,
    accent: Color,
) {
    let theme = crate::theme::current();
    let dim = Style::new().fg(theme.text_faint);
    let block = Block::default()
        .title(Span::styled(
            t!("tui.wiki.searchTitle").to_string(),
            if focused {
                Style::new().fg(accent).add_modifier(Modifier::BOLD)
            } else {
                dim
            },
        ))
        .borders(Borders::BOTTOM)
        .border_type(BorderType::Plain)
        .border_style(if focused {
            Style::new().fg(accent)
        } else {
            dim
        });
    let inner = block.inner(area);
    block.render(area, buf);

    let prompt = if query.is_empty() {
        t!("tui.wiki.searchPlaceholder").to_string()
    } else {
        String::new()
    };
    let mut left_w = prompt.width() + query.width();
    let mut spans = vec![
        Span::styled(prompt, dim),
        Span::styled(query.to_string(), Style::new().fg(theme.text)),
    ];
    if focused {
        spans.push(Span::styled("▌", Style::new().fg(accent)));
        left_w += 1;
    }

    let summary = format!("{} ", t!("tui.wiki.entriesCount", count = result_count));
    let summary_w = summary.width();
    let pad = (inner.width as usize)
        .saturating_sub(left_w + summary_w)
        .max(1);
    spans.push(Span::raw(" ".repeat(pad)));
    spans.push(Span::styled(summary, dim));
    Paragraph::new(Line::from(spans)).render(inner, buf);
}

#[allow(clippy::too_many_arguments)]
fn render_entry_list(
    area: Rect,
    buf: &mut Buffer,
    entries: &[WikiEntrySummary],
    visible_ids: &[String],
    selected_id: Option<&str>,
    focused: bool,
    loading: bool,
    accent: Color,
) {
    let theme = crate::theme::current();
    let border = Style::new().fg(if focused { accent } else { theme.text_faint });
    let block = Block::default()
        .title(Span::styled(
            t!("tui.wiki.listTitle", count = visible_ids.len()).to_string(),
            if focused {
                Style::new().fg(accent).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme.text_faint)
            },
        ))
        .borders(Borders::RIGHT)
        .border_style(border);
    let inner = block.inner(area);
    block.render(area, buf);

    if visible_ids.is_empty() {
        let msg = if loading {
            t!("tui.wiki.loading").to_string()
        } else {
            t!("tui.wiki.emptyList").to_string()
        };
        Paragraph::new(Line::styled(msg, Style::new().fg(theme.text_faint)))
            .wrap(Wrap { trim: false })
            .render(inner, buf);
        return;
    }

    let mut list_state = ListState::default();
    if let Some(id) = selected_id {
        if let Some(pos) = visible_ids.iter().position(|x| x == id) {
            list_state.select(Some(pos));
        }
    }

    let items: Vec<ListItem<'static>> = visible_ids
        .iter()
        .filter_map(|id| entries.iter().find(|e| &e.id == id))
        .map(|entry| entry_list_row(entry, selected_id == Some(entry.id.as_str()), inner.width))
        .collect();

    StatefulWidget::render(List::new(items), inner, buf, &mut list_state);
}

fn entry_list_row(entry: &WikiEntrySummary, selected: bool, width: u16) -> ListItem<'static> {
    let theme = crate::theme::current();
    let marker = if selected { "▸ " } else { "  " };
    let mut spans = vec![
        Span::styled(
            marker,
            if selected {
                Style::new().fg(theme.highlight)
            } else {
                Style::new().fg(theme.text_faint)
            },
        ),
        Span::styled(
            entry.title.clone(),
            if selected {
                Style::new().fg(theme.text).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme.text_dim)
            },
        ),
    ];

    if let Some(tag) = entry.tags.first() {
        let suffix = if entry.tags.len() > 1 {
            format!(" #{tag} +{}", entry.tags.len() - 1)
        } else {
            format!(" #{tag}")
        };
        let used: usize = spans.iter().map(|s| s.content.width()).sum();
        if used + suffix.width() <= width as usize {
            spans.push(Span::styled(suffix, Style::new().fg(theme.text_faint)));
        }
    }

    ListItem::new(Line::from(spans))
}

fn render_reader_pane(area: Rect, buf: &mut Buffer, state: &mut WikiBrowserState, accent: Color) {
    let theme = crate::theme::current();
    let focused = state.focus == WikiFocus::Reader;
    let links_count = state
        .selected_links()
        .map(|l| l.out_links.len() + l.in_links.len())
        .unwrap_or(0);

    let tab_bar = build_reader_tab_bar(state.reader_tab, focused, links_count, accent);
    let block = Block::default().title(tab_bar);
    let inner = block.inner(area);
    block.render(area, buf);

    if inner.width == 0 || inner.height == 0 {
        return;
    }
    state.last_reader_height = inner.height;

    if state.selected_id.is_none() {
        Paragraph::new(Line::styled(
            t!("tui.wiki.noEntrySelected").to_string(),
            Style::new().fg(theme.text_faint),
        ))
        .render(inner, buf);
        return;
    }

    if state.selected_detail().is_none() {
        let msg = if state.loading_detail {
            t!("tui.wiki.loadingEntry").to_string()
        } else {
            t!("tui.wiki.noEntrySelected").to_string()
        };
        Paragraph::new(Line::styled(msg, Style::new().fg(theme.text_faint))).render(inner, buf);
        return;
    }

    match state.reader_tab {
        WikiReaderTab::Content => {
            // Reserve 1 column on the right for the vertical scrollbar.
            let content_width = inner.width.saturating_sub(1).max(1);
            let content_area = Rect {
                width: content_width,
                ..inner
            };
            let Some((lines, total_rows)) = state
                .ensure_rendered_content(content_width)
                .map(|(lines, rows)| (lines.to_vec(), rows))
            else {
                return;
            };
            let max_scroll = total_rows.saturating_sub(inner.height as usize) as u16;
            let scroll = state.reader_scroll.min(max_scroll);
            state.reader_scroll = scroll;

            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0))
                .render(content_area, buf);

            let scrollbar_area = Rect {
                y: area.y + 1,
                height: area.height.saturating_sub(1),
                ..area
            };
            let mut scrollbar_state = ScrollbarState::new(total_rows).position(scroll as usize);
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .style(Style::new().fg(theme.text_faint))
                .render(scrollbar_area, buf, &mut scrollbar_state);
        }
        WikiReaderTab::Links => {
            render_links_tab(inner, buf, state, accent);
        }
    }
}

fn build_reader_tab_bar(
    active: WikiReaderTab,
    focused: bool,
    links_count: usize,
    accent: Color,
) -> Line<'static> {
    let theme = crate::theme::current();
    let mut spans = Vec::new();
    for (index, tab) in WikiReaderTab::TABS.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("│", Style::new().fg(theme.text_faint)));
        }
        let label = match tab {
            WikiReaderTab::Content => format!(" {} ", t!("tui.wiki.tabContent")),
            WikiReaderTab::Links => {
                format!(" {} ({links_count}) ", t!("tui.wiki.tabLinks"))
            }
        };
        let style = if tab == active {
            if focused {
                Style::new().fg(accent).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme.text_dim).add_modifier(Modifier::BOLD)
            }
        } else {
            Style::new().fg(theme.text_faint)
        };
        spans.push(Span::styled(label, style));
    }
    Line::from(spans)
}

fn render_links_tab(area: Rect, buf: &mut Buffer, state: &WikiBrowserState, accent: Color) {
    let theme = crate::theme::current();
    let Some(links) = state.selected_links() else {
        Paragraph::new(Line::styled(
            t!("tui.wiki.noLinks").to_string(),
            Style::new().fg(theme.text_faint),
        ))
        .render(area, buf);
        return;
    };

    let items = state.link_items();
    if items.is_empty() {
        Paragraph::new(Line::styled(
            t!("tui.wiki.noLinks").to_string(),
            Style::new().fg(theme.text_faint),
        ))
        .render(area, buf);
        return;
    }

    let focused = state.focus == WikiFocus::Reader;
    let mut rows: Vec<ListItem<'static>> = Vec::new();
    let mut selected_visual_row = None;

    if !links.out_links.is_empty() {
        rows.push(ListItem::new(Line::styled(
            format!(
                " {}",
                t!("tui.wiki.outLinks", count = links.out_links.len())
            ),
            Style::new()
                .fg(theme.text_faint)
                .add_modifier(Modifier::BOLD),
        )));
        for (idx, link) in links.out_links.iter().enumerate() {
            let is_sel = idx == state.link_selected;
            if is_sel {
                selected_visual_row = Some(rows.len());
            }
            rows.push(link_row("→", &link.title, is_sel, focused, accent));
        }
    }

    if !links.in_links.is_empty() {
        if !links.out_links.is_empty() {
            rows.push(ListItem::new(Line::raw("")));
        }
        rows.push(ListItem::new(Line::styled(
            format!(" {}", t!("tui.wiki.inLinks", count = links.in_links.len())),
            Style::new()
                .fg(theme.text_faint)
                .add_modifier(Modifier::BOLD),
        )));
        let base = links.out_links.len();
        for (offset, link) in links.in_links.iter().enumerate() {
            let idx = base + offset;
            let is_sel = idx == state.link_selected;
            if is_sel {
                selected_visual_row = Some(rows.len());
            }
            rows.push(link_row("←", &link.title, is_sel, focused, accent));
        }
    }

    let mut list_state = ListState::default();
    list_state.select(selected_visual_row);
    StatefulWidget::render(List::new(rows), area, buf, &mut list_state);
}

fn link_row(
    arrow: &str,
    title: &str,
    selected: bool,
    focused: bool,
    accent: Color,
) -> ListItem<'static> {
    let theme = crate::theme::current();
    let marker = if selected { " ▸ " } else { "   " };
    let title_style = if selected {
        Style::new()
            .fg(if focused { accent } else { theme.text })
            .add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme.text_dim)
    };
    ListItem::new(Line::from(vec![
        Span::styled(
            marker,
            if selected {
                Style::new().fg(theme.highlight)
            } else {
                Style::new().fg(theme.text_faint)
            },
        ),
        Span::styled(format!("{arrow} "), Style::new().fg(theme.text_faint)),
        Span::styled(title.to_string(), title_style),
    ]))
}

fn build_entry_content_lines(
    detail: &WikiEntryDetail,
    links: &WikiEntryLinks,
    width: u16,
) -> Vec<Line<'static>> {
    let theme = crate::theme::current();
    let mut lines: Vec<Line<'static>> = Vec::new();

    // Title
    lines.push(Line::styled(
        detail.title.clone(),
        Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
    ));

    // Compact metadata row: updated time + link counts
    let mut meta_spans = Vec::new();
    if detail.mtime > 0 {
        meta_spans.push(Span::styled(
            format!(
                "{} {}",
                t!("tui.wiki.updated"),
                format_timestamp(detail.mtime)
            ),
            Style::new().fg(theme.text_faint),
        ));
    }
    if !links.out_links.is_empty() || !links.in_links.is_empty() {
        if !meta_spans.is_empty() {
            meta_spans.push(Span::styled("  ·  ", Style::new().fg(theme.text_faint)));
        }
        meta_spans.push(Span::styled(
            format!("→{}  ←{}", links.out_links.len(), links.in_links.len()),
            Style::new().fg(theme.text_dim),
        ));
    }
    if !meta_spans.is_empty() {
        lines.push(Line::from(meta_spans));
    }

    // Aliases
    if !detail.alias.is_empty() {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}: ", t!("tui.wiki.aliases")),
                Style::new().fg(theme.text_faint),
            ),
            Span::styled(detail.alias.join(", "), Style::new().fg(theme.text_dim)),
        ]));
    }

    // Tags
    if !detail.tags.is_empty() {
        let mut tag_spans = vec![Span::styled(
            format!("{}: ", t!("tui.wiki.tags")),
            Style::new().fg(theme.text_faint),
        )];
        for (i, tag) in detail.tags.iter().enumerate() {
            if i > 0 {
                tag_spans.push(Span::raw(" "));
            }
            tag_spans.push(Span::styled(
                format!("#{tag}"),
                Style::new().fg(theme.highlight),
            ));
        }
        lines.push(Line::from(tag_spans));
    }

    // Divider
    let rule_w = (width as usize).clamp(8, 72);
    lines.push(Line::styled(
        "─".repeat(rule_w),
        Style::new().fg(theme.text_faint),
    ));
    lines.push(Line::raw(""));

    // Markdown body
    if detail.content.trim().is_empty() {
        lines.push(Line::styled(
            t!("tui.wiki.emptyContent").to_string(),
            Style::new().fg(theme.text_faint),
        ));
    } else {
        lines.extend(render_markdown_to_lines(
            &detail.content,
            width.max(12) as usize,
        ));
    }

    lines
}

fn format_timestamp(secs: i64) -> String {
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| secs.to_string())
}

fn render_status_bar(area: Rect, buf: &mut Buffer, state: &WikiBrowserState, accent: Color) {
    let theme = crate::theme::current();
    let mut spans = vec![Span::styled(
        format!(
            " {} ",
            match state.focus {
                WikiFocus::Entries => t!("tui.wiki.focusEntries"),
                WikiFocus::Reader => t!("tui.wiki.focusReader"),
                WikiFocus::Search => t!("tui.wiki.focusSearch"),
            }
        ),
        Style::new().fg(accent).add_modifier(Modifier::BOLD),
    )];

    if let Some(error) = &state.error {
        spans.push(Span::styled(
            format!(" {error}"),
            Style::new().fg(theme.error),
        ));
    } else if !state.status.is_empty() {
        spans.push(Span::styled(
            format!(" {}", state.status),
            Style::new().fg(theme.text_dim),
        ));
    }

    let hints = if !state.history.is_empty() {
        format!("  {} ", t!("tui.wiki.hintsWithBack"))
    } else {
        format!("  {} ", t!("tui.wiki.hints"))
    };
    spans.push(Span::styled(hints, Style::new().fg(theme.text_faint)));

    Paragraph::new(Line::from(spans)).render(area, buf);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_summary(id: &str, title: &str, tags: &[&str], alias: &[&str]) -> WikiEntrySummary {
        WikiEntrySummary {
            id: id.into(),
            title: title.into(),
            alias: alias.iter().map(|s| (*s).into()).collect(),
            tags: tags.iter().map(|s| (*s).into()).collect(),
            ctime: 1_700_000_000,
            mtime: 1_700_000_100,
        }
    }

    fn sample_detail(id: &str, title: &str, content: &str) -> WikiEntryDetail {
        WikiEntryDetail {
            id: id.into(),
            title: title.into(),
            alias: vec!["Alias One".into()],
            tags: vec!["bio".into(), "protocol".into()],
            content: content.into(),
            ctime: 1_700_000_000,
            mtime: 1_700_000_100,
        }
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn local_search_filters_by_title_alias_and_tag() {
        let mut state = WikiBrowserState::default();
        state.set_entries(
            String::new(),
            vec![
                sample_summary(
                    "1",
                    "DESeq2 Normalization",
                    &["rnaseq"],
                    &["median-of-ratios"],
                ),
                sample_summary("2", "Single Cell QC", &["scrna"], &[]),
            ],
        );
        assert_eq!(state.selected_id.as_deref(), Some("1"));

        // Enter search mode and type a tag matching only entry 2.
        assert_eq!(
            state.handle_key(press(KeyCode::Char('/'))),
            WikiBrowserAction::None
        );
        assert_eq!(state.focus, WikiFocus::Search);
        for ch in "scrna".chars() {
            let _ = state.handle_key(press(KeyCode::Char(ch)));
        }
        assert_eq!(state.visible_entries().len(), 1);
        assert_eq!(state.selected_id.as_deref(), Some("2"));

        // Enter triggers server-side BM25 search and returns focus to Entries.
        assert_eq!(
            state.handle_key(press(KeyCode::Enter)),
            WikiBrowserAction::SearchServer
        );
        assert_eq!(state.focus, WikiFocus::Entries);
    }

    #[test]
    fn links_tab_follows_link_and_backspace_navigates_back() {
        let mut state = WikiBrowserState::default();
        state.set_entries(
            String::new(),
            vec![
                sample_summary("1", "Alpha", &[], &[]),
                sample_summary("2", "Beta", &[], &[]),
            ],
        );
        state.set_entry_detail(
            sample_detail("1", "Alpha", "# Heading\nSee [[Beta]]."),
            WikiEntryLinks {
                out_links: vec![WikiLinkRef {
                    id: "2".into(),
                    title: "Beta".into(),
                }],
                in_links: vec![],
            },
        );

        // Move focus to Reader, switch to Links tab, press Enter to follow link -> "2".
        state.handle_key(press(KeyCode::Tab));
        assert_eq!(state.focus, WikiFocus::Reader);
        state.handle_key(press(KeyCode::Char('l')));
        assert_eq!(state.reader_tab, WikiReaderTab::Links);

        let action = state.handle_key(press(KeyCode::Enter));
        assert_eq!(action, WikiBrowserAction::LoadEntry("2".into()));
        assert_eq!(state.selected_id.as_deref(), Some("2"));
        assert_eq!(state.reader_tab, WikiReaderTab::Content);
        assert_eq!(state.history, vec!["1".to_string()]);

        // Backspace jumps back to "1".
        let back = state.handle_key(press(KeyCode::Backspace));
        assert_eq!(back, WikiBrowserAction::LoadEntry("1".into()));
        assert_eq!(state.selected_id.as_deref(), Some("1"));
        assert!(state.history.is_empty());
    }

    #[test]
    fn renders_markdown_and_links_without_panic() {
        let mut state = WikiBrowserState::default();
        state.set_entries(
            String::new(),
            vec![sample_summary("1", "RNA-seq 词条", &["rnaseq"], &[])],
        );
        state.set_entry_detail(
            sample_detail(
                "1",
                "RNA-seq 词条",
                "# 概览\n\n| Method | Tool |\n| --- | --- |\n| DE | DESeq2 |\n\n```rust\nfn main() {}\n```\n",
            ),
            WikiEntryLinks::default(),
        );

        let area = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(area);
        WikiBrowserWidget::default().render(area, &mut buf, &mut state);

        // Switch to Links tab and render again.
        state.reader_tab = WikiReaderTab::Links;
        WikiBrowserWidget::default().render(area, &mut buf, &mut state);

        // Narrow terminal renders compact notice cleanly.
        let small = Rect::new(0, 0, 30, 8);
        let mut small_buf = Buffer::empty(small);
        WikiBrowserWidget::default().render(small, &mut small_buf, &mut state);
    }
}

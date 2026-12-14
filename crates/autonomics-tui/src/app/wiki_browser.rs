//! Wiki browser popup: daemon-backed entry listing, BM25 search, Markdown
//! reading, and link traversal.

use std::collections::HashMap;

use i18n::t;
use ratatui::prelude::StatefulWidget;

use super::*;
use crate::widgets::wiki_browser::{WikiBrowserAction, WikiBrowserWidget};

impl App {
    pub(super) fn open_wiki_browser(&mut self) {
        self.state.wiki_browser.visible = true;
        self.refresh_wiki_entries();
    }

    pub(super) fn close_wiki_browser(&mut self) {
        self.state.wiki_browser.visible = false;
    }

    /// Fetch wiki entries matching the current search query (or the latest 200
    /// entries when the query is empty). A monotonic token discards stale replies.
    fn refresh_wiki_entries(&mut self) {
        let query = self.state.wiki_browser.query.trim().to_owned();
        self.state.wiki_list_token = self.state.wiki_list_token.wrapping_add(1);
        let token = self.state.wiki_list_token;
        self.state.wiki_browser.loading_list = true;
        self.state.wiki_browser.status = t!("tui.wiki.loading").to_string();

        let client = self.client.clone();
        let event_tx = self.app_event_tx.clone();
        self.spawn_client_task("wiki_list_entries", move || async move {
            let result = if query.is_empty() {
                client
                    .wiki_list_entries(200, 0)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                search_wiki_summaries(&client, &query).await
            };
            event_tx.send(crate::app_event::AppEvent::WikiEntriesLoaded {
                token,
                query,
                result,
            });
        });
    }

    /// Fetch the full Markdown body and outgoing/incoming links for one entry.
    fn fetch_wiki_entry_detail(&mut self, entry_id: String) {
        if !self.state.wiki_browser.visible {
            return;
        }
        self.state.wiki_detail_token = self.state.wiki_detail_token.wrapping_add(1);
        let token = self.state.wiki_detail_token;
        self.state.wiki_browser.loading_detail = true;

        let client = self.client.clone();
        let event_tx = self.app_event_tx.clone();
        self.spawn_client_task("wiki_entry_detail", move || async move {
            let detail_res = client.wiki_get_entry(&entry_id).await;
            let result = match detail_res {
                Ok(detail) => {
                    let links = client.wiki_entry_links(&entry_id).await.unwrap_or_default();
                    Ok((detail, links))
                }
                Err(error) => Err(error.to_string()),
            };
            event_tx.send(crate::app_event::AppEvent::WikiEntryLoaded {
                token,
                entry_id,
                result,
            });
        });
    }

    pub(super) fn handle_wiki_browser_key(&mut self, key: &KeyEvent) {
        match self.state.wiki_browser.handle_key(*key) {
            WikiBrowserAction::None => {}
            WikiBrowserAction::Close => self.close_wiki_browser(),
            WikiBrowserAction::Refresh => {
                self.refresh_wiki_entries();
                if let Some(id) = self.state.wiki_browser.selected_id.clone() {
                    self.fetch_wiki_entry_detail(id);
                }
            }
            WikiBrowserAction::SearchServer => self.refresh_wiki_entries(),
            WikiBrowserAction::LoadEntry(id) => self.fetch_wiki_entry_detail(id),
        }
    }

    pub(super) fn render_wiki_browser(
        &mut self,
        area: ratatui::layout::Rect,
        buf: &mut ratatui::prelude::Buffer,
    ) {
        let popup_width = area.width.saturating_sub(4).min(area.width);
        let popup_height = area.height.saturating_sub(3).min(area.height);
        let title = t!("tui.wiki.title");
        let popup = crate::widgets::popup::Popup::new(
            &title,
            crate::widgets::popup::PopupControls::default(),
        )
        .width(popup_width)
        .height(popup_height)
        .vertically_centered(true)
        .accent(crate::theme::current().accent);
        let inner = popup.render(area, buf);
        WikiBrowserWidget::default().render(inner, buf, &mut self.state.wiki_browser);
    }

    pub(super) fn apply_wiki_entries(
        &mut self,
        token: u64,
        query: String,
        result: Result<Vec<gateway::proto::WikiEntrySummary>, String>,
    ) {
        if token != self.state.wiki_list_token {
            return;
        }
        match result {
            Ok(entries) => {
                let count = entries.len();
                let selected_before = self.state.wiki_browser.selected_id.clone();
                self.state.wiki_browser.set_entries(query, entries);
                self.state.wiki_browser.status =
                    t!("tui.wiki.loadedCount", count = count).to_string();
                let selected_after = self.state.wiki_browser.selected_id.clone();
                if let Some(id) = selected_after {
                    if selected_before.as_deref() != Some(id.as_str())
                        || !self.state.wiki_browser.details.contains_key(&id)
                    {
                        self.fetch_wiki_entry_detail(id);
                    }
                }
            }
            Err(error) => {
                self.state.wiki_browser.loading_list = false;
                self.state.wiki_browser.status.clear();
                self.state.wiki_browser.error = Some(error);
            }
        }
    }

    pub(super) fn apply_wiki_entry_detail(
        &mut self,
        token: u64,
        entry_id: String,
        result: Result<
            (
                gateway::proto::WikiEntryDetail,
                gateway::proto::WikiEntryLinks,
            ),
            String,
        >,
    ) {
        if token != self.state.wiki_detail_token
            || self.state.wiki_browser.selected_id.as_deref() != Some(entry_id.as_str())
        {
            return;
        }
        match result {
            Ok((detail, links)) => {
                self.state.wiki_browser.set_entry_detail(detail, links);
            }
            Err(error) => {
                self.state.wiki_browser.loading_detail = false;
                self.state.wiki_browser.error = Some(error);
            }
        }
    }
}

/// Run daemon-side BM25 search and materialize ordered `WikiEntrySummary` rows.
async fn search_wiki_summaries(
    client: &gateway::GatewayClient,
    query: &str,
) -> Result<Vec<gateway::proto::WikiEntrySummary>, String> {
    let hits = client
        .wiki_search(query, 50)
        .await
        .map_err(|e| e.to_string())?;
    if hits.is_empty() {
        return Ok(Vec::new());
    }

    let listed = client.wiki_list_entries(200, 0).await.unwrap_or_default();
    let mut by_id: HashMap<String, gateway::proto::WikiEntrySummary> = listed
        .into_iter()
        .map(|entry| (entry.id.clone(), entry))
        .collect();

    let mut out = Vec::with_capacity(hits.len());
    for hit in hits {
        if let Some(summary) = by_id.remove(&hit.entry_id) {
            out.push(summary);
        } else if let Ok(detail) = client.wiki_get_entry(&hit.entry_id).await {
            out.push(gateway::proto::WikiEntrySummary {
                id: detail.id,
                title: detail.title,
                alias: detail.alias,
                tags: detail.tags,
                ctime: detail.ctime,
                mtime: detail.mtime,
            });
        }
    }
    Ok(out)
}

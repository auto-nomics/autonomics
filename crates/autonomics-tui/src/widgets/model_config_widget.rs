//! Model selection widget: a tree view of built-in and custom provider models.
//!
//! SDK registry entries are **built-in** and read-only. Database rows are
//! **custom** entries (user-added or remote-catalogue imports) and can be
//! edited. A configured provider exposes both kinds of models.
//!
//! **Tree layout**:
//! ```text
//! ▼ deepseek +                ← configured, expanded (top)
//!   ● deepseek-v4-pro [built-in]
//!     deepseek-flash [custom]
//! ▶ mimo +                    ← configured, collapsed
//! ── minimax x                ← unconfigured (bottom, not expandable)
//! ```
//!
//! **Config panel**: when the user presses `Ctrl+E` on a provider row, a
//! credential editor opens on the right pane with two fields —
//! **API Key** and **Base URL** — switchable via `Tab`. Within the Base URL
//! field, `Up`/`Down` cycle through the provider's preset endpoints (leaving
//! the textarea free for custom URL entry).
//!
//! **Data flow**: App builds [`ModelConfigState`] from the SDK registry + DB
//! credentials/models. The widget renders the distinction and emits save
//! commands; persistence stays in the daemon.

use agentik_sdk::model::{ModelInfo, ProviderType};
use agentik_sdk::provider::registry;
use crossterm::event::KeyModifiers;
use i18n::t;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    prelude::{StatefulWidget, Widget},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, List, ListItem, ListState, Padding, Paragraph,
        StatefulWidgetRef,
    },
};

use crate::widgets::model_editor_widget::{
    ModelEditorOutcome, ModelEditorState, ModelEditorWidget,
};
use crate::xai_textarea::{TextArea, TextAreaState};

pub use crate::widgets::model_editor_widget::ModelDraft;

/// Commands that the widget asks the App to execute (for operations requiring
/// external resources like DB access).
#[derive(Debug)]
pub enum ConfigCommand {
    /// Persist the api_key and base_url for `provider_name` to the database.
    SaveProvider {
        provider_name: String,
        api_key: String,
        base_url: String,
    },
    /// Persist and activate the selected model.
    SelectModel {
        provider_name: String,
        model_name: String,
    },
    /// Persist the model as the default for subsequently created agents.
    SetDefaultModel {
        provider_name: String,
        model_name: String,
    },
    /// Fetch the provider's live remote catalogue (public `/v1/models`
    /// endpoint; currently OpenRouter). Only emitted for configured
    /// providers — the app layer re-checks catalogue support.
    FetchRemoteCatalog {
        provider_name: String,
        base_url: String,
    },
    /// Persist a user-owned model created from a configured provider.
    SaveModel {
        provider_name: String,
        original_model_name: Option<String>,
        draft: ModelDraft,
    },
    /// Remove a custom model row. The widget gates by `model.custom`; the
    /// storage layer enforces the same invariant server-side so this stays
    /// safe even if a built-in row were addressed by accident.
    DeleteModel {
        provider_name: String,
        model_name: String,
    },
    /// Reload the provider catalogue from the DB and SDK registry.
    ReloadCatalog,
    /// Start the ChatGPT subscription OAuth browser login (issued by the
    /// openai provider's dedicated panel). The App layer runs the callback
    /// server, copies the authorize URL, and awaits the completion event.
    StartChatgptLogin { provider_name: String },
    /// Generate a Gemini OAuth authorization URL (google_one / code_assist / ai_studio).
    StartGeminiAuthUrl {
        oauth_type: String,
        project_id: Option<String>,
    },
    /// Exchange a pasted Gemini OAuth callback URL or authorization code for tokens.
    ExchangeGeminiCode {
        session_id: String,
        state: Option<String>,
        code: String,
        oauth_type: Option<String>,
        project_id: Option<String>,
    },
    /// Close the model config popup.
    Close,
    /// Nothing to do.
    None,
}

// ── Data model ─────────────────────────────────────────

/// One built-in provider entry, augmented with the user's configuration state.
pub struct CatalogProvider {
    pub provider_type: ProviderType,
    /// Display name derived from the provider type (e.g. `"deepseek"`).
    pub name: String,
    /// All known base URL endpoints for this provider (default first).
    /// Source: [`registry::known_base_urls`].
    pub base_urls: Vec<String>,
    /// Currently selected base URL — either a DB-stored override or the
    /// provider default. Drawn from the DB on `build_catalog`.
    pub selected_base_url: String,
    /// Built-in presets plus editable custom entries for this provider.
    pub models: Vec<ModelInfo>,
    /// Whether the user has configured credentials for this provider.
    pub configured: bool,
    /// The api_key stored in the DB (if configured). For the openai
    /// provider this is the raw token-blob JSON — never rendered or echoed
    /// into an editor; the dedicated ChatGPT panel shows [`Self::chatgpt`].
    pub api_key: Option<String>,
    /// ChatGPT subscription login summary (when the openai row's api_key
    /// is a valid token blob).
    pub chatgpt: Option<gateway::proto::OpenaiTokenState>,
    /// Gemini OAuth login summary (when the gemini row's api_key is a valid
    /// `GeminiTokenBlob` JSON).
    pub gemini: Option<agentik_sdk::provider::gemini::oauth::GeminiTokenBlob>,
    /// Whether the tree node is currently expanded (only meaningful if
    /// `configured` is true).
    pub expanded: bool,
}

/// A row in the flattened tree — used for cursor navigation and rendering.
#[derive(Clone, Copy)]
enum FlatItem {
    /// Provider header row. Index into `ModelConfigState::providers`.
    Provider(usize),
    /// Model row under a configured + expanded provider.
    /// Indices: (provider index, model index within that provider).
    Model(usize, usize),
}

/// Which input field in the config panel currently has focus.
#[derive(Default, PartialEq, Eq, Copy, Clone)]
pub enum ConfigField {
    #[default]
    ApiKey,
    BaseUrl,
}

/// Which field is focused in the Gemini OAuth panel.
#[derive(Default, PartialEq, Eq, Copy, Clone)]
pub enum GeminiField {
    #[default]
    OAuthType,
    ProjectId,
    CallbackCode,
}

const GEMINI_OAUTH_TYPES: [&str; 4] = ["google_one", "code_assist", "ai_studio", "antigravity"];

#[derive(Default)]
pub enum ProviderPanelState {
    #[default]
    Preview,
    Config {
        provider_name: String,
        api_key: TextArea,
        api_key_state: TextAreaState,
        base_url: TextArea,
        base_url_state: TextAreaState,
        /// All preset URLs for this provider — cycled with `Up`/`Down` while
        /// the Base URL field is focused.
        base_url_presets: Vec<String>,
        /// Which of the two fields is currently being typed into.
        focused_field: ConfigField,
    },
    /// ChatGPT subscription login panel (openai provider only, replacing
    /// the credential editor: subscription mode has no API key input).
    Chatgpt { provider_name: String },
    /// Gemini OAuth login panel (supports google_one / code_assist / ai_studio
    /// OAuth URL + callback code exchange, plus Ctrl+K to switch to plain API key).
    Gemini {
        provider_name: String,
        oauth_type_idx: usize,
        project_id: TextArea,
        project_id_state: TextAreaState,
        callback_code: TextArea,
        callback_code_state: TextAreaState,
        focused_field: GeminiField,
        session_id: Option<String>,
        session_state: Option<String>,
    },
}

#[derive(Default)]
pub enum ModelPanelState {
    #[default]
    Preview,
    Edit(Box<ModelEditorState>),
    /// Two-step destructive confirmation: the first `Ctrl+X` enters this
    /// state with the target locked in; the second `Ctrl+X` emits the
    /// delete command, anything else (Esc, Enter, j/k, search typing…)
    /// cancels back to [`Preview`].
    DeleteConfirm {
        provider_name: String,
        model_name: String,
    },
}

/// In-memory state for the model config widget.
pub struct ModelConfigState {
    /// Providers sorted: configured first, then alphabetical.
    pub providers: Vec<CatalogProvider>,
    /// Cursor position in the flattened visible list.
    pub cursor: usize,
    /// The active model as a full `"provider:model"` spec — both parts must
    /// match for a tree row to light up, so same-named models under
    /// different providers never share the active marker.
    pub active_model_spec: Option<String>,
    pub provider_panel_state: ProviderPanelState,
    pub model_panel_state: ModelPanelState,
    /// Quick-filter search query. When non-empty, the tree auto-expands to
    /// show only providers/models whose names match (case-insensitive
    /// substring). Editing is backed by `xai_textarea`; Esc clears the query
    /// (press Esc again to close).
    pub query: String,
    /// Editor for the search query. `query` is kept as a filtered mirror so
    /// tree filtering and tests can continue to use a plain string.
    search_textarea: TextArea,
    search_textarea_state: TextAreaState,
    /// Hardware cursor position recorded by the most recent render.
    pub cursor_pos: Option<(u16, u16)>,
}

impl Default for ModelConfigState {
    fn default() -> Self {
        let mut search_textarea = TextArea::new();
        search_textarea.show_scrollbar = false;
        Self {
            providers: Vec::new(),
            cursor: 0,
            active_model_spec: None,
            provider_panel_state: Default::default(),
            model_panel_state: Default::default(),
            query: String::new(),
            search_textarea,
            search_textarea_state: Default::default(),
            cursor_pos: None,
        }
    }
}

impl ModelConfigState {
    /// Build the flat list of visible rows.
    ///
    /// **No filter**: provider headers + indented models for
    /// configured/expanded providers.
    ///
    /// **With filter** (query non-empty): providers whose name matches show
    /// all their models (configured only); configured providers with matching
    /// model names show only those models; unconfigured providers whose name
    /// matches show as a header with no children.  Expansion state is
    /// ignored while filtering — matched content is always visible.
    fn flat_items(&self) -> Vec<FlatItem> {
        let needle = self.query.trim().to_lowercase();
        let filtering = !needle.is_empty();
        let mut items = Vec::new();
        for (pi, p) in self.providers.iter().enumerate() {
            if filtering {
                let provider_name_match = p.name.to_lowercase().contains(&needle);
                // Only show models from configured providers while filtering.
                let matching_models: Vec<usize> = if !p.configured {
                    Vec::new()
                } else if provider_name_match {
                    (0..p.models.len()).collect()
                } else {
                    p.models
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| m.model_name.to_lowercase().contains(&needle))
                        .map(|(mi, _)| mi)
                        .collect()
                };
                if provider_name_match || !matching_models.is_empty() {
                    items.push(FlatItem::Provider(pi));
                    for mi in matching_models {
                        items.push(FlatItem::Model(pi, mi));
                    }
                }
            } else {
                items.push(FlatItem::Provider(pi));
                if p.configured && p.expanded {
                    for (mi, _) in p.models.iter().enumerate() {
                        items.push(FlatItem::Model(pi, mi));
                    }
                }
            }
        }
        items
    }

    /// Mirror the textarea contents into the filter query and clamp the list.
    fn sync_search_query(&mut self) {
        self.query = self.search_textarea.text().to_string();
        self.clamp_cursor();
    }

    /// Insert a terminal bracketed paste into the currently focused model
    /// config field: the search editor in preview mode, provider credential
    /// editor, or custom-model editor when one is open.
    pub fn insert_paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        if let ProviderPanelState::Config {
            api_key,
            base_url,
            focused_field,
            ..
        } = &mut self.provider_panel_state
        {
            match *focused_field {
                ConfigField::ApiKey => api_key.insert_str(text),
                ConfigField::BaseUrl => base_url.insert_str(text),
            }
        } else if let ProviderPanelState::Gemini {
            project_id,
            callback_code,
            focused_field,
            session_id,
            ..
        } = &mut self.provider_panel_state
        {
            match *focused_field {
                GeminiField::ProjectId => project_id.insert_str(text),
                GeminiField::CallbackCode => callback_code.insert_str(text),
                GeminiField::OAuthType => {
                    if session_id.is_some() {
                        *focused_field = GeminiField::CallbackCode;
                        callback_code.insert_str(text);
                    }
                }
            }
        } else if matches!(
            self.provider_panel_state,
            ProviderPanelState::Chatgpt { .. }
        ) {
            // The login panel has no editable fields; a paste landing in
            // the search box is noise — ignore it.
        } else {
            if let ModelPanelState::Edit(editor) = &mut self.model_panel_state {
                editor.insert_paste(text);
                return;
            }
            self.search_textarea.insert_str(text);
            self.sync_search_query();
        }
    }

    /// Attach the active Gemini OAuth PKCE session once the daemon returns the auth URL.
    pub fn attach_gemini_oauth_session(&mut self, session_id: String, state: String) {
        if let ProviderPanelState::Gemini {
            session_id: sid_slot,
            session_state: st_slot,
            focused_field,
            ..
        } = &mut self.provider_panel_state
        {
            *sid_slot = Some(session_id);
            *st_slot = Some(state);
            *focused_field = GeminiField::CallbackCode;
        }
    }

    /// Close the Gemini OAuth panel back to Preview after login completes.
    pub fn close_gemini_panel(&mut self) {
        if matches!(self.provider_panel_state, ProviderPanelState::Gemini { .. }) {
            self.provider_panel_state = ProviderPanelState::Preview;
        }
    }

    /// Clamp cursor into the valid range of the current flat list.
    fn clamp_cursor(&mut self) {
        let len = self.flat_items().len();
        if len == 0 {
            self.cursor = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    /// Move cursor by `delta`, wrapping around.
    pub fn move_cursor(&mut self, delta: i32) {
        let items = self.flat_items();
        if items.is_empty() {
            return;
        }
        let len = items.len() as i32;
        let mut i = self.cursor as i32 + delta;
        if i < 0 {
            i = len - 1;
        } else if i >= len {
            i = 0;
        }
        self.cursor = i as usize;
    }

    /// Toggle expansion of the provider at the cursor (no-op if unconfigured).
    pub fn toggle_expand_at_cursor(&mut self) {
        let items = self.flat_items();
        if let Some(FlatItem::Provider(pi)) = items.get(self.cursor) {
            let pi = *pi;
            if self.providers[pi].configured {
                self.providers[pi].expanded = !self.providers[pi].expanded;
            }
        }
    }

    /// The model info at the cursor position, if the cursor is on a model row.
    fn open_add_model(&mut self, pi: usize) -> ConfigCommand {
        if !self.providers[pi].configured {
            return ConfigCommand::None;
        }
        self.model_panel_state = ModelPanelState::Edit(Box::new(ModelEditorState::new_add(
            self.providers[pi].name.clone(),
        )));
        ConfigCommand::None
    }

    fn open_edit_model(&mut self, pi: usize, mi: usize) -> ConfigCommand {
        let model = &self.providers[pi].models[mi];
        if !model.custom {
            return ConfigCommand::None;
        }
        self.model_panel_state = ModelPanelState::Edit(Box::new(ModelEditorState::new_edit(
            self.providers[pi].name.clone(),
            model.clone(),
        )));
        ConfigCommand::None
    }

    /// Enter the two-step delete confirmation substate. The widget stores
    /// the target here; a second `Ctrl+X` in [`handle_key`] promotes the
    /// substate into a [`ConfigCommand::DeleteModel`] payload.
    fn open_delete_model(&mut self, pi: usize, mi: usize) {
        let model = &self.providers[pi].models[mi];
        if !model.custom {
            return;
        }
        self.model_panel_state = ModelPanelState::DeleteConfirm {
            provider_name: self.providers[pi].name.clone(),
            model_name: model.model_name.clone(),
        };
    }

    /// Handle keys and return any command the App should execute.
    ///
    /// - **Preview mode**: navigation, expand/collapse, select model, `Ctrl+E`
    ///   to add or edit provider credentials, `Ctrl+F` to fetch the
    ///   provider's live remote catalogue, `Ctrl+R` to reload the catalogue,
    ///   and `Ctrl+D` to set the default model for new agents.
    /// - **Config mode**: typing into the focused field (API Key or Base URL),
    ///   `Tab` to switch focus, `Up`/`Down` on the Base URL field to cycle
    ///   through preset endpoints, Esc to cancel, Enter to confirm (returns
    ///   `SaveProvider` command for DB persistence).
    ///
    /// Returns `ConfigCommand::None` for unrecognized keys so the caller can
    /// perform any additional handling.
    pub fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> ConfigCommand {
        use crossterm::event::{KeyCode, KeyEvent};
        let key: KeyEvent = key;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        let consumed = |cc: ConfigCommand| {
            // Mark as consumed by not returning None.
            cc
        };

        // Custom-model editor owns the keyboard while it is open.
        if let ModelPanelState::Edit(editor) = &mut self.model_panel_state {
            let provider_name = editor.provider_name.clone();
            let original_model_name = editor.original_model_name.clone();
            return match editor.handle_key(key) {
                ModelEditorOutcome::Cancel => {
                    self.model_panel_state = ModelPanelState::Preview;
                    consumed(ConfigCommand::None)
                }
                ModelEditorOutcome::Save(draft) => {
                    self.model_panel_state = ModelPanelState::Preview;
                    consumed(ConfigCommand::SaveModel {
                        provider_name,
                        original_model_name,
                        draft,
                    })
                }
                ModelEditorOutcome::Continue => consumed(ConfigCommand::None),
            };
        }

        // Delete confirmation owns the keyboard while armed. A second
        // Ctrl+X promotes the target to a DeleteModel command; Esc (or
        // any other key) drops back to Preview so a stray key never
        // destroys data.
        if let ModelPanelState::DeleteConfirm {
            provider_name,
            model_name,
        } = std::mem::replace(&mut self.model_panel_state, ModelPanelState::Preview)
        {
            return match key.code {
                KeyCode::Char('x') if ctrl => consumed(ConfigCommand::DeleteModel {
                    provider_name,
                    model_name,
                }),
                _ => consumed(ConfigCommand::None),
            };
        }

        // ── ChatGPT login panel ──
        if let ProviderPanelState::Chatgpt { provider_name } = &self.provider_panel_state {
            let provider_name = provider_name.clone();
            return match key.code {
                KeyCode::Esc => {
                    self.provider_panel_state = ProviderPanelState::Preview;
                    consumed(ConfigCommand::None)
                }
                // L starts the login / R logs in again (the same action
                // while already signed in).
                KeyCode::Char('l')
                | KeyCode::Char('L')
                | KeyCode::Char('r')
                | KeyCode::Char('R') => {
                    self.provider_panel_state = ProviderPanelState::Preview;
                    consumed(ConfigCommand::StartChatgptLogin { provider_name })
                }
                _ => consumed(ConfigCommand::None),
            };
        }

        // ── Gemini OAuth panel ──
        if let ProviderPanelState::Gemini {
            provider_name,
            oauth_type_idx,
            project_id,
            callback_code,
            focused_field,
            session_id,
            session_state,
            ..
        } = &mut self.provider_panel_state
        {
            match key.code {
                KeyCode::Esc => {
                    self.provider_panel_state = ProviderPanelState::Preview;
                    return consumed(ConfigCommand::None);
                }
                // Ctrl+K switches to the standard API Key editor (for AI Studio API keys).
                KeyCode::Char('k') if ctrl => {
                    let pname = provider_name.clone();
                    if let Some(provider) = self.providers.iter().find(|p| p.name == pname) {
                        let mut api_key_ta = TextArea::new();
                        if let Some(ref key) = provider.api_key
                            && !agentik_sdk::provider::gemini::oauth::looks_like_token_blob(key)
                        {
                            api_key_ta.set_text(key);
                        }
                        let mut base_url_ta = TextArea::new();
                        base_url_ta
                            .set_text(agentik_sdk::provider::gemini::oauth::AI_STUDIO_BASE_URL);
                        self.provider_panel_state = ProviderPanelState::Config {
                            provider_name: provider.name.clone(),
                            api_key: api_key_ta,
                            api_key_state: TextAreaState::default(),
                            base_url: base_url_ta,
                            base_url_state: TextAreaState::default(),
                            base_url_presets: provider.base_urls.clone(),
                            focused_field: ConfigField::ApiKey,
                        };
                    }
                    return consumed(ConfigCommand::None);
                }
                KeyCode::Tab => {
                    *focused_field = match *focused_field {
                        GeminiField::OAuthType => GeminiField::ProjectId,
                        GeminiField::ProjectId => GeminiField::CallbackCode,
                        GeminiField::CallbackCode => GeminiField::OAuthType,
                    };
                    return consumed(ConfigCommand::None);
                }
                KeyCode::BackTab => {
                    *focused_field = match *focused_field {
                        GeminiField::OAuthType => GeminiField::CallbackCode,
                        GeminiField::ProjectId => GeminiField::OAuthType,
                        GeminiField::CallbackCode => GeminiField::ProjectId,
                    };
                    return consumed(ConfigCommand::None);
                }
                KeyCode::Up | KeyCode::Left if *focused_field == GeminiField::OAuthType => {
                    *oauth_type_idx =
                        (*oauth_type_idx + GEMINI_OAUTH_TYPES.len() - 1) % GEMINI_OAUTH_TYPES.len();
                    return consumed(ConfigCommand::None);
                }
                KeyCode::Down | KeyCode::Right if *focused_field == GeminiField::OAuthType => {
                    *oauth_type_idx = (*oauth_type_idx + 1) % GEMINI_OAUTH_TYPES.len();
                    return consumed(ConfigCommand::None);
                }
                KeyCode::Char('g') if ctrl => {
                    let oauth_type = GEMINI_OAUTH_TYPES[*oauth_type_idx].to_string();
                    let pid = project_id.text().trim().to_string();
                    return consumed(ConfigCommand::StartGeminiAuthUrl {
                        oauth_type,
                        project_id: (!pid.is_empty()).then_some(pid),
                    });
                }
                KeyCode::Enter => {
                    let oauth_type = GEMINI_OAUTH_TYPES[*oauth_type_idx].to_string();
                    let pid = project_id.text().trim().to_string();
                    let pid_opt = (!pid.is_empty()).then_some(pid);
                    let code_val = callback_code.text().trim().to_string();
                    if let Some(sid) = session_id.clone()
                        && !code_val.is_empty()
                    {
                        return consumed(ConfigCommand::ExchangeGeminiCode {
                            session_id: sid,
                            state: session_state.clone(),
                            code: code_val,
                            oauth_type: Some(oauth_type),
                            project_id: pid_opt,
                        });
                    }
                    return consumed(ConfigCommand::StartGeminiAuthUrl {
                        oauth_type,
                        project_id: pid_opt,
                    });
                }
                _ => {
                    match *focused_field {
                        GeminiField::ProjectId => project_id.input(key),
                        GeminiField::CallbackCode => callback_code.input(key),
                        GeminiField::OAuthType => {}
                    }
                    return consumed(ConfigCommand::None);
                }
            }
        }

        // ── Config mode ──
        if let ProviderPanelState::Config {
            api_key,
            base_url,
            base_url_presets,
            focused_field,
            ..
        } = &mut self.provider_panel_state
        {
            return match key.code {
                KeyCode::Esc => {
                    self.provider_panel_state = ProviderPanelState::Preview;
                    consumed(ConfigCommand::None)
                }
                // Tab / BackTab: switch focus between the two fields.
                KeyCode::Tab | KeyCode::BackTab => {
                    *focused_field = match *focused_field {
                        ConfigField::ApiKey => ConfigField::BaseUrl,
                        ConfigField::BaseUrl => ConfigField::ApiKey,
                    };
                    consumed(ConfigCommand::None)
                }
                // Up/Down on Base URL field: cycle preset endpoints.
                KeyCode::Up
                    if *focused_field == ConfigField::BaseUrl && !base_url_presets.is_empty() =>
                {
                    let cur = base_url.text();
                    let idx = base_url_presets
                        .iter()
                        .position(|u| u == cur)
                        .map(|i| {
                            if i == 0 {
                                base_url_presets.len() - 1
                            } else {
                                i - 1
                            }
                        })
                        .unwrap_or(0);
                    base_url.set_text(&base_url_presets[idx]);
                    consumed(ConfigCommand::None)
                }
                KeyCode::Down
                    if *focused_field == ConfigField::BaseUrl && !base_url_presets.is_empty() =>
                {
                    let cur = base_url.text();
                    let idx = base_url_presets
                        .iter()
                        .position(|u| u == cur)
                        .map(|i| (i + 1) % base_url_presets.len())
                        .unwrap_or(0);
                    base_url.set_text(&base_url_presets[idx]);
                    consumed(ConfigCommand::None)
                }
                KeyCode::Enter => {
                    // Confirm: write the entered values back to the provider entry.
                    let mut command = ConfigCommand::None;
                    if let ProviderPanelState::Config {
                        provider_name,
                        api_key,
                        base_url,
                        ..
                    } = std::mem::replace(
                        &mut self.provider_panel_state,
                        ProviderPanelState::Preview,
                    ) {
                        let key_val = api_key.text().trim().to_string();
                        let url_val = base_url.text().trim().to_string();
                        if let Some(p) = self.providers.iter_mut().find(|p| p.name == provider_name)
                        {
                            p.api_key = if key_val.is_empty() {
                                None
                            } else {
                                Some(key_val.clone())
                            };
                            p.configured =
                                p.api_key.is_some() || p.provider_type == ProviderType::Ollama;
                            p.expanded = p.configured;
                            if !url_val.is_empty() {
                                p.selected_base_url = url_val.clone();
                            }
                        }
                        // Ask App to persist to DB.
                        command = ConfigCommand::SaveProvider {
                            provider_name,
                            api_key: key_val,
                            base_url: url_val,
                        };
                    }
                    consumed(command)
                }
                _ => {
                    // Forward to the focused textarea.
                    match *focused_field {
                        ConfigField::ApiKey => api_key.input(key),
                        ConfigField::BaseUrl => base_url.input(key),
                    }
                    consumed(ConfigCommand::None)
                }
            };
        }

        // ── Preview mode ──
        match key.code {
            KeyCode::Esc => {
                if !self.query.is_empty() {
                    self.search_textarea.set_text("");
                    self.search_textarea.clear_history();
                    self.search_textarea_state = Default::default();
                    self.sync_search_query();
                    consumed(ConfigCommand::None)
                } else {
                    consumed(ConfigCommand::Close)
                }
            }
            // Arrow keys always navigate, even while filtering.
            KeyCode::Down => {
                self.move_cursor(1);
                consumed(ConfigCommand::None)
            }
            KeyCode::Up => {
                self.move_cursor(-1);
                consumed(ConfigCommand::None)
            }
            // Vim-style navigation only when not filtering.
            KeyCode::Char('j') if self.query.is_empty() => {
                self.move_cursor(1);
                consumed(ConfigCommand::None)
            }
            KeyCode::Char('k') if self.query.is_empty() => {
                self.move_cursor(-1);
                consumed(ConfigCommand::None)
            }
            KeyCode::Right | KeyCode::Tab if !ctrl && self.query.is_empty() => {
                self.toggle_expand_at_cursor();
                consumed(ConfigCommand::None)
            }
            KeyCode::Left | KeyCode::BackTab if !ctrl && self.query.is_empty() => {
                self.toggle_expand_at_cursor();
                consumed(ConfigCommand::None)
            }
            KeyCode::Char('l') if self.query.is_empty() => {
                self.toggle_expand_at_cursor();
                consumed(ConfigCommand::None)
            }
            KeyCode::Char('h') if self.query.is_empty() => {
                self.toggle_expand_at_cursor();
                consumed(ConfigCommand::None)
            }
            KeyCode::Enter => {
                let flat = self.flat_items();
                if let Some(FlatItem::Model(pi, mi)) = flat.get(self.cursor).copied() {
                    let provider = &self.providers[pi];
                    // Only allow selecting models from configured providers.
                    if !provider.configured {
                        return consumed(ConfigCommand::None);
                    }
                    let model = &provider.models[mi];
                    self.active_model_spec =
                        Some(format!("{}:{}", provider.name, model.model_name));
                    consumed(ConfigCommand::SelectModel {
                        provider_name: provider.name.clone(),
                        model_name: model.model_name.clone(),
                    })
                } else {
                    consumed(ConfigCommand::None)
                }
            }
            // Set the selected model as the default used when creating new
            // agents. This deliberately does not hot-swap an active agent.
            KeyCode::Char('d') if ctrl => {
                let flat = self.flat_items();
                if let Some(FlatItem::Model(pi, mi)) = flat.get(self.cursor).copied() {
                    let provider = &self.providers[pi];
                    if provider.configured {
                        let model = &provider.models[mi];
                        return consumed(ConfigCommand::SetDefaultModel {
                            provider_name: provider.name.clone(),
                            model_name: model.model_name.clone(),
                        });
                    }
                }
                consumed(ConfigCommand::None)
            }
            // Enter provider config mode when cursor is on a provider row
            // (`Ctrl+E` also remains available while filtering). The openai
            // provider gets the dedicated ChatGPT login panel instead of
            // the credential editor — subscription login has no API key.
            KeyCode::Char('e') if ctrl => {
                let flat = self.flat_items();
                if let Some(FlatItem::Provider(pi)) = flat.get(self.cursor) {
                    let pi = *pi;
                    let provider = &self.providers[pi];
                    if provider.provider_type == ProviderType::Openai {
                        self.provider_panel_state = ProviderPanelState::Chatgpt {
                            provider_name: provider.name.clone(),
                        };
                        return consumed(ConfigCommand::None);
                    }
                    if provider.provider_type == ProviderType::Gemini {
                        let oauth_type_idx = provider
                            .gemini
                            .as_ref()
                            .and_then(|b| {
                                GEMINI_OAUTH_TYPES
                                    .iter()
                                    .position(|t| *t == b.oauth_type.as_str())
                            })
                            .unwrap_or(0);
                        let mut project_id_ta = TextArea::new();
                        if let Some(pid) = provider
                            .gemini
                            .as_ref()
                            .and_then(|b| b.project_id.as_deref())
                        {
                            project_id_ta.set_text(pid);
                        }
                        self.provider_panel_state = ProviderPanelState::Gemini {
                            provider_name: provider.name.clone(),
                            oauth_type_idx,
                            project_id: project_id_ta,
                            project_id_state: TextAreaState::default(),
                            callback_code: TextArea::new(),
                            callback_code_state: TextAreaState::default(),
                            focused_field: GeminiField::OAuthType,
                            session_id: None,
                            session_state: None,
                        };
                        return consumed(ConfigCommand::None);
                    }
                    let mut api_key_ta = TextArea::new();
                    if let Some(ref key) = provider.api_key {
                        api_key_ta.set_text(key);
                    }
                    let mut base_url_ta = TextArea::new();
                    base_url_ta.set_text(&provider.selected_base_url);
                    self.provider_panel_state = ProviderPanelState::Config {
                        provider_name: provider.name.clone(),
                        api_key: api_key_ta,
                        api_key_state: TextAreaState::default(),
                        base_url: base_url_ta,
                        base_url_state: TextAreaState::default(),
                        base_url_presets: provider.base_urls.clone(),
                        focused_field: ConfigField::ApiKey,
                    };
                }
                consumed(ConfigCommand::None)
            }
            // Add a custom model rooted at the focused provider.
            KeyCode::Char('a') if ctrl => {
                let flat = self.flat_items();
                if let Some(FlatItem::Provider(pi)) = flat.get(self.cursor).copied() {
                    return self.open_add_model(pi);
                }
                consumed(ConfigCommand::None)
            }
            // Edit custom models only. SDK presets are intentionally immutable.
            KeyCode::Char('o') if ctrl => {
                let flat = self.flat_items();
                if let Some(FlatItem::Model(pi, mi)) = flat.get(self.cursor).copied() {
                    return self.open_edit_model(pi, mi);
                }
                consumed(ConfigCommand::None)
            }
            // Delete a custom model row. Built-in presets are refused.
            // The widget enters a two-step confirmation substate — pressing
            // Ctrl+X again promotes the target to a DeleteModel command,
            // any other key cancels back to Preview.
            KeyCode::Char('x') if ctrl => {
                let flat = self.flat_items();
                if let Some(FlatItem::Model(pi, mi)) = flat.get(self.cursor).copied() {
                    self.open_delete_model(pi, mi);
                }
                consumed(ConfigCommand::None)
            }
            // Fetch the provider's live remote catalogue. Only meaningful
            // for providers with a public catalogue endpoint; the app layer
            // re-checks support and toasts on failure.
            KeyCode::Char('f') if ctrl => {
                let flat = self.flat_items();
                let pi = match flat.get(self.cursor) {
                    Some(FlatItem::Provider(pi)) => *pi,
                    Some(FlatItem::Model(pi, _)) => *pi,
                    None => return consumed(ConfigCommand::None),
                };
                let provider = &self.providers[pi];
                if provider.configured {
                    return consumed(ConfigCommand::FetchRemoteCatalog {
                        provider_name: provider.name.clone(),
                        base_url: provider.selected_base_url.clone(),
                    });
                }
                consumed(ConfigCommand::None)
            }
            // Reload provider/config data from external storage and the SDK
            // registry. Unlike plain characters, Ctrl shortcuts do not filter.
            KeyCode::Char('r') if ctrl => consumed(ConfigCommand::ReloadCatalog),
            // All remaining keys, including Ctrl+V and cursor-editing keys,
            // belong to the xai_textarea search editor.
            _ => {
                self.search_textarea.input(key);
                self.sync_search_query();
                consumed(ConfigCommand::None)
            }
        }
    }
}

// ── Widget ─────────────────────────────────────────────

pub struct ModelConfigWidget;

impl StatefulWidgetRef for ModelConfigWidget {
    type State = ModelConfigState;

    fn render_ref(&self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        // Vertical: search bar (1) + separator (1) + content (rest).
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // search input
                Constraint::Length(1), // separator
                Constraint::Min(3),    // content
            ])
            .split(area);

        render_search_bar(v_chunks[0], buf, state);

        // Separator line.
        Block::default()
            .borders(Borders::BOTTOM)
            .border_style(Style::default().fg(crate::theme::current().text_faint))
            .render(v_chunks[1], buf);

        // Content area: tree (left) + detail/config (right).
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(v_chunks[2]);

        // Tree is always rendered on the left.
        render_tree(chunks[0], buf, state);

        if let ModelPanelState::Edit(editor) = &mut state.model_panel_state {
            ModelEditorWidget.render(chunks[1], buf, editor);
            state.cursor_pos = editor.cursor_pos();
            return;
        }

        if let ModelPanelState::DeleteConfirm {
            provider_name,
            model_name,
        } = &state.model_panel_state
        {
            let provider_name = provider_name.clone();
            let model_name = model_name.clone();
            render_delete_confirm(chunks[1], buf, state, &provider_name, &model_name);
            return;
        }

        match &mut state.provider_panel_state {
            ProviderPanelState::Preview => {
                render_detail(chunks[1], buf, state);
            }
            ProviderPanelState::Chatgpt { provider_name } => {
                render_chatgpt_panel(chunks[1], buf, &state.providers, provider_name);
            }
            ProviderPanelState::Gemini {
                provider_name,
                oauth_type_idx,
                project_id,
                project_id_state,
                callback_code,
                callback_code_state,
                focused_field,
                session_id,
                ..
            } => {
                render_gemini_panel(
                    chunks[1],
                    buf,
                    &state.providers,
                    provider_name,
                    *oauth_type_idx,
                    project_id,
                    project_id_state,
                    callback_code,
                    callback_code_state,
                    *focused_field,
                    session_id.as_deref(),
                    &mut state.cursor_pos,
                );
            }
            ProviderPanelState::Config {
                provider_name,
                api_key,
                api_key_state,
                base_url,
                base_url_state,
                base_url_presets,
                focused_field,
            } => {
                render_config_panel(
                    chunks[1],
                    buf,
                    &state.providers,
                    provider_name,
                    api_key,
                    api_key_state,
                    base_url,
                    base_url_state,
                    base_url_presets,
                    *focused_field,
                    &mut state.cursor_pos,
                );
            }
        }
    }
}

// ── Search bar ─────────────────────────────────────────

const SEARCH_PROMPT_GUTTER: u16 = 2;

fn render_search_bar(area: Rect, buf: &mut Buffer, state: &mut ModelConfigState) {
    let theme = crate::theme::current();
    let prompt_style = if state.search_textarea.is_empty() {
        Style::default().fg(theme.text_faint)
    } else {
        Style::default()
            .fg(theme.accent_alt)
            .add_modifier(Modifier::BOLD)
    };
    buf.set_string(area.x, area.y, ">", prompt_style);

    let textarea_area = if area.width > SEARCH_PROMPT_GUTTER {
        Rect {
            x: area.x + SEARCH_PROMPT_GUTTER,
            width: area.width - SEARCH_PROMPT_GUTTER,
            ..area
        }
    } else {
        area
    };

    if state.search_textarea.is_empty() {
        let placeholder_style = Style::default()
            .fg(theme.text_faint)
            .add_modifier(Modifier::DIM);
        let placeholder = t!("tui.modelConfig.searchPlaceholder").to_string();
        let truncated = placeholder.chars().take(textarea_area.width as usize);
        let text: String = truncated.collect();
        buf.set_string(textarea_area.x, textarea_area.y, text, placeholder_style);
        state.cursor_pos = Some((textarea_area.x, textarea_area.y));
    } else {
        let textarea: &TextArea = &state.search_textarea;
        textarea.render_ref(textarea_area, buf, &mut state.search_textarea_state);
        state.cursor_pos = state
            .search_textarea
            .cursor_pos_with_state(textarea_area, state.search_textarea_state);
    }
}

// ── Tree list ──────────────────────────────────────────

fn render_tree(area: Rect, buf: &mut Buffer, state: &ModelConfigState) {
    let theme = crate::theme::current();
    let flat = state.flat_items();

    let items: Vec<ListItem> = flat
        .iter()
        .map(|&item| match item {
            FlatItem::Provider(pi) => {
                let p = &state.providers[pi];
                let (arrow, style) = if !p.configured {
                    ("──", Style::default().fg(theme.text_faint))
                } else if p.expanded {
                    ("▼", Style::default().fg(theme.warning))
                } else {
                    ("▶", Style::default().fg(theme.warning))
                };
                let check = if p.configured { "+" } else { "x" };
                let check_color = if p.configured {
                    theme.success
                } else {
                    theme.text_faint
                };

                ListItem::new(Line::from(vec![
                    Span::styled(format!("{arrow} "), style),
                    Span::styled(
                        p.name.clone(),
                        if p.configured {
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text_faint)
                        },
                    ),
                    Span::styled(format!(" {check}"), Style::default().fg(check_color)),
                ]))
            }
            FlatItem::Model(pi, mi) => {
                let p = &state.providers[pi];
                let m = &p.models[mi];
                let active = state.active_model_spec.as_deref()
                    == Some(&format!("{}:{}", p.name, m.model_name));
                let icon = if active { "●" } else { " " };
                let icon_color = if active {
                    theme.success
                } else {
                    theme.text_faint
                };
                let indent = "    "; // 4 spaces under provider
                let origin = if m.custom { "[custom]" } else { "[built-in]" };
                let origin_color = if m.custom {
                    theme.accent
                } else {
                    theme.text_faint
                };

                ListItem::new(Line::from(vec![
                    Span::raw(indent),
                    Span::styled(format!("{icon} "), Style::default().fg(icon_color)),
                    Span::styled(
                        m.model_name.clone(),
                        Style::default().fg(if active { theme.text } else { theme.text_dim }),
                    ),
                    Span::raw("  "),
                    Span::styled(origin, Style::default().fg(origin_color)),
                ]))
            }
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .title(Line::from(vec![
                    Span::styled(
                        t!("tui.modelConfig.providers").to_string(),
                        Style::default().fg(theme.warning),
                    ),
                    Span::styled(
                        t!(
                            "tui.modelConfig.configuredCount",
                            count = state.providers.iter().filter(|p| p.configured).count()
                        )
                        .to_string(),
                        Style::default().fg(theme.text_faint),
                    ),
                ])),
        )
        .highlight_style(
            Style::default()
                .bg(theme.text_faint)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut list_state = ListState::default();
    list_state.select(if flat.is_empty() {
        None
    } else {
        Some(state.cursor)
    });
    ratatui::widgets::StatefulWidget::render(list, area, buf, &mut list_state);
}

// ── Detail panel ───────────────────────────────────────

fn render_detail(area: Rect, buf: &mut Buffer, state: &ModelConfigState) {
    let theme = crate::theme::current();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .title(Span::styled(
            t!("tui.modelConfig.details").to_string(),
            Style::default().fg(theme.warning),
        ));
    let inner = block.inner(area);
    block.render(area, buf);

    let flat = state.flat_items();
    let Some(&item) = flat.get(state.cursor) else {
        let p = Paragraph::new(t!("tui.modelConfig.nothingSelected").to_string())
            .style(Style::default().fg(theme.text_faint));
        ratatui::widgets::Widget::render(p, inner, buf);
        return;
    };

    let lines = match item {
        FlatItem::Provider(pi) => {
            let p = &state.providers[pi];
            let label =
                |k: &str| Span::styled(format!(" {:<14}: ", k), Style::default().fg(theme.accent));
            let val = |v: String| Span::styled(v, Style::default().fg(theme.text));
            let dim = |v: String| Span::styled(v, Style::default().fg(theme.text_faint));
            let green = |v: String| Span::styled(v, Style::default().fg(theme.success));
            let red = |v: String| Span::styled(v, Style::default().fg(theme.error));

            vec![
                Line::from(vec![
                    label(&t!("tui.modelConfig.fProvider")),
                    val(p.name.clone()),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fCustomModels")),
                    val(format!(
                        "{}/{}",
                        p.models.iter().filter(|m| m.custom).count(),
                        p.models.len()
                    )),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fShortcut")),
                    dim(t!("tui.modelConfig.shortcutValue").to_string()),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fType")),
                    dim(format!("{:?}", p.provider_type)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fBaseUrl")),
                    dim(p.selected_base_url.clone()),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fEndpoints")),
                    dim(format!("{}", p.base_urls.len())),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fStatus")),
                    if p.configured {
                        green(t!("tui.modelConfig.statusConfigured").to_string())
                    } else {
                        red(t!("tui.modelConfig.statusNotConfigured").to_string())
                    },
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fModels")),
                    val(t!("tui.modelConfig.modelsBuiltIn", count = p.models.len()).to_string()),
                ]),
            ]
            .into_iter()
            .chain(p.chatgpt.as_ref().map(|blob| {
                Line::from(vec![
                    label(&t!("tui.modelConfig.fLogin")),
                    green(format!(
                        "{} ({})",
                        blob.email
                            .as_deref()
                            .unwrap_or(&t!("tui.modelConfig.emailUnknown")),
                        blob.plan_type
                            .as_deref()
                            .unwrap_or(&t!("tui.modelConfig.planUnknown")),
                    )),
                ])
            }))
            .chain(p.gemini.as_ref().map(|blob| {
                Line::from(vec![
                    label(&t!("tui.modelConfig.fLogin")),
                    green(format!(
                        "{}{}",
                        blob.oauth_type.as_str(),
                        blob.project_id
                            .as_deref()
                            .map(|pid| format!(" · {pid}"))
                            .unwrap_or_default(),
                    )),
                ])
            }))
            .collect::<Vec<_>>()
        }
        FlatItem::Model(pi, mi) => {
            let p = &state.providers[pi];
            let m = &p.models[mi];
            let active =
                state.active_model_spec.as_deref() == Some(&format!("{}:{}", p.name, m.model_name));
            let label =
                |k: &str| Span::styled(format!(" {:<14}: ", k), Style::default().fg(theme.accent));
            let val = |v: String| Span::styled(v, Style::default().fg(theme.text));
            let dim = |v: String| Span::styled(v, Style::default().fg(theme.text_faint));

            vec![
                Line::from(vec![
                    label(&t!("tui.modelConfig.fModel")),
                    val(m.model_name.clone()),
                    if active {
                        Span::styled(
                            t!("tui.modelConfig.activeMark").to_string(),
                            Style::default().fg(theme.success),
                        )
                    } else {
                        Span::raw("")
                    },
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fProvider")),
                    val(p.name.clone()),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fOrigin")),
                    if m.custom {
                        val(t!("tui.modelConfig.originCustom").to_string())
                    } else {
                        dim(t!("tui.modelConfig.originBuiltIn").to_string())
                    },
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fContextLen")),
                    val(format!("{}", m.context_length)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fMaxOutput")),
                    val(format!("{}", m.max_output_tokens)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fFnCall")),
                    val(yn(m.supports_function_calling)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fStreaming")),
                    val(yn(m.supports_streaming)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fThinking")),
                    val(format!(
                        "{}{}",
                        yn(m.supports_thinking),
                        if m.thinking_enabled { " (on)" } else { "" }
                    )),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fVision")),
                    val(yn(m.vision_ability)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fInPrice")),
                    dim(format!("${:.2}/M tok", m.input_token_price)),
                ]),
                Line::from(vec![
                    label(&t!("tui.modelConfig.fOutPrice")),
                    dim(format!("${:.2}/M tok", m.output_token_price)),
                ]),
            ]
        }
    };

    let p = Paragraph::new(lines).block(Block::default().padding(Padding::vertical(1)));
    ratatui::widgets::Widget::render(p, inner, buf);
}

// ── Config panel (provider credential editor) ──────────

/// ChatGPT subscription login panel: read-only sign-in status and hints
/// (no editable fields; the blob JSON is never echoed back).
fn render_chatgpt_panel(
    area: Rect,
    buf: &mut Buffer,
    providers: &[CatalogProvider],
    provider_name: &str,
) {
    let theme = crate::theme::current();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.warning))
        .title(Line::from(vec![
            Span::styled(
                t!("tui.modelConfig.chatgptLogin").to_string(),
                Style::default().fg(theme.warning),
            ),
            Span::raw(" "),
            Span::styled(provider_name, Style::default().fg(theme.text)),
        ]))
        .title_bottom(
            Line::from(t!("tui.modelConfig.loginFooter").to_string()).alignment(Alignment::Center),
        );
    let inner = block.inner(area);
    block.render(area, buf);

    let provider = providers.iter().find(|p| p.name == provider_name);
    let label = |k: &str| Span::styled(format!(" {:<10}: ", k), Style::default().fg(theme.accent));
    let val = |v: String| Span::styled(v, Style::default().fg(theme.text));
    let dim = |v: String| Span::styled(v, Style::default().fg(theme.text_faint));
    let green = |v: String| Span::styled(v, Style::default().fg(theme.success));

    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            label(&t!("tui.modelConfig.fMode")),
            val(t!("tui.modelConfig.modeValue").to_string()),
        ]),
        Line::from(vec![
            label(&t!("tui.modelConfig.fAbout")),
            dim(t!("tui.modelConfig.aboutLine1").to_string()),
        ]),
        Line::from(vec![
            Span::raw("            "),
            dim(t!("tui.modelConfig.aboutLine2").to_string()),
        ]),
        Line::raw(""),
    ];

    match provider.and_then(|p| p.chatgpt.as_ref()) {
        Some(blob) => {
            lines.push(Line::from(vec![
                label(&t!("tui.modelConfig.fStatus")),
                green(t!("tui.modelConfig.signedIn").to_string()),
            ]));
            lines.push(Line::from(vec![
                label(&t!("tui.modelConfig.fAccount")),
                val(blob
                    .email
                    .clone()
                    .unwrap_or_else(|| t!("tui.modelConfig.emailUnknown").into())),
            ]));
            lines.push(Line::from(vec![
                label(&t!("tui.modelConfig.fPlan")),
                val(blob
                    .plan_type
                    .clone()
                    .unwrap_or_else(|| t!("tui.modelConfig.unknown").into())),
            ]));
            if let Some(last_refresh) = blob.last_refresh {
                lines.push(Line::from(vec![
                    label(&t!("tui.modelConfig.fLastRefresh")),
                    dim(last_refresh.format("%Y-%m-%d %H:%M UTC").to_string()),
                ]));
            }
            lines.push(Line::raw(""));
            lines.push(Line::from(dim(t!("tui.modelConfig.reloginHint")
                .to_string()
                .to_string())));
        }
        None => {
            lines.push(Line::from(vec![
                label(&t!("tui.modelConfig.fStatus")),
                Span::styled(
                    t!("tui.modelConfig.notSignedIn").to_string(),
                    Style::default().fg(theme.error),
                ),
            ]));
            lines.push(Line::raw(""));
            lines.push(Line::from(dim(
                t!("tui.modelConfig.startLoginHint").to_string()
            )));
        }
    }

    let p = Paragraph::new(lines).block(Block::default().padding(Padding::vertical(1)));
    ratatui::widgets::Widget::render(p, inner, buf);
}

#[allow(clippy::too_many_arguments)]
fn render_gemini_panel(
    area: Rect,
    buf: &mut Buffer,
    providers: &[CatalogProvider],
    provider_name: &str,
    oauth_type_idx: usize,
    project_id: &TextArea,
    project_id_state: &mut TextAreaState,
    callback_code: &TextArea,
    callback_code_state: &mut TextAreaState,
    focused_field: GeminiField,
    session_id: Option<&str>,
    cursor_pos: &mut Option<(u16, u16)>,
) {
    let theme = crate::theme::current();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.warning))
        .title(Line::from(vec![
            Span::styled(
                t!("tui.modelConfig.geminiLogin").to_string(),
                Style::default().fg(theme.warning),
            ),
            Span::raw(" "),
            Span::styled(provider_name, Style::default().fg(theme.text)),
        ]))
        .title_bottom(
            Line::from(t!("tui.modelConfig.geminiFooter").to_string()).alignment(Alignment::Center),
        );
    let inner = block.inner(area);
    block.render(area, buf);

    let provider = providers.iter().find(|p| p.name == provider_name);
    let current_oauth_type = GEMINI_OAUTH_TYPES
        .get(oauth_type_idx)
        .copied()
        .unwrap_or("google_one");

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Min(0),
        ])
        .split(inner);

    let label = |k: &str| Span::styled(format!(" {:<10}: ", k), Style::default().fg(theme.accent));
    let val = |v: String| Span::styled(v, Style::default().fg(theme.text));
    let dim = |v: String| Span::styled(v, Style::default().fg(theme.text_faint));
    let green = |v: String| Span::styled(v, Style::default().fg(theme.success));

    let status_lines = match provider.and_then(|p| p.gemini.as_ref()) {
        Some(blob) => vec![
            Line::from(vec![
                label(&t!("tui.modelConfig.fStatus")),
                green(format!(
                    "{} ({})",
                    t!("tui.modelConfig.signedIn"),
                    blob.oauth_type.as_str()
                )),
            ]),
            Line::from(vec![
                label("Project"),
                val(blob
                    .project_id
                    .clone()
                    .unwrap_or_else(|| "(AI Studio)".to_string())),
            ]),
            Line::from(vec![
                label("Tier"),
                dim(blob.tier_id.clone().unwrap_or_else(|| "default".into())),
            ]),
        ],
        None => vec![
            Line::from(vec![
                label(&t!("tui.modelConfig.fStatus")),
                dim(if provider.is_some_and(|p| p.api_key.is_some()) {
                    "API Key".to_string()
                } else {
                    t!("tui.modelConfig.notSignedIn").to_string()
                }),
            ]),
            Line::from(dim(
                " Press Ctrl+G (or Enter) to open Google auth URL, then paste callback URL/code."
                    .to_string(),
            )),
            Line::from(dim(
                " Press Ctrl+K to configure a plain Gemini API key instead.".to_string(),
            )),
        ],
    };
    Paragraph::new(status_lines).render(rows[0], buf);

    let type_border = if focused_field == GeminiField::OAuthType {
        theme.accent
    } else {
        theme.text_faint
    };
    let type_box = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(type_border))
        .title(" OAuth Type [←/→] ");
    Paragraph::new(Line::from(vec![
        Span::raw(" "),
        Span::styled(
            current_oauth_type,
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            match current_oauth_type {
                "google_one" => "  (Google One / Gemini subscription)",
                "code_assist" => "  (GCP Code Assist)",
                "antigravity" => "  (Antigravity official client)",
                _ => "  (AI Studio custom OAuth client)",
            },
            Style::default().fg(theme.text_faint),
        ),
    ]))
    .block(type_box)
    .render(rows[1], buf);

    let pid_border = if focused_field == GeminiField::ProjectId {
        theme.accent
    } else {
        theme.text_faint
    };
    let pid_block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(pid_border))
        .title(" Project ID (optional, for code_assist) ");
    let pid_inner = pid_block.inner(rows[2]);
    pid_block.render(rows[2], buf);
    project_id.render_ref(pid_inner, buf, project_id_state);
    if focused_field == GeminiField::ProjectId {
        *cursor_pos = project_id.cursor_pos(pid_inner);
    }

    let code_border = if focused_field == GeminiField::CallbackCode {
        theme.accent
    } else {
        theme.text_faint
    };
    let code_title = if session_id.is_some() {
        " Callback URL or Code (session ready — press Enter to exchange) "
    } else {
        " Callback URL or Code (press Ctrl+G first to generate auth URL) "
    };
    let code_block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(code_border))
        .title(code_title);
    let code_inner = code_block.inner(rows[3]);
    code_block.render(rows[3], buf);
    callback_code.render_ref(code_inner, buf, callback_code_state);
    if focused_field == GeminiField::CallbackCode {
        *cursor_pos = callback_code.cursor_pos(code_inner);
    }
}
#[allow(clippy::too_many_arguments)]
fn render_config_panel(
    area: Rect,
    buf: &mut Buffer,
    providers: &[CatalogProvider],
    provider_name: &str,
    api_key: &TextArea,
    api_key_state: &mut TextAreaState,
    base_url: &TextArea,
    base_url_state: &mut TextAreaState,
    base_url_presets: &[String],
    focused_field: ConfigField,
    cursor_pos: &mut Option<(u16, u16)>,
) {
    let theme = crate::theme::current();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.warning))
        .title(Line::from(vec![
            Span::styled(
                t!("tui.modelConfig.configure").to_string(),
                Style::default().fg(theme.warning),
            ),
            Span::raw(" "),
            Span::styled(provider_name, Style::default().fg(theme.text)),
        ]))
        .title_bottom(
            Line::from(t!("tui.modelConfig.configureFooter").to_string())
                .alignment(Alignment::Center),
        );
    let inner = block.inner(area);
    block.render(area, buf);

    let provider = providers.iter().find(|p| p.name == provider_name);

    let label_style = Style::default().fg(theme.accent);
    let focused_label_style = Style::default()
        .fg(theme.warning)
        .add_modifier(Modifier::BOLD);
    let value_style = Style::default().fg(theme.text);
    let dim_style = Style::default().fg(theme.text_faint);

    // Rows: Provider + Type + blank + API Key label + api_key textarea +
    //       blank + Base URL label + base_url textarea + spacer.
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Provider
            Constraint::Length(1), // Type
            Constraint::Length(1), // blank
            Constraint::Length(1), // API Key label
            Constraint::Length(3), // api_key textarea (bordered box)
            Constraint::Length(1), // blank
            Constraint::Length(1), // Base URL label
            Constraint::Length(3), // base_url textarea (bordered box)
            Constraint::Min(0),    // spacer
        ])
        .split(inner);

    Paragraph::new(Line::from(vec![
        Span::styled(t!("tui.modelConfig.labelProvider").to_string(), label_style),
        Span::styled(provider_name.to_string(), value_style),
    ]))
    .render(rows[0], buf);

    let type_str = provider
        .map(|p| format!("{:?}", p.provider_type))
        .unwrap_or_default();
    Paragraph::new(Line::from(vec![
        Span::styled(t!("tui.modelConfig.labelType").to_string(), label_style),
        Span::styled(type_str, dim_style),
    ]))
    .render(rows[1], buf);

    // ── API Key field ──
    let api_label_style = if focused_field == ConfigField::ApiKey {
        focused_label_style
    } else {
        label_style
    };
    Paragraph::new(Line::from(vec![
        Span::styled(t!("tui.modelConfig.labelApiKey"), api_label_style),
        Span::raw(" "),
        Span::styled(t!("tui.modelConfig.required").to_string(), dim_style),
    ]))
    .render(rows[3], buf);

    let api_block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default().fg(if focused_field == ConfigField::ApiKey {
                theme.warning
            } else {
                theme.text_faint
            }),
        );
    let api_inner = api_block.inner(rows[4]);
    api_block.render(rows[4], buf);
    if api_inner.width > 0 && api_inner.height > 0 {
        api_key.render_ref(api_inner, buf, api_key_state);
    }

    // ── Base URL field ──
    // Compose a preset indicator: "[i/N preset]" if the textarea text matches
    // a known preset, otherwise "[custom]".
    let cur_url = base_url.text();
    let preset_tag = if cur_url.is_empty() {
        t!("tui.modelConfig.emptyPreset").to_string()
    } else if let Some(idx) = base_url_presets.iter().position(|u| u == cur_url) {
        format!("[{}/{} preset]", idx + 1, base_url_presets.len())
    } else {
        t!("tui.modelConfig.customPreset").to_string()
    };
    let url_label_style = if focused_field == ConfigField::BaseUrl {
        focused_label_style
    } else {
        label_style
    };
    Paragraph::new(Line::from(vec![
        Span::styled(t!("tui.modelConfig.labelBaseUrl"), url_label_style),
        Span::raw(" "),
        Span::styled(preset_tag, dim_style),
    ]))
    .render(rows[6], buf);

    let url_block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default().fg(if focused_field == ConfigField::BaseUrl {
                theme.warning
            } else {
                theme.text_faint
            }),
        );
    let url_inner = url_block.inner(rows[7]);
    url_block.render(rows[7], buf);
    if url_inner.width > 0 && url_inner.height > 0 {
        base_url.render_ref(url_inner, buf, base_url_state);
    }

    *cursor_pos = match focused_field {
        ConfigField::ApiKey => api_key.cursor_pos_with_state(api_inner, *api_key_state),
        ConfigField::BaseUrl => base_url.cursor_pos_with_state(url_inner, *base_url_state),
    };
}

fn yn(b: bool) -> String {
    if b {
        t!("tui.modelConfig.yes").to_string()
    } else {
        t!("tui.modelConfig.no").to_string()
    }
}

/// Confirmation overlay for the two-step delete flow. The tree stays
/// visible on the left while this panel occludes the detail/config area;
/// the user can either confirm with another `Ctrl+X` or cancel by
/// pressing anything else (the key handler routes the cancel path).
fn render_delete_confirm(
    area: Rect,
    buf: &mut Buffer,
    state: &mut ModelConfigState,
    provider_name: &str,
    model_name: &str,
) {
    let theme = crate::theme::current();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(theme.error))
        .title(Line::from(vec![
            Span::styled(
                t!("tui.modelConfig.deleteTitle").to_string(),
                Style::default().fg(theme.error),
            ),
            Span::raw(" "),
            Span::styled(provider_name, Style::default().fg(theme.text)),
        ]))
        .title_bottom(
            Line::from(t!("tui.modelConfig.deleteFooter").to_string()).alignment(Alignment::Center),
        );
    let inner = block.inner(area);
    block.render(area, buf);

    let warn = Style::default()
        .fg(theme.error)
        .add_modifier(Modifier::BOLD);
    let dim = Style::default().fg(theme.text_faint);
    let white = Style::default().fg(theme.text);
    let label = |k: &str| Span::styled(format!(" {:<12}: ", k), Style::default().fg(theme.accent));

    let lines = vec![
        Line::from(""),
        Line::from(vec![Span::styled(
            t!("tui.modelConfig.deleteCustomDetail").to_string(),
            warn,
        )]),
        Line::from(""),
        Line::from(vec![label("Provider"), Span::styled(provider_name, white)]),
        Line::from(vec![
            label(&t!("tui.modelConfig.fModel")),
            Span::styled(model_name, white),
        ]),
        Line::from(""),
        Line::from(vec![Span::styled(
            t!("tui.modelConfig.deleteBuiltinDetail").to_string(),
            dim,
        )]),
        Line::from(""),
        Line::from(vec![Span::styled(
            t!("tui.modelConfig.deleteConfirmHint").to_string(),
            white,
        )]),
    ];
    Paragraph::new(lines)
        .block(Block::default().padding(Padding::vertical(1)))
        .render(inner, buf);
    state.cursor_pos = None;
}

// ── Catalog builder (called by App) ────────────────────

/// Build the full provider catalogue from persisted custom models and the SDK
/// registry, marking each provider's configured state based on the DB rows.
///
/// `db_providers` is a map of `provider_type` string →
/// `(api_key, base_url_override)`. Providers present in this map with a
/// non-empty `api_key` are "configured".
///
/// `db_models` are custom entries persisted in the `models` table. They win
/// over same-named SDK presets; remaining built-in presets are appended.
///
/// The selected base URL is the DB-stored override when present, otherwise
/// the provider default. The full list of preset endpoints
/// ([`registry::known_base_urls`]) is exposed for switching in the editor.
///
/// The result is sorted: configured providers first (alphabetical), then
/// unconfigured (alphabetical). Configured providers start expanded.
pub fn build_catalog(
    db_providers: &[(String, String, String)], // (provider_type, api_key, base_url)
    db_models: &[gateway::model_bootstrap::ModelRow],
) -> ModelConfigState {
    let types = registry::known_provider_types();

    let mut providers: Vec<CatalogProvider> = types
        .into_iter()
        .map(|type_str| {
            let provider_type = ProviderType::from(type_str);
            // Persisted custom entries win over SDK presets. This lets users
            // edit context/capability metadata without modifying SDK source.
            let mut models: Vec<ModelInfo> = db_models
                .iter()
                .filter(|m| m.provider_name == type_str)
                .map(|m| m.to_model_info())
                .collect();
            let presets = registry::preset_models(&provider_type).unwrap_or_default();
            let db_names: std::collections::HashSet<String> =
                models.iter().map(|m| m.model_name.clone()).collect();
            models.extend(
                presets
                    .into_iter()
                    .filter(|preset| !db_names.contains(preset.model_name.as_str())),
            );
            models.sort_by(|a, b| a.model_name.cmp(&b.model_name));
            let preset_urls: Vec<String> = registry::known_base_urls(&provider_type)
                .into_iter()
                .map(|s| s.to_string())
                .collect();
            let default_url = preset_urls.first().cloned().unwrap_or_else(|| {
                registry::default_base_url(&provider_type)
                    .unwrap_or("")
                    .to_string()
            });

            // Match this provider against the DB rows.
            let db_match = db_providers
                .iter()
                .find(|(pt, _, _)| pt.eq_ignore_ascii_case(type_str));
            let requires_api_key = provider_type != ProviderType::Ollama;
            let (configured, api_key) = match db_match {
                Some((_, key, _)) if !key.is_empty() => (true, Some(key.clone())),
                Some((_, key, _)) if !requires_api_key && key.is_empty() => (true, None),
                _ => (false, None),
            };
            // The openai row's api_key is a token blob: a successful parse
            // records the login summary (rendered redacted); the raw JSON
            // never enters any editor.
            let chatgpt = if provider_type == ProviderType::Openai {
                api_key.as_deref().and_then(|k| {
                    agentik_sdk::provider::openai::oauth::TokenBlob::from_json(k)
                        .ok()
                        .map(|blob| gateway::proto::OpenaiTokenState {
                            present: true,
                            expired: blob.access_token_expired(),
                            email: blob.email,
                            plan_type: blob.plan_type,
                            last_refresh: Some(blob.last_refresh),
                        })
                })
            } else {
                None
            };
            let gemini = if provider_type == ProviderType::Gemini {
                api_key.as_deref().and_then(|k| {
                    agentik_sdk::provider::gemini::oauth::GeminiTokenBlob::from_json(k).ok()
                })
            } else {
                None
            };
            // Selected base URL: DB override if non-empty, else the default.
            let selected_base_url = db_match
                .and_then(|(_, _, url)| {
                    if url.is_empty() {
                        None
                    } else {
                        Some(url.clone())
                    }
                })
                .unwrap_or(default_url);

            CatalogProvider {
                name: type_str.to_string(),
                provider_type,
                base_urls: preset_urls,
                selected_base_url,
                models,
                configured,
                api_key,
                chatgpt,
                gemini,
                // Configured providers start expanded.
                expanded: configured,
            }
        })
        .collect();

    // Sort: configured first, then alphabetical by name.
    providers.sort_by(|a, b| match (a.configured, b.configured) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });

    ModelConfigState {
        providers,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn key(c: char, ctrl: bool) -> KeyEvent {
        KeyEvent::new(
            KeyCode::Char(c),
            if ctrl {
                KeyModifiers::CONTROL
            } else {
                KeyModifiers::NONE
            },
        )
    }

    #[test]
    fn provider_edit_uses_ctrl_e_even_while_filtering() {
        let mut state = build_catalog(&[], &[]);
        state.handle_key(key('e', false));

        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Preview
        ));
        assert_eq!(state.query, "e");

        state.handle_key(key('e', true));

        let ProviderPanelState::Config { provider_name, .. } = &state.provider_panel_state else {
            panic!("Ctrl+E should open the provider credential editor");
        };
        let Some(FlatItem::Provider(pi)) = state.flat_items().get(state.cursor).copied() else {
            panic!("the filtered cursor should be on a provider row");
        };
        assert_eq!(*provider_name, state.providers[pi].name);
        assert_eq!(state.query, "e");
    }

    #[test]
    fn provider_reload_uses_ctrl_r() {
        let mut state = build_catalog(&[], &[]);
        state.handle_key(key('r', false));

        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Preview
        ));
        assert_eq!(state.query, "r");

        assert!(matches!(
            state.handle_key(key('r', true)),
            ConfigCommand::ReloadCatalog
        ));
    }

    #[test]
    fn default_model_uses_ctrl_d() {
        let mut state = build_catalog(&[], &[]);
        state.providers[0].configured = true;
        state.providers[0].expanded = true;

        state.handle_key(key('d', false));
        assert_eq!(state.query, "d");

        state.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));

        assert!(matches!(
            state.handle_key(key('d', true)),
            ConfigCommand::SetDefaultModel { .. }
        ));
    }

    #[test]
    fn default_model_ctrl_d_ignores_unconfigured_models() {
        let mut state = build_catalog(&[], &[]);
        assert!(matches!(
            state.handle_key(key('d', true)),
            ConfigCommand::None
        ));
    }

    #[test]
    fn search_textarea_supports_cursor_editing_and_paste() {
        let mut state = build_catalog(&[], &[]);

        state.handle_key(key('b', false));
        state.handle_key(key('a', false));
        state.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        state.handle_key(key('c', false));
        state.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));

        assert_eq!(state.query, "ba");

        state.insert_paste("model");
        assert_eq!(state.query, "bmodela");
    }

    #[test]
    fn bracketed_paste_targets_focused_credential_field() {
        let mut state = build_catalog(&[], &[]);
        state.handle_key(key('e', true));

        state.insert_paste("secret");
        let ProviderPanelState::Config { api_key, .. } = &state.provider_panel_state else {
            panic!("credential editor should be open");
        };
        assert_eq!(api_key.text(), "secret");
    }

    #[test]
    fn ctrl_e_on_gemini_opens_gemini_oauth_panel_and_supports_flow() {
        let mut state = build_catalog(&[], &[]);
        cursor_on_provider(&mut state, "gemini");
        state.handle_key(key('e', true));
        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Gemini { .. }
        ));

        // Ctrl+G emits StartGeminiAuthUrl with default google_one.
        let cmd = state.handle_key(key('g', true));
        assert!(matches!(
            cmd,
            ConfigCommand::StartGeminiAuthUrl {
                ref oauth_type,
                project_id: None
            } if oauth_type == "google_one"
        ));

        // Attach session, paste callback URL, and press Enter → ExchangeGeminiCode.
        state.attach_gemini_oauth_session("sess-1".into(), "st-1".into());
        state.insert_paste("https://codeassist.google.com/authcode?code=abc&state=st-1");
        let cmd = state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            cmd,
            ConfigCommand::ExchangeGeminiCode {
                ref session_id,
                ref code,
                ..
            } if session_id == "sess-1" && code.contains("code=abc")
        ));

        // Ctrl+K switches to the plain API key editor.
        state.handle_key(key('k', true));
        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Config { .. }
        ));
    }

    fn blob_json() -> String {
        use agentik_sdk::provider::openai::oauth::TokenBlob;
        TokenBlob {
            access_token: "access-token".into(),
            refresh_token: "refresh-token".into(),
            account_id: "org-123456".into(),
            email: Some("user@example.com".into()),
            plan_type: Some("plus".into()),
            last_refresh: chrono::Utc::now(),
            registration: None,
        }
        .to_json()
        .unwrap()
    }

    /// Move the cursor to the given provider's header row (an unconfigured
    /// provider has no children, so the flat index is the provider index).
    fn cursor_on_provider(state: &mut ModelConfigState, name: &str) {
        let pi = state
            .providers
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("provider {name} in catalog"));
        state.cursor = pi;
    }

    fn cursor_on_model(state: &mut ModelConfigState, provider: &str, model: &str) {
        cursor_on_provider(state, provider);
        state
            .providers
            .iter_mut()
            .find(|p| p.name == provider)
            .expect("provider exists")
            .configured = true;
        state
            .providers
            .iter_mut()
            .find(|p| p.name == provider)
            .expect("provider exists")
            .expanded = true;
        state.cursor = state
            .flat_items()
            .iter()
            .position(|item| match item {
                FlatItem::Model(pi, mi) => {
                    state.providers[*pi].name == provider
                        && state.providers[*pi].models[*mi].model_name == model
                }
                FlatItem::Provider(_) => false,
            })
            .unwrap_or_else(|| panic!("model {provider}:{model} should be visible"));
    }

    fn buffer_text(_area: Rect, buf: &Buffer) -> String {
        buf.content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    }

    #[test]
    fn ctrl_a_adds_custom_model_while_builtin_is_read_only() {
        let mut state = build_catalog(&[], &[]);
        cursor_on_provider(&mut state, "ollama");
        assert!(matches!(
            state.handle_key(key('a', true)),
            ConfigCommand::None,
        ));

        let pi = state
            .providers
            .iter()
            .position(|p| p.name == "ollama")
            .unwrap();
        state.providers[pi].configured = true;
        state.providers[pi].models.push(ModelInfo {
            model_name: "builtin-model".into(),
            custom: false,
            ..Default::default()
        });
        state.handle_key(key('a', true));
        let ModelPanelState::Edit(editor) = &state.model_panel_state else {
            panic!("Ctrl+A on a configured provider should open the add-model editor");
        };
        assert_eq!(editor.provider_name, "ollama");
        assert_eq!(editor.original_model_name, None);

        state.handle_key(key('c', false));
        state.handle_key(key('u', false));
        let ConfigCommand::SaveModel {
            provider_name,
            original_model_name,
            draft,
        } = state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        else {
            panic!("Enter should submit the custom model form");
        };
        assert_eq!(provider_name, "ollama");
        assert_eq!(original_model_name, None);
        assert_eq!(draft.model_name, "cu");
        assert_eq!(draft.context_length, 131_072);
        assert!(matches!(state.model_panel_state, ModelPanelState::Preview));

        let builtin = state
            .providers
            .iter()
            .find(|p| p.configured && !p.models.is_empty())
            .map(|p| (p.name.clone(), p.models[0].model_name.clone()))
            .expect("a configured provider with a built-in model");
        cursor_on_model(&mut state, &builtin.0, &builtin.1);
        assert!(matches!(
            state.handle_key(key('o', true)),
            ConfigCommand::None
        ));
        assert!(matches!(state.model_panel_state, ModelPanelState::Preview));
    }

    #[test]
    fn model_editor_shows_origin_and_inline_validation() {
        let db_model = gateway::model_bootstrap::ModelRow {
            provider_name: "ollama".into(),
            model_name: "local-model".into(),
            context_length: 32_768,
            max_output_tokens: 4_096,
            supports_function_calling: true,
            supports_streaming: true,
            custom: true,
            ..Default::default()
        };
        let mut state = build_catalog(
            &[(
                "ollama".to_string(),
                String::new(),
                "http://localhost:11434".to_string(),
            )],
            &[db_model],
        );
        let pi = state
            .providers
            .iter()
            .position(|p| p.name == "ollama")
            .expect("ollama provider exists");
        state.providers[pi].configured = true;
        state.providers[pi].expanded = true;
        state.providers[pi].models.push(ModelInfo {
            model_name: "builtin-model".into(),
            custom: false,
            ..Default::default()
        });
        state.providers[pi]
            .models
            .sort_by(|a, b| a.model_name.cmp(&b.model_name));
        cursor_on_model(&mut state, "ollama", "local-model");

        let area = Rect::new(0, 0, 80, 40);
        let mut buf = Buffer::empty(area);
        ModelConfigWidget.render_ref(area, &mut buf, &mut state);
        let rendered = buffer_text(area, &buf);
        assert!(rendered.contains("[built-in]"));
        assert!(rendered.contains("[custom]"));

        assert!(matches!(
            state.handle_key(key('o', true)),
            ConfigCommand::None
        ));
        let ModelPanelState::Edit(editor) = &state.model_panel_state else {
            panic!("Ctrl+O on a custom model should open the editor");
        };
        assert_eq!(editor.original_model_name.as_deref(), Some("local-model"));

        ModelConfigWidget.render_ref(area, &mut buf, &mut state);
        let rendered = buffer_text(area, &buf);
        assert!(rendered.contains("Edit Custom Model"));
        assert!(rendered.contains("Context Length"));
        assert!(rendered.contains("[yes]"));

        state.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        state.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));

        state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(state.model_panel_state, ModelPanelState::Edit(_)));
        ModelConfigWidget.render_ref(area, &mut buf, &mut state);
        assert!(buffer_text(area, &buf).contains("Model name is required"));
    }

    #[test]
    fn ctrl_x_delete_requires_double_press_and_skips_builtins() {
        let db_model = gateway::model_bootstrap::ModelRow {
            provider_name: "ollama".into(),
            model_name: "local-model".into(),
            context_length: 32_768,
            max_output_tokens: 4_096,
            custom: true,
            ..Default::default()
        };
        let mut state = build_catalog(
            &[(
                "ollama".to_string(),
                String::new(),
                "http://localhost:11434".to_string(),
            )],
            &[db_model],
        );
        let pi = state
            .providers
            .iter()
            .position(|p| p.name == "ollama")
            .expect("ollama provider exists");
        state.providers[pi].configured = true;
        state.providers[pi].expanded = true;
        state.providers[pi].models.push(ModelInfo {
            model_name: "builtin-model".into(),
            custom: false,
            ..Default::default()
        });
        state.providers[pi]
            .models
            .sort_by(|a, b| a.model_name.cmp(&b.model_name));

        // ── Built-in row: Ctrl+X is a no-op, no confirm state, no command. ──
        cursor_on_model(&mut state, "ollama", "builtin-model");
        assert!(matches!(
            state.handle_key(key('x', true)),
            ConfigCommand::None
        ));
        assert!(matches!(state.model_panel_state, ModelPanelState::Preview));

        // ── Custom row: first Ctrl+X arms DeleteConfirm; second emits. ──
        cursor_on_model(&mut state, "ollama", "local-model");
        assert!(matches!(
            state.handle_key(key('x', true)),
            ConfigCommand::None
        ));
        assert!(matches!(
            &state.model_panel_state,
            ModelPanelState::DeleteConfirm { provider_name: pn, model_name: mn }
            if pn == "ollama" && mn == "local-model"
        ));

        // Render shows the confirm overlay.
        let area = Rect::new(0, 0, 80, 40);
        let mut buf = Buffer::empty(area);
        ModelConfigWidget.render_ref(area, &mut buf, &mut state);
        let rendered = buffer_text(area, &buf);
        assert!(rendered.contains("Delete Custom Model"));
        assert!(rendered.contains("local-model"));

        // Cancel path: any non-Ctrl+X key drops back to Preview, no command.
        assert!(matches!(
            state.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ConfigCommand::None
        ));
        assert!(matches!(state.model_panel_state, ModelPanelState::Preview));

        // Re-arm + confirm path: arm again, then Ctrl+X emits DeleteModel.
        assert!(matches!(
            state.handle_key(key('x', true)),
            ConfigCommand::None
        ));
        let ConfigCommand::DeleteModel {
            provider_name,
            model_name,
        } = state.handle_key(key('x', true))
        else {
            panic!("second Ctrl+X should emit DeleteModel");
        };
        assert_eq!(provider_name, "ollama");
        assert_eq!(model_name, "local-model");
        assert!(matches!(state.model_panel_state, ModelPanelState::Preview));
    }

    #[test]
    fn ctrl_e_on_openai_opens_chatgpt_panel_not_credential_editor() {
        let mut state = build_catalog(&[], &[]);
        cursor_on_provider(&mut state, "openai");

        state.handle_key(key('e', true));

        let ProviderPanelState::Chatgpt { provider_name } = &state.provider_panel_state else {
            panic!("Ctrl+E on openai should open the ChatGPT login panel");
        };
        assert_eq!(provider_name, "openai");
    }

    #[test]
    fn chatgpt_panel_l_emits_login_and_esc_closes() {
        let mut state = build_catalog(&[], &[]);
        cursor_on_provider(&mut state, "openai");
        state.handle_key(key('e', true));

        // L → StartChatgptLogin; the panel returns to Preview.
        let cmd = state.handle_key(key('l', false));
        let ConfigCommand::StartChatgptLogin { provider_name } = cmd else {
            panic!("L in the ChatGPT panel should emit StartChatgptLogin, got {cmd:?}");
        };
        assert_eq!(provider_name, "openai");
        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Preview
        ));

        // R triggers the same; Esc only closes.
        state.handle_key(key('e', true));
        assert!(matches!(
            state.handle_key(key('R', false)),
            ConfigCommand::StartChatgptLogin { .. }
        ));
        state.handle_key(key('e', true));
        assert!(matches!(
            state.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            ConfigCommand::None
        ));
        assert!(matches!(
            state.provider_panel_state,
            ProviderPanelState::Preview
        ));
    }

    #[test]
    fn catalog_marks_openai_logged_in_from_blob_without_echoing_it() {
        let state = build_catalog(&[("openai".to_string(), blob_json(), String::new())], &[]);
        let p = state
            .providers
            .iter()
            .find(|p| p.name == "openai")
            .expect("openai in catalog");
        assert!(p.configured);
        let blob = p.chatgpt.as_ref().expect("login summary parsed from blob");
        assert_eq!(blob.email.as_deref(), Some("user@example.com"));
        assert_eq!(blob.plan_type.as_deref(), Some("plus"));

        // Garbage api_key (not a blob): configured can still be true, but
        // there is no login summary.
        let state = build_catalog(
            &[(
                "openai".to_string(),
                "garbage-key".to_string(),
                String::new(),
            )],
            &[],
        );
        let p = state.providers.iter().find(|p| p.name == "openai").unwrap();
        assert!(p.configured);
        assert!(p.chatgpt.is_none());
    }

    /// Two providers carry a same-named model: selecting one must light up
    /// only that copy, and SelectModel must carry the selected provider
    /// (regression: matching by bare model name used to light both rows).
    #[test]
    fn same_named_model_activates_only_the_selected_provider() {
        let mut state = build_catalog(&[], &[]);
        // bailian/zai presets already share a set of GLM model names; an
        // injected synthetic "shared-model" keeps the test independent of
        // the concrete preset list.
        for name in ["bailian", "zai"] {
            let p = state
                .providers
                .iter_mut()
                .find(|p| p.name == name)
                .unwrap_or_else(|| panic!("provider {name} in catalog"));
            p.configured = true;
            p.expanded = true;
            p.models.insert(
                0,
                ModelInfo {
                    model_name: "shared-model".to_string(),
                    ..Default::default()
                },
            );
        }

        // Move the cursor to zai's shared-model row and select it.
        let cursor = state
            .flat_items()
            .iter()
            .position(
                |it| matches!(it, FlatItem::Model(pi, 0) if state.providers[*pi].name == "zai"),
            )
            .expect("zai's shared-model row visible");
        state.cursor = cursor;
        let ConfigCommand::SelectModel {
            provider_name,
            model_name,
        } = state.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        else {
            panic!("Enter on a model row should emit SelectModel");
        };
        assert_eq!(provider_name, "zai");
        assert_eq!(model_name, "shared-model");
        assert_eq!(state.active_model_spec.as_deref(), Some("zai:shared-model"));

        // Render: exactly one ● in the tree (zzz's copy); aaa's same-named
        // row stays unlit.
        let area = Rect::new(0, 0, 80, 40);
        let mut buf = Buffer::empty(area);
        ModelConfigWidget.render_ref(area, &mut buf, &mut state);
        let tree_right_edge = area.width / 2;
        let active_rows = buf
            .content()
            .iter()
            .enumerate()
            .filter(|(i, c)| c.symbol() == "●" && (*i as u16 % area.width) < tree_right_edge)
            .count();
        assert_eq!(active_rows, 1, "exactly one tree row may show ●");
    }
}

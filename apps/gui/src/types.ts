import type { ReactNode } from "react";

export type LifecycleStatus =
  | "Idle"
  | "Waiting"
  | "Requesting"
  | "Streaming"
  | "ExecutingTool"
  | "Compacting"
  | "Cancelled"
  | "Error";

export type PlanStep = {
  title: string;
  status: "Pending" | "InProgress" | "Completed" | "Cancelled";
};

export type GatewayFrame = {
  seq: number;
  kind: "agent" | "host" | "notice" | "wiki" | "acp" | "lag";
  data: any;
};

export type CompactionView = {
  running: boolean;
  phase: string | null;
  summary: string;
  plan: { head_messages: number; head_tokens: number; tail_messages: number } | null;
  stats: { messages_before: number; messages_after: number; freed_tokens: number; summary_tokens: number; duration_ms: number } | null;
  /** Optional before/after context token counts reported by an external ACP harness. */
  tokens?: { before?: number; after?: number } | null;
  /** Optional elapsed duration in ms when full message stats are unavailable (ACP). */
  durationMs?: number | null;
  /** Non-error skipped detail (e.g. "Nothing to compact"). */
  skipped?: string | null;
  /** True when the user cancelled an in-flight compaction. */
  cancelled?: boolean;
  error: string | null;
};

/** Backend message provenance: bare tags for user/system, or the
 *  authoring agent's path wrapped in the externally-tagged map form. */
export type MessageOrigin = "user" | "system" | { agent: { path: string } };

export type ChatItem = {
  id: number;
  role: "user" | "assistant" | "thinking" | "tool" | "error" | "status" | "system";
  text: string;
  usage?: string;
  compaction?: CompactionView;
  kind?: "thinking" | "tool_call" | "tool_result";
  /** Human-readable title for a `tool_call` row; the text's leading `name:`
   *  still drives tool classification and summaries. */
  label?: string;
  /** Provenance kind of a system-side item — absent for user/assistant turns. */
  origin?: "system" | "agent";
  /** Authoring agent path when origin === "agent". */
  originFrom?: string;
  /** True when reconstructed from persisted session history (timestamps are load-time synthetic). */
  fromHistory?: boolean;
  /** ACP source event seq backing this row, used to fork through the response. */
  sourceSeq?: number;
  /** ACP turn id backing this row. */
  turnId?: string;
  selectionIntent?: "ask" | "rewrite";
  /** True when this assistant response is the finished last reply of its turn and can be forked. */
  forkable?: boolean;
  /** Present on the divider row where the chat switched from one harness to
   *  another. `icon` is the harness's brand glyph, rendered by its owner. */
  harnessSwitch?: {
    from: { name: string; icon?: ReactNode };
    to: { name: string; icon?: ReactNode };
  };
  /** Present on the divider row a forked chat inherits from its source. */
  forkedFrom?: {
    sessionId: string;
    sourceName?: string | null;
    sourceForked?: boolean;
    sourceMissing?: boolean;
  };
  historyImagePaths?: Record<string, string>;
  time: number;
};

export type QueuedMessage = {
  id: number | string;
  text: string;
  status: "sending" | "queued";
};

export type AgentInfo = {
  path: string;
  agent_id: string | null;
  status: string;
  model?: string | null;
  context_length?: number | null;
};

/** `GET /agents/{name}/model`: the model serving requests plus, for an
 *  agent on a strategy group, the group and why its member changed. */
export type AgentModelInfo = {
  model: string;
  context_length: number;
  reasoning_effort?: string | null;
  group?: string | null;
  switch_reason?: string | null;
};

export type ContextInfo = {
  id: string;
  title?: string | null;
  created_at: number;
  last_active: number;
  telemetry?: {
    input_tokens?: number;
    output_tokens?: number;
    total_tokens?: number;
    total_tool_use?: number;
    time_consume_ms?: number;
  };
};

export type BackendMessage = {
  id: string;
  role: "user" | "assistant";
  origin?: MessageOrigin;
  content?: Array<{
    type?: string;
    text?: string;
    thinking?: string;
    name?: string;
    is_error?: boolean;
    content?: string | null;
  }>;
};

export type StoredAgent = {
  id: string;
  name: string;
  config_json: {
    preferred_model?: string;
    runtime?: AgentRuntimeOverrides;
  };
  created_at: number;
  last_active: number;
};

export type ModelRow = {
  model_name: string;
  provider_name: string;
  context_length: number;
  max_output_tokens: number;
  vision_ability: boolean;
  supports_function_calling: boolean;
  supports_streaming: boolean;
  supports_thinking: boolean;
  thinking_enabled: boolean;
  input_token_price: number;
  output_token_price: number;
  custom: boolean;
};

/** One model in a strategy group. */
export type ModelGroupMember = {
  /** Zero-based; the failover order. */
  position: number;
  provider_name: string;
  model_name: string;
  /** Relative weight for the `weighted` strategy. */
  weight: number;
  /** False once a catalogue refresh or deletion removed the model; the
   *  runtime skips such members. */
  resolvable: boolean;
  reason?: string;
};

/** A named set of models routed as one selection (`group:<id>`). */
export type ModelGroup = {
  id: string;
  name: string;
  strategy: "failover" | "weighted";
  members: ModelGroupMember[];
  created_at: number;
  updated_at: number;
};

export type OpenaiTokenState = {
  present: boolean;
  expired: boolean;
};

export type GeminiTokenState = {
  present: boolean;
  expired: boolean;
  oauth_type?: string | null;
  project_id?: string | null;
  tier_id?: string | null;
  email?: string | null;
};

export type GeminiOAuthCapabilities = {
  ai_studio_oauth_enabled: boolean;
  required_redirect_uris: string[];
};

export type GeminiAuthUrlResponse = {
  auth_url: string;
  session_id: string;
  state: string;
  redirect_uri: string;
  oauth_type: string;
};

export type CustomModelDraft = {
  provider_name: string;
  original_model_name: string | null;
  model_name: string;
  context_length: string;
  max_output_tokens: string;
  vision_ability: boolean;
  supports_function_calling: boolean;
  supports_streaming: boolean;
  supports_thinking: boolean;
  thinking_enabled: boolean;
  input_token_price: string;
  output_token_price: string;
};

export type ProviderRow = {
  id: number;
  name: string;
  provider_type: string;
  base_url: string;
  api_key: string;
  auth_method: string;
};

export type StateSnapshot = {
  last_seq: number;
  active_model_spec: string | null;
  agents: AgentInfo[];
  contexts: Record<string, ContextInfo>;
  display_settings: {
    collapse_thinking: boolean;
    collapse_tool_calls: boolean;
    collapse_tool_results: boolean;
    hide_tool_results?: boolean;
  };
  model_catalog: {
    providers: ProviderRow[];
    models: ModelRow[];
    active_model: string | null;
    openai_token?: OpenaiTokenState | null;
    gemini_token?: GeminiTokenState | null;
    groups?: ModelGroup[];
  };
};

export type EmbeddingConfig = {
  enabled: boolean;
  base_url: string;
  model: string;
  batch_size: number;
  timeout_secs: number;
};

export type BibArticle = {
  id: string;
  citekey?: string;
  title: string;
  authors?: Array<{ fore_name?: string | null; last_name?: string | null; name?: string | null }>;
  abstract_text?: string | null;
  year?: number | null;
  journal?: string | null;
  volume?: string | null;
  issue?: string | null;
  pages?: string | null;
  language?: string | null;
  issn?: string | null;
  essn?: string | null;
  identifiers?: Array<{ kind: string; value: string }>;
  keywords?: string[];
  pub_types?: string[];
  extra_fields?: Record<string, string>;
  source?: string;
};

export type BibCollection = {
  parent_id?: string | null;
  collection_id?: number;
  library_id?: number;
  key?: string;
  deleted?: boolean;
  direct_article_count?: number;
  child_count?: number;
  id: string;
  name: string;
  description?: string | null;
  article_ids: string[];
  tags?: string[];
  status?: string;
};

export type BibAttachment = { key: string; link_mode: number; file_format?: string | null; content_type?: string | null; path?: string | null; title?: string | null; source_url?: string | null; vfs_path?: string | null; original_filename?: string | null; file_size?: number | null; storage_hash?: string | null };

export type BibFullText = {
  attachment_key?: string | null;
  file_format?: string | null;
  file_size?: number | null;
  source?: string | null;
  text_content?: string | null;
  file_path?: string;
  extracted_by?: string | null;
  extract_status?: string | null;
};

export type BibAnnotation = {
  id: string;
  comment?: string;
  tags?: string[];
  kind?: string;
  content: string;
  page?: number | null;
  color?: string | null;
  rects?: Array<{ left: number; top: number; width: number; height: number }> | null;
};

export type BibRequest = {
  article_id: string;
  collection_id: string;
  position: number;
  role: string;
  fetch_status: string;
  added_by: string;
  note?: string | null;
};

export type BibDetail = {
  revision?: string;
  article: BibArticle;
  attachments?: BibAttachment[];
  fulltext: BibFullText | null;
  annotations: BibAnnotation[];
  fulltext_pagination?: {
    offset: number;
    limit: number;
    total_chars: number;
    truncated: boolean;
    next_offset?: number | null;
  };
};

export type AgentRuntimeOverrides = {
  use_memory?: boolean | null;
  generate_memory?: boolean | null;
  reasoning_effort?:
    | "none"
    | "minimal"
    | "low"
    | "medium"
    | "high"
    | "xhigh"
    | "max"
    | "ultra"
    | null;
};

export type AgentRuntimeConfigView = {
  runtime: AgentRuntimeOverrides;
  effective: {
    use_memory: boolean;
    generate_memory: boolean;
    reasoning_effort?: string | null;
  };
};


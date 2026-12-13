export type PermissionMode = "ask" | "auto_allow_workspace" | "auto_allow_all";

export type PresetCategory = "flagship" | "coding" | "ecosystem";

export type PresetAvailability = "native" | "fallback" | "unavailable";

export type SessionStatus =
  | "stopped"
  | "starting"
  | "idle"
  | "running"
  | "waiting_permission"
  | "error";

export type HarnessConfig = {
  id: string;
  name: string;
  preset?: string | null;
  command: string;
  args: string[];
  env: Record<string, string>;
  env_remove: string[];
  default_cwd?: string | null;
  auth_method?: string | null;
  permission_mode: PermissionMode;
  attach_mcp: boolean;
  enabled: boolean;
  created_at: number;
  updated_at: number;
};

export type HarnessInput = {
  name: string;
  preset?: string | null;
  command: string;
  args: string[];
  env: Record<string, string>;
  env_remove: string[];
  default_cwd?: string | null;
  auth_method?: string | null;
  permission_mode: PermissionMode;
  attach_mcp: boolean;
  enabled: boolean;
};

export type HarnessPreset = {
  id: string;
  name: string;
  description: string;
  category: PresetCategory;
  command: string;
  args: string[];
  fallback_command?: string | null;
  fallback_args: string[];
  env: Record<string, string>;
  env_remove: string[];
  detected: boolean;
  availability: PresetAvailability;
  host_cli_detected: boolean;
  resolved_path?: string | null;
  install_hint?: string | null;
  supports_wire_permission_modes: boolean;
};

export type RegistryAgentEntry = {
  id: string;
  name: string;
  version: string;
  description: string;
  repository?: string | null;
  distribution: string;
  command?: string | null;
  args: string[];
  env: Record<string, string>;
  runnable: boolean;
  archive_url?: string | null;
};

export type DiscoverHarnessesResult = {
  added: HarnessConfig[];
  skipped_existing: string[];
  scanned: number;
};

export type AgentInfo = {
  name: string;
  title?: string | null;
  version?: string | null;
};

export type AgentCapabilitiesView = {
  load_session: boolean;
  resume_session: boolean;
  close_session: boolean;
  fork_session: boolean;
  additional_directories: boolean;
  prompt_image: boolean;
  prompt_embedded_context: boolean;
  mcp_http: boolean;
  mcp_sse: boolean;
  raw?: unknown;
};

export type AuthMethodView = {
  id: string;
  name: string;
  description?: string | null;
};

export type ProbeResult = {
  ok: boolean;
  latency_ms: number;
  protocol_version?: number | null;
  agent_info?: AgentInfo | null;
  capabilities?: AgentCapabilitiesView | null;
  auth_methods: AuthMethodView[];
  stderr: string[];
  error?: string | null;
};

export type ConfigOptionChoice = {
  value: string;
  name: string;
  description?: string | null;
  group?: string | null;
};

export type ConfigOption = {
  id: string;
  name: string;
  description?: string | null;
  category?: string | null;
  current_value: string;
  options: ConfigOptionChoice[];
};

export type SessionModeInfo = {
  id: string;
  name: string;
  description?: string | null;
};

export type SessionModesState = {
  current_mode_id: string;
  available_modes: SessionModeInfo[];
};

export type SessionModelInfo = {
  model_id: string;
  name: string;
  description?: string | null;
};

export type SessionModelsState = {
  current_model_id: string;
  available_models: SessionModelInfo[];
};

export type AvailableCommand = {
  name: string;
  description?: string | null;
  input_hint?: string | null;
};

export type PlanEntry = {
  content: string;
  priority?: string | null;
  status: string;
};

export type ToolCallLocation = {
  path: string;
  line?: number | null;
};

export type PermissionOption = {
  option_id: string;
  name: string;
  kind: string;
};

export type PendingPermission = {
  request_id: string;
  session_id: string;
  tool_call_id?: string | null;
  title: string;
  kind?: string | null;
  locations: ToolCallLocation[];
  raw_input?: unknown;
  options: PermissionOption[];
  created_at: number;
};

export type PermissionDecision =
  | { outcome: "selected"; option_id: string }
  | { outcome: "cancelled" };

export type UsageInfo = {
  used?: number | null;
  size?: number | null;
  cost_amount?: number | null;
  cost_currency?: string | null;
  raw?: unknown;
};

export type SessionSummary = {
  id: string;
  harness_id: string;
  harness_name: string;
  title: string;
  cwd: string;
  additional_dirs: string[];
  external_session_id?: string | null;
  permission_mode: PermissionMode;
  attach_mcp: boolean;
  mcp_attached: boolean;
  status: SessionStatus;
  live: boolean;
  pending_permissions_count: number;
  last_error?: string | null;
  created_at: number;
  updated_at: number;
};

export type StoredSessionEvent = {
  seq: number;
  session_id: string;
  turn_id?: string | null;
  kind: string;
  payload: any;
  created_at: number;
};

export type SessionDetail = SessionSummary & {
  agent_info?: AgentInfo | null;
  capabilities?: AgentCapabilitiesView | null;
  config_options: ConfigOption[];
  modes?: SessionModesState | null;
  models?: SessionModelsState | null;
  available_commands: AvailableCommand[];
  plan: PlanEntry[];
  usage?: UsageInfo | null;
  pending_permissions: PendingPermission[];
  stderr: string[];
  events: StoredSessionEvent[];
};

export type CreateSessionRequest = {
  harness_id: string;
  title?: string;
  cwd?: string;
  additional_dirs?: string[];
  permission_mode?: PermissionMode;
  attach_mcp?: boolean;
};

export type UpdateSessionRequest = {
  title?: string;
  permission_mode?: PermissionMode;
  attach_mcp?: boolean;
};

export type AcpGatewayEvent =
  | { kind: "harnesses_changed" }
  | { kind: "session_created"; session: SessionSummary }
  | { kind: "session_updated"; session: SessionSummary }
  | { kind: "session_deleted"; session_id: string }
  | { kind: "session_event"; session_id: string; event: StoredSessionEvent }
  | { kind: "message_chunk"; session_id: string; turn_id: string; text: string }
  | { kind: "thought_chunk"; session_id: string; turn_id: string; text: string }
  | { kind: "tool_call"; session_id: string; turn_id: string; tool_call: any }
  | { kind: "plan_updated"; session_id: string; entries: PlanEntry[] }
  | { kind: "config_options_updated"; session_id: string; config_options: ConfigOption[] }
  | { kind: "mode_updated"; session_id: string; current_mode_id: string; modes?: SessionModesState | null }
  | { kind: "models_updated"; session_id: string; models: SessionModelsState }
  | { kind: "commands_updated"; session_id: string; commands: AvailableCommand[] }
  | { kind: "usage_updated"; session_id: string; usage: UsageInfo }
  | { kind: "permission_requested"; session_id: string; permission: PendingPermission }
  | { kind: "permission_resolved"; session_id: string; request_id: string; decision: PermissionDecision; auto_approved: boolean }
  | { kind: "stderr_line"; session_id: string; line: string }
  | { kind: "turn_finished"; session_id: string; turn_id: string; stop_reason: string; error?: string | null };

import { gatewayRequest } from "@/gateway";
import type {
  AcpPromptAttachment,
  AcpPromptReceipt,
  AcpSelectionPrompt,
  AcpSystemSkill,
  AcpSystemSkillPreview,
  AcpSystemSkillRequest,
  AcpSystemSkillState,
  AdapterReleaseCheck,
  AdapterVersionState,
  AvailableCommand,
  ConfigOption,
  CreateSessionRequest,
  DiscoveredMcpServer,
  DiscoverHarnessesResult,
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  InstallSkillScope,
  ManagedSkillInstall,
  McpAccessMode,
  McpHostList,
  McpProbeReport,
  McpServerDetails,
  McpServerInput,
  McpServerView,
  McpSignInProgress,
  McpWorkspaces,
  PermissionDecision,
  ProbeResult,
  NativeCliOffer,
  PackageRunner,
  RunnerOffer,
  RunnerStatus,
  RegistryAgentEntry,
  RuntimeMcpConfig,
  SessionDetail,
  SessionMcpView,
  SessionModelsState,
  SessionModesState,
  SessionSummary,
  SkillDiscoveryResult,
  SkillInstallOutcome,
  SkillInstallSource,
  SkillProviderView,
  ForkSessionRequest,
  UpdateSessionRequest,
  AccountUsageState,
  SaveUsageCredentialFields,
  UpdateUsagePreferencesRequest,
  UsageProviderId,
} from "./acp-types";

export function fetchAcpRunners(): Promise<RunnerStatus[]> {
  return gatewayRequest("GET", "/acp/runners");
}

export function checkAcpRunner(runner: PackageRunner): Promise<RunnerOffer> {
  return gatewayRequest("POST", `/acp/runners/${runner}/check`);
}

export function installAcpRunner(runner: PackageRunner, revision: number, version: string): Promise<RunnerStatus> {
  return gatewayRequest("POST", `/acp/runners/${runner}/install`, { revision, version });
}

export function restoreAcpRunner(runner: PackageRunner, revision: number): Promise<RunnerStatus> {
  return gatewayRequest("POST", `/acp/runners/${runner}/restore`, { revision });
}

export function checkAcpNativeCli(id: string, harnessId?: string): Promise<NativeCliOffer> {
  return gatewayRequest("POST", `/acp/native/${encodeURIComponent(id)}/check`, {
    harness_id: harnessId,
  });
}

export function deployAcpNativeCli(
  id: string,
  offer: NativeCliOffer,
  harness?: HarnessConfig,
): Promise<HarnessConfig> {
  return gatewayRequest("POST", `/acp/native/${encodeURIComponent(id)}/deploy`, {
    version: offer.version,
    digest: offer.digest,
    harness_id: harness?.id,
    revision: harness?.launch_revision,
  });
}

export function fetchAcpPresets(): Promise<HarnessPreset[]> {
  return gatewayRequest("GET", "/acp/presets");
}

export function fetchAcpRegistry(refresh = false): Promise<RegistryAgentEntry[]> {
  return gatewayRequest("GET", refresh ? "/acp/registry?refresh=true" : "/acp/registry");
}

export function deployAcpRegistryHarness(
  entry: RegistryAgentEntry,
  existing?: HarnessConfig,
): Promise<HarnessConfig> {
  return gatewayRequest("POST", `/acp/registry/${encodeURIComponent(entry.id)}/deploy`, {
    version: entry.version,
    harness_id: existing?.id,
    revision: existing?.launch_revision,
  });
}

export function fetchAcpHarnesses(): Promise<HarnessConfig[]> {
  return gatewayRequest("GET", "/acp/harnesses");
}

export function discoverAcpHarnesses(): Promise<DiscoverHarnessesResult> {
  return gatewayRequest("POST", "/acp/harnesses/discover");
}

export function createAcpHarness(input: HarnessInput): Promise<HarnessConfig> {
  return gatewayRequest("POST", "/acp/harnesses", input);
}

export function updateAcpHarness(
  id: string,
  input: HarnessInput,
  revision?: number,
): Promise<HarnessConfig> {
  const query = revision === undefined ? "" : `?revision=${revision}`;
  return gatewayRequest("PUT", `/acp/harnesses/${encodeURIComponent(id)}${query}`, input);
}

function adapterVersionPath(id: string): string {
  return `/acp/harnesses/${encodeURIComponent(id)}/version`;
}

export function fetchAcpAdapterVersion(id: string): Promise<AdapterVersionState> {
  return gatewayRequest("GET", adapterVersionPath(id));
}

export function checkAcpAdapterVersion(id: string): Promise<AdapterReleaseCheck> {
  return gatewayRequest("POST", `${adapterVersionPath(id)}/check`);
}

export function applyAcpAdapterVersion(
  id: string,
  revision: number,
  version: string,
  deploy = false,
): Promise<AdapterVersionState> {
  return gatewayRequest("PUT", adapterVersionPath(id), { revision, version, deploy });
}

export function restoreAcpAdapterVersion(
  id: string,
  revision: number,
): Promise<AdapterVersionState> {
  return gatewayRequest("POST", `${adapterVersionPath(id)}/restore`, { revision });
}

export function restoreAcpBinaryDeployment(id: string, revision: number): Promise<HarnessConfig> {
  return gatewayRequest("POST", `/acp/harnesses/${encodeURIComponent(id)}/deployment/restore`, { revision });
}

export function deleteAcpHarness(id: string): Promise<void> {
  return gatewayRequest("DELETE", `/acp/harnesses/${encodeURIComponent(id)}`);
}

export function probeAcpHarness(id: string): Promise<ProbeResult> {
  return gatewayRequest("POST", `/acp/harnesses/${encodeURIComponent(id)}/probe`);
}

export function probeAcpDraft(input: HarnessInput): Promise<ProbeResult> {
  return gatewayRequest("POST", "/acp/probe", input);
}

export function fetchAcpSessions(): Promise<SessionSummary[]> {
  return gatewayRequest("GET", "/acp/sessions");
}

export function createAcpSession(req: CreateSessionRequest): Promise<SessionDetail> {
  return gatewayRequest("POST", "/acp/sessions", req);
}

export function fetchAcpSession(id: string): Promise<SessionDetail> {
  return gatewayRequest("GET", `/acp/sessions/${encodeURIComponent(id)}`);
}

export function updateAcpSession(id: string, req: UpdateSessionRequest): Promise<SessionSummary> {
  return gatewayRequest("PATCH", `/acp/sessions/${encodeURIComponent(id)}`, req);
}

export function renameAcpSession(id: string, title: string): Promise<SessionSummary> {
  return updateAcpSession(id, { title });
}

export function deleteAcpSession(id: string): Promise<void> {
  return gatewayRequest("DELETE", `/acp/sessions/${encodeURIComponent(id)}`);
}

export function startAcpSession(id: string): Promise<SessionDetail> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/start`);
}

export function forkAcpSession(
  id: string,
  req: ForkSessionRequest = {},
): Promise<SessionDetail> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/fork`, req);
}

/** Switch a chat to another harness. The transcript stays; the incoming
 *  harness gets the earlier conversation as context on the next prompt. */
export function handoffAcpSession(
  id: string,
  harnessId: string,
  /** Hand off through a finished response into a new chat, instead of
   *  moving the whole chat. */
  through?: { through_seq?: number; through_turn_id?: string },
): Promise<SessionDetail> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/handoff`, {
    harness_id: harnessId,
    ...through,
  });
}

export function sendAcpPrompt(
  id: string,
  text: string,
  attachments: AcpPromptAttachment[] = [],
  selection?: AcpSelectionPrompt,
): Promise<AcpPromptReceipt> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/prompt`, { text, attachments, selection });
}

export function cancelAcpTurn(id: string): Promise<void> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/cancel`);
}

export function cancelAcpSelectionTurn(id: string, turnId: string): Promise<void> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/turns/${encodeURIComponent(turnId)}/cancel`);
}

export function createAcpSelectionSession(request: Pick<CreateSessionRequest, "workspace_id" | "harness_id" | "title"> & { selection_read_tools?: boolean }): Promise<SessionDetail> {
  return gatewayRequest("POST", "/acp/sessions/selection", request);
}

export function stopAcpSession(id: string): Promise<SessionSummary> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/stop`);
}

export function respondAcpPermission(
  sessionId: string,
  requestId: string,
  decision: PermissionDecision,
): Promise<void> {
  return gatewayRequest(
    "POST",
    `/acp/sessions/${encodeURIComponent(sessionId)}/permissions/${encodeURIComponent(requestId)}`,
    decision,
  );
}

export function setAcpConfigOption(
  sessionId: string,
  configId: string,
  value: string,
): Promise<ConfigOption[]> {
  return gatewayRequest("PUT", `/acp/sessions/${encodeURIComponent(sessionId)}/config`, {
    config_id: configId,
    value,
  });
}

export function setAcpMode(sessionId: string, modeId: string): Promise<SessionModesState> {
  return gatewayRequest("PUT", `/acp/sessions/${encodeURIComponent(sessionId)}/mode`, {
    mode_id: modeId,
  });
}

export function setAcpModel(sessionId: string, modelId: string): Promise<SessionModelsState> {
  return gatewayRequest("PUT", `/acp/sessions/${encodeURIComponent(sessionId)}/model`, {
    model_id: modelId,
  });
}

// ---------------------------------------------------------------------------
// Session MCP, Restart & Commands
// ---------------------------------------------------------------------------

export function fetchAcpSessionMcp(sessionId: string): Promise<SessionMcpView> {
  return gatewayRequest("GET", `/acp/sessions/${encodeURIComponent(sessionId)}/mcp`);
}

export function restartAcpSession(sessionId: string): Promise<SessionDetail> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(sessionId)}/restart`);
}

export function fetchAcpSessionCommands(
  sessionId: string,
  probe = false,
): Promise<AvailableCommand[]> {
  const qs = probe ? "?probe=true" : "";
  return gatewayRequest("GET", `/acp/sessions/${encodeURIComponent(sessionId)}/commands${qs}`);
}

// ---------------------------------------------------------------------------
// Host MCP Registry
// ---------------------------------------------------------------------------

export function fetchAcpMcpServers(): Promise<McpHostList> {
  return gatewayRequest("GET", "/acp/mcp/servers");
}

export async function fetchRuntimeMcpConfig(): Promise<RuntimeMcpConfig> {
  const section = (await gatewayRequest("GET", "/config/runtime.mcp")) as {
    values: Record<string, unknown>;
  };
  const rawMode = section.values.access_mode;
  const access_mode: McpAccessMode =
    rawMode === "curate" || rawMode === "full" ? rawMode : "read_only";
  return {
    access_mode,
    enable_wiki_write: Boolean(section.values.enable_wiki_write ?? true),
    enable_bib_write: Boolean(section.values.enable_bib_write ?? true),
    max_body_mb: Number(section.values.max_body_mb ?? 64),
  };
}

export async function updateRuntimeMcpConfig(
  patch: Partial<RuntimeMcpConfig>,
): Promise<RuntimeMcpConfig> {
  await gatewayRequest("PUT", "/config/runtime.mcp", patch);
  return fetchRuntimeMcpConfig();
}

export function addAcpMcpServers(req: {
  servers: McpServerInput[];
  name_given?: boolean;
  workspaces?: McpWorkspaces;
  agents_off?: string[];
}): Promise<McpServerView[]> {
  return gatewayRequest("POST", "/acp/mcp/servers", req);
}

export function importAcpMcpPaste(text: string, name?: string): Promise<McpServerView[]> {
  return gatewayRequest("POST", "/acp/mcp/servers/import-paste", {
    text,
    ...(name ? { name } : {}),
  });
}

export function fetchDiscoveredAcpMcpServers(): Promise<DiscoveredMcpServer[]> {
  return gatewayRequest("GET", "/acp/mcp/servers/discovered");
}

export function importDiscoveredAcpMcpServer(key: string): Promise<McpServerView> {
  return gatewayRequest("POST", "/acp/mcp/servers/import-discovered", { key });
}

export function fetchAcpMcpServerDetails(id: string): Promise<McpServerDetails> {
  return gatewayRequest("GET", `/acp/mcp/servers/${encodeURIComponent(id)}`);
}

export function updateAcpMcpServer(
  id: string,
  version: string,
  input: McpServerInput,
): Promise<McpServerView> {
  return gatewayRequest("PUT", `/acp/mcp/servers/${encodeURIComponent(id)}`, {
    version,
    input,
  });
}

export function deleteAcpMcpServer(id: string): Promise<void> {
  return gatewayRequest("DELETE", `/acp/mcp/servers/${encodeURIComponent(id)}`);
}

export function setAcpMcpEnabled(id: string, enabled: boolean): Promise<McpServerView> {
  return gatewayRequest("PUT", `/acp/mcp/servers/${encodeURIComponent(id)}/enabled`, { enabled });
}

export function setAcpMcpSharedProcess(id: string, enabled: boolean): Promise<McpServerView> {
  return gatewayRequest("PUT", `/acp/mcp/servers/${encodeURIComponent(id)}/shared-process`, {
    enabled,
  });
}

export function setAcpMcpAgentEnabled(
  id: string,
  agent: string,
  enabled: boolean,
): Promise<McpServerView> {
  return gatewayRequest(
    "PUT",
    `/acp/mcp/servers/${encodeURIComponent(id)}/agents/${encodeURIComponent(agent)}`,
    { enabled },
  );
}

export function setAcpMcpWorkspaces(
  id: string,
  workspaces: McpWorkspaces,
  base?: McpWorkspaces,
): Promise<McpServerView> {
  return gatewayRequest("PUT", `/acp/mcp/servers/${encodeURIComponent(id)}/workspaces`, {
    workspaces,
    ...(base ? { base } : {}),
  });
}

export function probeAcpMcpServer(id: string): Promise<McpProbeReport> {
  return gatewayRequest("POST", `/acp/mcp/servers/${encodeURIComponent(id)}/probe`);
}

export function startAcpMcpSignIn(id: string): Promise<McpSignInProgress> {
  return gatewayRequest("POST", `/acp/mcp/servers/${encodeURIComponent(id)}/sign-in`, {});
}

export function fetchAcpMcpSignInProgress(id: string): Promise<McpSignInProgress> {
  return gatewayRequest("GET", `/acp/mcp/servers/${encodeURIComponent(id)}/sign-in`);
}

export function completeAcpMcpSignInCallback(
  id: string,
  pasted: string,
): Promise<McpServerView> {
  return gatewayRequest("POST", `/acp/mcp/servers/${encodeURIComponent(id)}/sign-in/callback`, {
    pasted,
  });
}

export function signOutAcpMcpServer(id: string): Promise<McpServerView> {
  return gatewayRequest("POST", `/acp/mcp/servers/${encodeURIComponent(id)}/sign-out`);
}

export function setAcpMcpFileSyncConsent(
  agent: string,
  enabled: boolean,
): Promise<Record<string, boolean>> {
  return gatewayRequest("PUT", `/acp/mcp/file-sync/${encodeURIComponent(agent)}`, { enabled });
}

// ---------------------------------------------------------------------------
// Skills Discovery & Transactional Install
// ---------------------------------------------------------------------------

export function fetchAcpSkills(opts?: {
  cwd?: string;
  preset?: string;
  refresh?: boolean;
}): Promise<SkillDiscoveryResult> {
  const params = new URLSearchParams();
  if (opts?.cwd) params.set("cwd", opts.cwd);
  if (opts?.preset) params.set("preset", opts.preset);
  if (opts?.refresh) params.set("refresh", "true");
  const qs = params.toString();
  return gatewayRequest("GET", qs ? `/acp/skills?${qs}` : "/acp/skills");
}

export function fetchAcpSkillProviders(): Promise<SkillProviderView[]> {
  return gatewayRequest("GET", "/acp/skills/providers");
}

export function fetchInstalledAcpSkills(): Promise<ManagedSkillInstall[]> {
  return gatewayRequest("GET", "/acp/skills/installed");
}

export function fetchAcpSystemSkills(signal?: AbortSignal): Promise<AcpSystemSkill[]> {
  return gatewayRequest("GET", "/acp/skills/system", undefined, { signal });
}

export function fetchAcpWorkspaceSystemSkills(
  workspaceId: string,
  signal?: AbortSignal,
): Promise<AcpSystemSkillState[]> {
  return gatewayRequest(
    "GET",
    `/acp/workspaces/${encodeURIComponent(workspaceId)}/system-skills`,
    undefined,
    { signal },
  );
}

export function previewAcpSystemSkill(
  workspaceId: string,
  request: AcpSystemSkillRequest,
): Promise<AcpSystemSkillPreview> {
  return gatewayRequest("POST", "/acp/skills/system/preview", {
    ...request,
    workspace_id: workspaceId,
  });
}

export function applyAcpSystemSkill(
  workspaceId: string,
  request: AcpSystemSkillRequest & { revision: string | null },
): Promise<AcpSystemSkillState> {
  return gatewayRequest(
    "PUT",
    `/acp/workspaces/${encodeURIComponent(workspaceId)}/system-skills`,
    request,
  );
}

export function installAcpSkill(req: {
  source: SkillInstallSource;
  scope: InstallSkillScope;
  providers: string[];
  copies?: boolean;
  conflict_resolution?: "replace_unmodified" | "replace_and_discard_local" | "cancel";
}): Promise<SkillInstallOutcome> {
  return gatewayRequest("POST", "/acp/skills/install", req);
}

export function uninstallAcpSkill(req: {
  name: string;
  scope: InstallSkillScope;
  conflict_resolution?: "replace_unmodified" | "replace_and_discard_local" | "cancel";
}): Promise<{ removed_paths: string[] }> {
  return gatewayRequest("POST", "/acp/skills/uninstall", req);
}

// ---------------------------------------------------------------------------
// External Harness Account Usage
// ---------------------------------------------------------------------------

export function fetchAcpAccountUsage(): Promise<AccountUsageState> {
  return gatewayRequest("GET", "/acp/usage");
}

/** Re-read one provider's quota (every enabled one when `provider` is unset). */
export function refreshAcpAccountUsage(provider?: UsageProviderId): Promise<AccountUsageState> {
  return gatewayRequest("POST", "/acp/usage/refresh", provider ? { provider, force: true } : {});
}

export function updateAcpUsagePreferences(
  patch: UpdateUsagePreferencesRequest,
): Promise<AccountUsageState> {
  return gatewayRequest("PUT", "/acp/usage/preferences", patch);
}

/** Save optional credential fields; they are sealed in the vault on the host. */
export function saveAcpUsageCredential(
  provider: UsageProviderId,
  fields: SaveUsageCredentialFields,
): Promise<AccountUsageState> {
  return gatewayRequest("PUT", `/acp/usage/credentials/${encodeURIComponent(provider)}`, {
    fields,
  });
}

export function clearAcpUsageCredential(provider: UsageProviderId): Promise<AccountUsageState> {
  return gatewayRequest("DELETE", `/acp/usage/credentials/${encodeURIComponent(provider)}`);
}

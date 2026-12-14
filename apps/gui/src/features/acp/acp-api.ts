import { gatewayRequest } from "@/gateway";
import type {
  ConfigOption,
  CreateSessionRequest,
  DiscoverHarnessesResult,
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  PermissionDecision,
  ProbeResult,
  RegistryAgentEntry,
  SessionDetail,
  SessionModelsState,
  SessionModesState,
  SessionSummary,
  UpdateSessionRequest,
} from "./acp-types";

export function fetchAcpPresets(): Promise<HarnessPreset[]> {
  return gatewayRequest("GET", "/acp/presets");
}

export function fetchAcpRegistry(refresh = false): Promise<RegistryAgentEntry[]> {
  return gatewayRequest("GET", refresh ? "/acp/registry?refresh=true" : "/acp/registry");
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

export function updateAcpHarness(id: string, input: HarnessInput): Promise<HarnessConfig> {
  return gatewayRequest("PUT", `/acp/harnesses/${encodeURIComponent(id)}`, input);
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

export function deleteAcpSession(id: string): Promise<void> {
  return gatewayRequest("DELETE", `/acp/sessions/${encodeURIComponent(id)}`);
}

export function sendAcpPrompt(id: string, text: string): Promise<{ turn_id: string }> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/prompt`, { text });
}

export function cancelAcpTurn(id: string): Promise<void> {
  return gatewayRequest("POST", `/acp/sessions/${encodeURIComponent(id)}/cancel`);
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

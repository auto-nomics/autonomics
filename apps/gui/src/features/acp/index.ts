import i18next from "i18next";
import zhAcp from "@/i18n/locales/zh/acp.json";
import enAcp from "@/i18n/locales/en/acp.json";

if (!i18next.hasResourceBundle("zh", "acp")) {
  i18next.addResourceBundle("zh", "acp", zhAcp);
}
if (!i18next.hasResourceBundle("en", "acp")) {
  i18next.addResourceBundle("en", "acp", enAcp);
}

export { AcpAgentIcon, resolveHarnessIconProps } from "./acp-agent-icon";
export { AcpSidebar, NewAcpSessionDialog } from "./acp-sidebar";
export { AcpHarnessesView } from "./acp-harnesses-view";
export { AcpMcpPanel } from "./acp-mcp-panel";
export { AcpSkillsPanel } from "./acp-skills-panel";
export { AcpSessionBody, AcpSessionTabIcon, AcpSessionView } from "./acp-session-view";
export { AcpSettingsSidebar } from "./acp-settings-sidebar";
export { acpAgentStatus } from "./acp-transcript";
export { AcpUsageSettings } from "./acp-usage-settings";
export { AcpUsageStatusSegment } from "./acp-usage-status-segment";
export {
  cancelAcpSelectionTurn,
  createAcpSelectionSession,
  createAcpSession,
  deleteAcpSession,
  fetchAcpWorkspaceSystemSkills,
} from "./acp-api";
export { AcpPermissionGate } from "./acp-permission-gate";
export { AcpWorkspacePanel } from "./acp-workspace-panel";
export {
  ensureAcpWorkspacesLoaded,
  refreshAcpWorkspaces,
  useAcpWorkspaces,
} from "./acp-workspace-store";
export { reportAcpError, reportAcpSessionError } from "./acp-inspector";
export {
  applyAcpEvent,
  bumpAcpRevision,
  cacheAcpSessionDetail,
  ensureAcpAccountUsageLoaded,
  ensureAcpLoaded,
  loadAcpSessionDetail,
  openAcpHarnessesTab,
  openAcpSessionTab,
  openAcpWorkspaceTab,
  recordAcpSessionError,
  refreshAcpOverview,
  submitAcpPrompt,
  registerAcpOpeners,
  useAcpPendingPermissionCount,
  useAcpState,
} from "./acp-store";
export type {
  AcpGatewayEvent,
  AcpPromptAttachment,
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  PermissionMode,
  ProbeResult,
  ResearchTask,
  SessionDetail,
  SessionStatus,
  SessionSummary,
  SelectionIntent,
} from "./acp-types";

export { acpFileLocation } from "./acp-file-context";
export { AcpWorkspaceFile } from "./acp-workspace-file";
export { registerAcpWorkspaceFileOpener, type AcpWorkspaceFileSpec } from "./acp-workspace-file-opener";
export { configureAcpSessionModel, discoverAcpModels } from "./acp-model-selection";

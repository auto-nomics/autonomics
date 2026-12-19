import i18next from "i18next";
import zhAgent from "@/i18n/locales/zh/agent.json";
import enAgent from "@/i18n/locales/en/agent.json";

// Register the "agent" namespace catalogues at module init so components can
// useTranslation("agent") without touching the central i18n bootstrap.
if (!i18next.hasResourceBundle("zh", "agent")) i18next.addResourceBundle("zh", "agent", zhAgent);
if (!i18next.hasResourceBundle("en", "agent")) i18next.addResourceBundle("en", "agent", enAgent);

export {
  AgentStatusIcon,
  SpawnAgentDialog,
  agentStatusIconMeta,
  agentStatusTone,
  copyText,
  leafName,
  preview,
  statusLabel,
  type DisplaySettings,
} from "./agent";
export { AgentWorkspace, type AgentWorkspaceMode } from "./agent-workspace";
export { AgentTranscript, AssistantMarkdown } from "./agent-transcript";
export type { AgentFileLink } from "./agent-link-card";
export { ToolPayloadView } from "./agent-json";
export { QueuedMessages } from "./queued-messages";
export { ContextUsageRing } from "./context-usage-ring";
export { summarizeReportedUsage, summarizeTokenUsage, type ContextUsageSummary } from "./context-usage";
export { TokenUsageBadge } from "./token-usage";
export { AgentComposer, EFFORT_OPTIONS, effortLabel, modelPillLabel, modelShortLabel } from "./composer";
export type { SlashCommandItem, SlashCommandKind } from "./slash-commands";
export { AgentInspector, AgentPlan, InspectorHeading, InspectorViewToggles } from "./inspector";
export { AgentDialogs, openAgentDialog, type AgentDialogKind } from "./dialogs";
export { layoutSideOpen, readAgentLayout, writeAgentLayout } from "./agent-layout";

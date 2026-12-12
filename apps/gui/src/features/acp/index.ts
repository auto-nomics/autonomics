import i18next from "i18next";
import zhAcp from "@/i18n/locales/zh/acp.json";
import enAcp from "@/i18n/locales/en/acp.json";

if (!i18next.hasResourceBundle("zh", "acp")) {
  i18next.addResourceBundle("zh", "acp", zhAcp);
}
if (!i18next.hasResourceBundle("en", "acp")) {
  i18next.addResourceBundle("en", "acp", enAcp);
}

export { AcpSidebar, NewAcpSessionDialog } from "./acp-sidebar";
export { AcpHarnessesView } from "./acp-harnesses-view";
export { AcpSessionView } from "./acp-session-view";
export {
  applyAcpEvent,
  bumpAcpRevision,
  ensureAcpLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  refreshAcpOverview,
  registerAcpOpeners,
  useAcpPendingPermissionCount,
  useAcpState,
} from "./acp-store";
export type {
  AcpGatewayEvent,
  HarnessConfig,
  HarnessInput,
  HarnessPreset,
  PermissionMode,
  ProbeResult,
  SessionDetail,
  SessionStatus,
  SessionSummary,
} from "./acp-types";

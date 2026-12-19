import {
  createAcpSelectionSession, createAcpSession, deleteAcpSession, setAcpConfigOption, setAcpModel, startAcpSession,
} from "./acp-api";
import { acpModelSource } from "./acp-inspector";
import type { SelectionIntent, SessionDetail } from "./acp-types";

export async function discoverAcpModels(harnessId: string, intent: SelectionIntent, title: string) {
  const input = { harness_id: harnessId, title };
  const session = intent === "rewrite"
    ? await createAcpSelectionSession(input)
    : await createAcpSession({ ...input, attach_mcp: false });
  try {
    return acpModelSource(await startAcpSession(session.id))?.choices ?? [];
  } finally {
    await deleteAcpSession(session.id);
  }
}

/** Check the requested model against this session's live catalog before sending. */
export async function configureAcpSessionModel(session: SessionDetail, modelId: string, unavailableMessage: string) {
  const started = session.live ? session : await startAcpSession(session.id);
  const models = acpModelSource(started);
  if (!models?.choices.some(choice => choice.value === modelId)) throw new Error(unavailableMessage);
  if (models.current === modelId) return started;
  if (models.kind === "config") {
    const options = await setAcpConfigOption(session.id, models.optionId, modelId);
    if (options.find(option => option.id === models.optionId)?.current_value !== modelId) {
      throw new Error(unavailableMessage);
    }
    return { ...started, config_options: options };
  }
  const updated = await setAcpModel(session.id, modelId);
  if (updated.current_model_id !== modelId) throw new Error(unavailableMessage);
  return { ...started, models: updated };
}

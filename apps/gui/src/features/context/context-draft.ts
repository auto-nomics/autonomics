import { parseContextMessage, resourceKey, serializeContext, type ContextResource } from "./context-model";
export function combineResources(first: ContextResource[], second: ContextResource[]) {
  const resources = new Map(first.map(resource => [resourceKey(resource), resource]));
  for (const resource of second) resources.set(resourceKey(resource), resource);
  return [...resources.values()];
}
/** Keep request attachments in the same draft transaction as its visible text. */
export function appendDraftContext(previous: string, request: string, resource: ContextResource): string {
  const parsed = parseContextMessage(previous);
  return [(parsed?.text ?? previous).trim(), request.trim()].filter(Boolean).join("\n\n") + serializeContext(combineResources(parsed?.resources ?? [], [resource]));
}
/** Merge composer attachments with explicit session references into one envelope. */
export function mergeDraftContext(draft: string, context: string): string {
  if (!context) return draft;
  const extra = parseContextMessage(context);
  if (!extra) return draft + context;
  const prepared = parseContextMessage(draft);
  return (prepared?.text ?? draft) + extra.text + serializeContext(combineResources(prepared?.resources ?? [], extra.resources));
}
/** A failed POST must retain its request even if the user began the next draft. */
export function restoreFailedContextDraft(current: string, sent: string): string {
  if (!current.trim()) return sent;
  if (current === sent) return current;
  const newer = parseContextMessage(current), older = parseContextMessage(sent);
  const oldText = (older?.text ?? sent).trim(), newText = (newer?.text ?? current).trim();
  return (oldText === newText ? newText : [oldText, newText].filter(Boolean).join("\n\n")) + serializeContext(combineResources(older?.resources ?? [], newer?.resources ?? []));
}

const IMAGE_DATA_URL_RE = /^data:image\/(?:png|jpeg|webp|gif);base64,/;
const SENT_IMAGE_PLACEHOLDER = "[图片已作为图像附件发送]";

/** Legacy handoffs may append text while retaining prepared request attachments. */
export function appendDraftText(previous: string, text: string): string {
  const parsed = parseContextMessage(previous);
  return [(parsed?.text ?? previous).trim(), text.trim()].filter(Boolean).join("\n\n") + serializeContext(parsed?.resources ?? []);
}

/** Match a locally queued payload against the runtime's `UserMessageAcknowledged`
 *  preview. For pasted images, `user_message_content` extracts base64 data URLs
 *  into native vision blocks, replaces `content` with a placeholder, and
 *  re-serializes the context JSON compactly with sorted keys. */
export function matchesAcknowledgedMessage(queued: string, acknowledged: string): boolean {
  if (queued === acknowledged) return true;
  const queuedParsed = parseContextMessage(queued);
  const acknowledgedParsed = parseContextMessage(acknowledged);
  if (!queuedParsed || !acknowledgedParsed) return false;
  if (queuedParsed.text !== acknowledgedParsed.text) return false;
  if (queuedParsed.resources.length !== acknowledgedParsed.resources.length) return false;
  return queuedParsed.resources.every((item, index) => {
    const actual = acknowledgedParsed.resources[index];
    const normalizedContent = item.kind === "image" && IMAGE_DATA_URL_RE.test(item.content)
      ? SENT_IMAGE_PLACEHOLDER
      : item.content;
    return item.kind === actual.kind
      && item.id === actual.id
      && item.title === actual.title
      && item.scope === actual.scope
      && item.source === actual.source
      && (item.revision ?? undefined) === (actual.revision ?? undefined)
      && item.description === actual.description
      && (actual.content === item.content || actual.content === normalizedContent);
  });
}

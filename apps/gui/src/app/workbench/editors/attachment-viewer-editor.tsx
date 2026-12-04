/**
 * Attachment viewer editor kind: one keep-alive tab per opened attachment.
 * (image, table, text file, media, generic file). PDF and text documents
 * keep using the reader kind; the bibliography list routes by attachment
 * type.
 */

import { FileQuestion, Image as ImageIcon, ListMusic, Table2, FileText, File as FileIcon } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { AttachmentViewer, registerAttachmentOpener, type AttachmentViewerSpec } from "@/features/reader/attachment-viewer";
import { classifyAttachment } from "@/features/reader/attachment-kind";
import { registerEditorKind, type EditorContext } from "../editor-registry";
import { openEditor } from "../workbench-store";

export type AttachmentViewerParams = AttachmentViewerSpec;

const KIND_ICONS: Record<string, LucideIcon> = {
  image: ImageIcon,
  table: Table2,
  media: ListMusic,
  text: FileText,
  file: FileIcon,
};

function AttachmentViewerBody({ editor }: EditorContext) {
  return <AttachmentViewer spec={editor.params as AttachmentViewerParams} />;
}

let registered = false;

/** Idempotent registration; called from registerWorkbenchEditorKinds. */
export function registerAttachmentViewerEditorKind(): void {
  if (registered) return;
  registered = true;

  registerEditorKind({
    kind: "attachment",
    agentContext: (editor) => {
      const params = editor.params as AttachmentViewerParams;
      return { articleId: params.articleId, filename: params.filename, attachmentKey: params.attachmentKey, expectedHash: params.expectedHash ?? null, scope: "文献附件标识，不含文件内容" };
    },
    title: (editor) => {
      const params = editor.params as AttachmentViewerParams;
      return params.filename;
    },
    name: (editor) => {
      const params = editor.params as AttachmentViewerParams;
      return `${params.filename} — ${params.title}`;
    },
    icon: (editor) => {
      const params = editor.params as AttachmentViewerParams;
      return KIND_ICONS[classifyAttachment(params).kind] ?? FileQuestion;
    },
    body: AttachmentViewerBody,
    mount: "keep-alive",
    hideMode: "display",
  });

  registerAttachmentOpener((spec) => {
    openEditor({
      kind: "attachment",
      params: { ...spec, expectedHash: spec.expectedHash ?? null },
      activate: true,
    });
  });
}

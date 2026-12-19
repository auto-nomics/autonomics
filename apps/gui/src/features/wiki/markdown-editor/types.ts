import type { ReactNode } from "react";

export type EditingMode = "ir" | "sv";

export type UploadedAttachmentMeta = {
  attachment_id?: string;
  id?: string;
  filename: string;
};

export type ImageUploadJob = {
  token: string;
  file: File;
  error?: string;
  done?: UploadedAttachmentMeta;
};

export type OutlineItem = {
  level: number;
  text: string;
  pos: number;
  line: number;
};

export interface WikiMarkdownEditorProps {
  entryId: string;
  cellId: string;
  entryTitle: string;
  initialContent: string;
  onChange: (content: string) => void;
  onUploadsChange?: (pending: boolean) => void;
  /**
   * With this set, a pasted or uploaded image is not written into the text:
   * the finished upload is reported here and the caller places it.
   */
  onUploaded?: (meta: UploadedAttachmentMeta) => void;
  getContent: () => string;
  /** Shift+Enter inside the editor, as in a notebook: save this cell and move to the next one. */
  onSaveNext?: () => void;
  /** Ctrl/Cmd+D while editing a maximized cell restores the cell before CodeMirror consumes the key. */
  onExitMaximize?: () => void;
  /** Open a linked wiki entry from hover preview or Ctrl/Cmd+Click. */
  onOpenEntry?: (entryId: string, newTab: boolean) => void;
  /** Handle creating a missing linked wiki entry from hover preview. */
  onMissingLink?: (title: string) => void;
  header?: ReactNode;
}

import { Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import type { StoredCellsBridge } from "./canvas/wiki-canvas";
import { acpOf, agentOf, attachmentOf, cellKind, markdownOf, planOf, quizOf } from "./cell-kinds";
import { cellSummary, ImageCellView, MarkdownBlock } from "./cell-renderers";
import type { WikiCell } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

type PreviewProps = {
  entry: WikiEntry;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
};

function StoredCellPreview({ cell, entry, onOpenEntry, onMissingLink }: PreviewProps & { cell: WikiCell }) {
  const image = cell.kind === "image" ? attachmentOf(cell) : null;
  if (image) return <div className="h-36"><ImageCellView body={image} /></div>;

  if (cell.kind === "plan") {
    const { steps, notes } = planOf(cell);
    return (
      <div className="space-y-2 text-sm">
        {steps.length > 0 && (
          <ol className="list-decimal space-y-1 pl-5">
            {steps.map((step) => <li key={step.title}>{step.title}</li>)}
          </ol>
        )}
        {notes.trim() && <p className="whitespace-pre-wrap">{notes}</p>}
        {!steps.length && !notes.trim() && <p>{cellSummary(cell)}</p>}
      </div>
    );
  }

  const transcript = agentOf(cell)?.transcript ?? acpOf(cell)?.transcript;
  if (transcript?.trim()) return <p className="whitespace-pre-wrap text-sm">{transcript}</p>;

  const quiz = quizOf(cell);
  const content = cell.kind === "md" || cell.kind === "note"
    ? String(cell.body ?? "")
    : (quiz?.question || quiz?.mainQuestion || markdownOf(cell));
  return content.trim() ? (
    <MarkdownBlock
      entry={entry}
      content={content}
      cacheKey={`${entry.id}:${cell.id}:stored`}
      onOpenEntry={onOpenEntry}
      onMissingLink={onMissingLink}
    />
  ) : (
    <p className="text-sm text-muted-foreground">{cellSummary(cell)}</p>
  );
}

export function StoredCells({
  bridge,
  onRestore,
  ...previewProps
}: PreviewProps & { bridge: StoredCellsBridge | null; onRestore?: () => void }) {
  const { t } = useTranslation("wiki");
  if (!bridge?.stored.length) {
    return <p className="text-xs text-muted-foreground">{t("reading.storedEmpty")}</p>;
  }

  return (
    <ul className="m-0 flex list-none flex-col gap-2 p-0">
      {bridge.stored.map((cell) => (
        <li key={cell.id} data-stored-cell={cell.id} className="min-w-0 rounded-md border bg-card">
          <div className="flex items-center gap-2 border-b px-2.5 py-2 text-xs">
            <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
              {cellKind(cell.kind).label}
            </span>
            <span className="min-w-0 flex-1 truncate" title={cellSummary(cell)}>
              {cellSummary(cell)}
            </span>
            <Button size="xs" variant="outline" onClick={() => {
              bridge.restore(cell);
              onRestore?.();
            }}>
              {t("reading.restoreStored")}
            </Button>
            <Button
              size="icon-xs"
              variant="ghost"
              aria-label={t("reading.deleteStored")}
              onClick={() => bridge.discard(cell)}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </div>
          <div data-stored-cell-preview="" className="max-h-48 overflow-auto break-words px-2.5 py-2">
            <StoredCellPreview cell={cell} {...previewProps} />
          </div>
        </li>
      ))}
    </ul>
  );
}

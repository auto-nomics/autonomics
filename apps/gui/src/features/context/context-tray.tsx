import { GripVertical } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { contextKindLabel } from "./context-labels";
import { ContextPreview } from "./context-preview";
import { Button } from "@/components/ui/button";
import { useContextBasket } from "./context-basket";
import { useContextDrag } from "./context-drag";
import { clearAllEditorSelections, clearEditorSelection, useEditorSelections } from "./editor-selection";
import { resourceKey, type ContextResource } from "./context-model";

export function useTrayResources() {
  const { t } = useTranslation("context");
  const basket = useContextBasket();
  const selections = useEditorSelections();
  const live = selections.map(selection => ({
    editorId: selection.editorId,
    resource: {
      kind: "evidence", id: JSON.stringify(["selection", selection.editorId, selection.source, selection.location, selection.text]),
      title: selection.editorTitle, source: selection.source ?? selection.editorId,
      location: selection.location, scope: t("tray.selection"), content: selection.text,
    } satisfies ContextResource,
  }));
  const resources = [...new Map([...live.map(item => item.resource), ...(basket?.resources ?? [])]
    .map(item => [resourceKey(item), item])).values()];
  return { live, resources };
}

export function ContextTray({ onLoaded }: { onLoaded: () => void }) {
  const { t } = useTranslation("context");
  const basket = useContextBasket();
  const { live, resources } = useTrayResources();
  const [preview, setPreview] = useState<ContextResource | null>(null);
  const [checked, setChecked] = useState<string[]>([]);
  const drag = useContextDrag(onLoaded);
  const selected = resources.filter(item => checked.includes(resourceKey(item)));
  if (!resources.length) {
    return (
      <div className="space-y-1 px-5 py-7 text-center">
        <p className="text-sm font-medium">{t("tray.empty")}</p>
        <p className="text-xs text-muted-foreground">{t("tray.hint")}</p>
      </div>
    );
  }
  const allSelected = selected.length === resources.length;
  return (
    <div data-context-dragging={drag.overlay ? "" : undefined} className="flex min-h-0 flex-col overflow-auto">
      <div className="flex items-center gap-2 px-3 py-2 text-xs">
        <Button size="xs" variant="ghost" onClick={() => setChecked(allSelected ? [] : resources.map(resourceKey))}>
          {allSelected ? t("tray.deselect") : t("tray.selectAll")}
        </Button>
        <span className="tabular-nums text-muted-foreground">{selected.length} / {resources.length}</span>
        <Button className="ml-auto hover:text-destructive" size="xs" variant="ghost" onClick={() => {
          basket?.clear();
          clearAllEditorSelections();
          setChecked([]);
        }}>{t("tray.clear")}</Button>
      </div>
      <p className="px-3 pb-2 text-xs text-muted-foreground">{t("tray.drag")}</p>
      {drag.overlay}
      <div className="min-h-20 space-y-2 overflow-y-auto px-3 pb-3">
        {resources.map(item => {
          const key = resourceKey(item);
          const current = live.find(entry => resourceKey(entry.resource) === key);
          const kept = basket?.resources.some(entry => resourceKey(entry) === key);
          return (
            <div key={key} data-context-card="" {...drag.handlers(checked.includes(key) ? selected : [item])}
              className="flex cursor-grab touch-pan-y select-none flex-col gap-1 rounded-md border p-2 has-checked:border-primary/60 has-checked:bg-primary/5">
              <div className="flex min-w-0 items-center gap-2 text-sm font-medium">
                <GripVertical aria-hidden className="size-4 shrink-0 touch-none text-muted-foreground" />
                <input aria-label={item.title} className="cursor-pointer size-3.5 shrink-0 accent-primary" type="checkbox" checked={checked.includes(key)} onChange={event =>
                  setChecked(keys => event.target.checked ? [...keys, key] : keys.filter(value => value !== key))} />
                <span className="truncate">{item.title}</span>
              </div>
              {item.kind === "image" ? <img draggable={false} className="size-10 object-contain" src={item.content} alt="" /> : <span className="truncate text-xs">{item.content}</span>}
              <div className="flex items-center gap-1">
                <span className="mr-auto truncate text-xs text-muted-foreground">{contextKindLabel[item.kind]} · {item.source}</span>
                {current && !kept && <Button size="xs" variant="outline" onClick={() => basket?.add(item)}>{t("tray.keep")}</Button>}
                <Button size="xs" variant="ghost" onClick={() => setPreview(item)}>{t("tray.preview")}</Button>
                <Button size="xs" variant="ghost" className="hover:text-destructive" onClick={() => {
                  if (kept) basket?.remove(item);
                  if (current) clearEditorSelection(current.editorId);
                }}>{t("tray.remove")}</Button>
              </div>
            </div>
          );
        })}
      </div>
      <Dialog open={Boolean(preview)} onOpenChange={open => { if (!open) setPreview(null); }}>
        <DialogContent className="z-[70] max-h-[85dvh] overflow-auto" onKeyDownCapture={event => {
          if (event.key === "Escape") {
            event.stopPropagation();
            setPreview(null);
          }
        }}>
          <DialogHeader><DialogTitle>{preview?.title}</DialogTitle><DialogDescription>{preview?.scope}</DialogDescription></DialogHeader>
          {preview && <><p className="break-all text-xs">{preview.source}</p><ContextPreview resource={preview} /></>}
        </DialogContent>
      </Dialog>
    </div>
  );
}

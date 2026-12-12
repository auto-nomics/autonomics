/**
 * An entry as an ordered list of cells; this is the only editor mode. Markdown cells render with
 * live wikilinks (resolved against the wiki — missing targets become
 * one-click create prompts) and copy-able code blocks; every cell is edited
 * on its own. The whole-document editor is the 编辑 side of the switch.
 */
import { Pencil, Trash2 } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";

import { gatewayRequest } from "@/gateway";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { TaskDialog } from "./task-board";
import { CellDocument } from "./cell-document";
import { formatTime, updateEntryMeta } from "./wiki-api";
import type { WikiEntry } from "./wiki-types";

export type WikiMode = "read" | "edit";

/** Title, aliases and tags of an entry, edited apart from its cells. */
function MetadataDialog({ entry, open, onOpenChange, onSaved }: {
  entry: WikiEntry;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSaved: (entry: WikiEntry) => void;
}) {
  const { t } = useTranslation("wiki");
  const [title, setTitle] = useState(entry.title);
  const [alias, setAlias] = useState(entry.alias.join(", "));
  const [tags, setTags] = useState(entry.tags.join(", "));
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    if (open) {
      setTitle(entry.title);
      setAlias(entry.alias.join(", "));
      setTags(entry.tags.join(", "));
    }
  }, [open, entry]);

  async function save() {
    const trimmed = title.trim();
    if (!trimmed) { toast.error(t("editor.titleEmpty")); return; }
    const split = (value: string) => value.split(",").map(item => item.trim()).filter(Boolean);
    setSaving(true);
    try {
      const meta = await updateEntryMeta(entry.id, {
        new_title: trimmed !== entry.title ? trimmed : undefined,
        alias: split(alias),
        tags: split(tags),
        expected_mtime: entry.mtime,
      });
      toast.success(t("editor.saved"));
      onOpenChange(false);
      onSaved(meta.entry);
    } catch (error) {
      toast.error((error as Error).message);
    } finally {
      setSaving(false);
    }
  }

  const field = "rounded border bg-background p-2";
  return <Dialog open={open} onOpenChange={value => { if (!saving) onOpenChange(value); }}>
    <DialogContent className="max-w-sm">
      <DialogHeader>
        <DialogTitle>{t("reading.editMeta")}</DialogTitle>
        <DialogDescription>{t("reading.editMetaDescription")}</DialogDescription>
      </DialogHeader>
      <label className="grid gap-1 text-sm">{t("editor.titlePlaceholder")}
        <input aria-label={t("editor.titlePlaceholder")} className={field} value={title} onChange={event => setTitle(event.target.value)} />
      </label>
      <label className="grid gap-1 text-sm">{t("editor.aliasPlaceholder")}
        <input aria-label={t("editor.aliasPlaceholder")} className={field} value={alias} onChange={event => setAlias(event.target.value)} />
      </label>
      <label className="grid gap-1 text-sm">{t("editor.tagsPlaceholder")}
        <input aria-label={t("editor.tagsPlaceholder")} className={field} value={tags} onChange={event => setTags(event.target.value)} />
      </label>
      <div className="flex justify-end">
        <Button disabled={saving} onClick={() => void save()}>{t("editor.save")}</Button>
      </div>
    </DialogContent>
  </Dialog>;
}

export function ReadingView({
  entry,
  navigation,
  footer,
  onChanged,
  onDelete,
  onOpenEntry,
  onMissingLink,
  onOpenTaskBoard,
}: {
  entry: WikiEntry;
  navigation?: ReactNode;
  footer?: ReactNode;
  /** The entry was written (cells or metadata); it refetches its new state. */
  onChanged: (entry?: WikiEntry) => void;
  onDelete: () => void;
  /** newTab: Ctrl/Cmd+点击或中键 → 在新标签页打开(浏览器习惯)。 */
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
  onOpenTaskBoard?: () => void;
}) {
  const [taskAnchor, setTaskAnchor] = useState("");
  const [taskInstruction, setTaskInstruction] = useState("");
  const [taskSaving, setTaskSaving] = useState(false);
  const [taskError, setTaskError] = useState("");
  const [metaOpen, setMetaOpen] = useState(false);
  const { t } = useTranslation("wiki");

  async function submitTask() {
    setTaskSaving(true);
    setTaskError("");
    try {
      await gatewayRequest("POST", "/wiki/tasks", {
        entry_id: entry.id,
        entry_mtime: entry.mtime,
        quote: taskAnchor || entry.title,
        instruction: taskInstruction,
      });
      setTaskAnchor("");
      setTaskInstruction("");
      toast.success("任务已发放", onOpenTaskBoard ? {
        action: { label: "任务看板", onClick: onOpenTaskBoard },
      } : undefined);
    } catch (cause) {
      setTaskError(String(cause));
    } finally {
      setTaskSaving(false);
    }
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="shrink-0 border-b px-2 py-1.5">
        <div className="flex items-start justify-between gap-2">
          <div className="flex min-w-0 items-start gap-1">{navigation}<h1 className="min-w-0 break-words text-[15px] leading-6 font-semibold">{entry.title}</h1></div>
          <span className="flex shrink-0 items-center gap-1">
            <Button size="icon-sm" variant="ghost" title={t("reading.editMeta")} aria-label={t("reading.editMeta")}
              onClick={() => setMetaOpen(true)}><Pencil className="h-3.5 w-3.5" /></Button>
            <Button size="icon-sm" variant="ghost" title={t("reading.moveToRecycle")} onClick={() => void onDelete()}>
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </span>
        </div>
      </div>
      <ScrollArea className="min-h-0 flex-1" contentClassName="pl-0.5 pr-3 py-2">
        {/* Obsidian-style properties block at the top of the content body,
            inside the same max-width column as the note itself. */}
        <div className="wiki-properties mx-auto mb-4 max-w-3xl text-xs">
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">tags</span>
            <span className="flex flex-wrap items-center gap-1">
              {entry.tags.length
                ? entry.tags.map((tag) => (
                    <Badge key={tag} variant="secondary" className="px-1 py-0 text-[10px]">{tag}</Badge>
                  ))
                : "—"}
            </span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">aliases</span>
            <span className="flex flex-wrap items-center gap-1">
              {entry.alias.length
                ? entry.alias.map((name) => (
                    <Badge key={name} variant="outline" className="px-1 py-0 text-[10px]">{name}</Badge>
                  ))
                : "—"}
            </span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">created</span>
            <span className="text-muted-foreground">{formatTime(entry.ctime)}</span>
          </div>
          <div className="wiki-properties-row">
            <span className="wiki-properties-key">modified</span>
            <span className="text-muted-foreground">{formatTime(entry.mtime)}</span>
          </div>
        </div>
        {/* The body is a list of cells; each one is edited on its own. */}
        <div className="mx-auto max-w-3xl">
          <CellDocument entry={entry} onOpenEntry={onOpenEntry} onMissingLink={onMissingLink}
            onTaskAnchor={setTaskAnchor} onSaved={() => onChanged()} />
        </div>
        {footer}
      </ScrollArea>
      <TaskDialog
        open={Boolean(taskAnchor)}
        anchor={taskAnchor}
        saving={taskSaving}
        submitError={taskError}
        instruction={taskInstruction}
        onInstruction={setTaskInstruction}
        onAnchor={(value) => { setTaskAnchor(value); if (!value) setTaskError(""); }}
        onSubmit={() => void submitTask()}
      />
      <MetadataDialog entry={entry} open={metaOpen} onOpenChange={setMetaOpen} onSaved={entry => onChanged(entry)} />
    </div>
  );
}

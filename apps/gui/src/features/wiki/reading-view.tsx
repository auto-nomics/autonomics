/**
 * An entry as an ordered list of cells; this is the only editor mode. Markdown cells render with
 * live wikilinks (resolved against the wiki — missing targets become
 * one-click create prompts) and copy-able code blocks; every cell is edited
 * on its own. The whole-document editor is the 编辑 side of the switch.
 */
import { Loader2, Pencil, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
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
import type { UpdateWikiMetaBody, WikiEntry } from "./wiki-types";

export type WikiMode = "read" | "edit";

function parsePropertyTokens(raw: string): string[] {
  return raw.split(/[,，]/).map(item => item.trim()).filter(Boolean);
}

function appendUnique(current: string[], incoming: string[]): string[] {
  if (!incoming.length) return current;
  const next = [...current];
  for (const item of incoming) {
    if (!next.includes(item)) next.push(item);
  }
  return next;
}

function listsEqual(left: string[], right: string[]): boolean {
  return left.length === right.length && left.every((item, index) => item === right[index]);
}

/** Obsidian-style click-to-edit chip list for one metadata row (tags / aliases). */
function EditableListProperty({
  property,
  entryId,
  values,
  badgeVariant,
  editLabel,
  placeholder,
  addMorePlaceholder,
  onCommit,
}: {
  property: "tags" | "aliases";
  entryId: string;
  values: string[];
  badgeVariant: "secondary" | "outline";
  editLabel: string;
  placeholder: string;
  addMorePlaceholder: string;
  onCommit: (next: string[]) => Promise<boolean>;
}) {
  const { t } = useTranslation("wiki");
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<string[]>(values);
  const [inputText, setInputText] = useState("");
  const [saving, setSaving] = useState(false);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const composingRef = useRef(false);
  const cancelRef = useRef(false);
  const committingRef = useRef(false);

  useEffect(() => {
    cancelRef.current = true;
    committingRef.current = false;
    setEditing(false);
    setDraft(values);
    setInputText("");
    setSaving(false);
  }, [entryId]);

  useEffect(() => {
    if (!editing) return;
    inputRef.current?.focus();
  }, [editing]);

  function startEditing() {
    cancelRef.current = false;
    committingRef.current = false;
    setDraft(values);
    setInputText("");
    setEditing(true);
  }

  function applySplitText(raw: string) {
    if (!/[,，]/.test(raw)) {
      setInputText(raw);
      return;
    }
    const parts = raw.split(/[,，]/);
    const trailing = (parts.pop() ?? "").trimStart();
    const tokens = parts.map(item => item.trim()).filter(Boolean);
    if (tokens.length) setDraft(current => appendUnique(current, tokens));
    setInputText(trailing);
  }

  function removeItem(target: string) {
    if (saving) return;
    setDraft(current => current.filter(item => item !== target));
  }

  async function commit(currentDraft: string[], currentText: string) {
    if (committingRef.current || cancelRef.current) return;
    committingRef.current = true;
    const next = appendUnique(currentDraft, parsePropertyTokens(currentText));
    if (listsEqual(next, values)) {
      setEditing(false);
      setInputText("");
      committingRef.current = false;
      return;
    }
    setDraft(next);
    setInputText("");
    setSaving(true);
    const ok = await onCommit(next);
    setSaving(false);
    committingRef.current = false;
    if (ok) {
      setEditing(false);
    } else {
      inputRef.current?.focus();
    }
  }

  function cancel() {
    cancelRef.current = true;
    committingRef.current = false;
    setEditing(false);
    setDraft(values);
    setInputText("");
  }

  return (
    <div className="wiki-properties-row" data-property={property}>
      <span className="wiki-properties-key">{property}</span>
      {editing ? (
        <div
          ref={containerRef}
          data-editing="true"
          className="wiki-properties-value wiki-properties-editable"
          onMouseDown={event => {
            if (event.target === containerRef.current) {
              event.preventDefault();
              inputRef.current?.focus();
            }
          }}
          onBlur={event => {
            if (cancelRef.current || committingRef.current) return;
            if (event.relatedTarget instanceof Node && containerRef.current?.contains(event.relatedTarget)) return;
            void commit(draft, inputText);
          }}
        >
          {draft.map(item => (
            <Badge key={item} variant={badgeVariant} className="gap-0.5 px-1.5 py-0 text-[10px]">
              <span>{item}</span>
              <button
                type="button"
                tabIndex={-1}
                disabled={saving}
                aria-label={t("reading.removePropertyItem", { item })}
                className="ml-0.5 inline-flex h-3 w-3 items-center justify-center rounded-full text-muted-foreground hover:bg-foreground/10 hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
                onMouseDown={event => event.preventDefault()}
                onClick={() => removeItem(item)}
              >
                <X className="h-2.5 w-2.5" />
              </button>
            </Badge>
          ))}
          <input
            ref={inputRef}
            type="text"
            aria-label={editLabel}
            disabled={saving}
            value={inputText}
            placeholder={draft.length ? addMorePlaceholder : placeholder}
            className="h-5 min-w-[6rem] flex-1 bg-transparent text-xs text-foreground outline-none placeholder:text-muted-foreground/70 disabled:opacity-60"
            onCompositionStart={() => { composingRef.current = true; }}
            onCompositionEnd={event => {
              composingRef.current = false;
              applySplitText(event.currentTarget.value);
            }}
            onChange={event => {
              if (composingRef.current) {
                setInputText(event.target.value);
                return;
              }
              applySplitText(event.target.value);
            }}
            onKeyDown={event => {
              if (event.nativeEvent.isComposing || event.keyCode === 229) return;
              if (event.key === "Enter") {
                event.preventDefault();
                const tokens = parsePropertyTokens(inputText);
                if (tokens.length) {
                  setDraft(current => appendUnique(current, tokens));
                  setInputText("");
                } else {
                  void commit(draft, inputText);
                }
              } else if (event.key === "Escape") {
                event.preventDefault();
                cancel();
              } else if (event.key === "Backspace" && inputText === "" && draft.length > 0) {
                event.preventDefault();
                setDraft(current => current.slice(0, -1));
              }
            }}
          />
          {saving && <Loader2 className="h-3 w-3 shrink-0 animate-spin text-muted-foreground" />}
        </div>
      ) : (
        <button
          type="button"
          aria-label={editLabel}
          title={editLabel}
          className="wiki-properties-value wiki-properties-editable"
          onClick={startEditing}
        >
          {values.length
            ? values.map(item => (
                <Badge key={item} variant={badgeVariant} className="px-1 py-0 text-[10px]">{item}</Badge>
              ))
            : <span className="text-muted-foreground">—</span>}
        </button>
      )}
    </div>
  );
}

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
  const entryIdRef = useRef(entry.id);
  const latestMtimeRef = useRef(entry.mtime);
  const metaSaveChainRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    entryIdRef.current = entry.id;
    latestMtimeRef.current = entry.mtime;
  }, [entry.id, entry.mtime]);

  function saveProperty(patch: Pick<UpdateWikiMetaBody, "tags" | "alias">): Promise<boolean> {
    const targetId = entry.id;
    const run = async (): Promise<boolean> => {
      if (entryIdRef.current !== targetId) return false;
      try {
        const meta = await updateEntryMeta(targetId, {
          ...patch,
          expected_mtime: latestMtimeRef.current,
        });
        if (entryIdRef.current === targetId) {
          latestMtimeRef.current = meta.entry.mtime;
        }
        onChanged(meta.entry);
        return true;
      } catch (error) {
        toast.error((error as Error).message);
        return false;
      }
    };
    const result = metaSaveChainRef.current.then(run, run);
    metaSaveChainRef.current = result.then(() => undefined, () => undefined);
    return result;
  }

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
          <EditableListProperty
            property="tags"
            entryId={entry.id}
            values={entry.tags}
            badgeVariant="secondary"
            editLabel={t("reading.editTags")}
            placeholder={t("reading.addTagPlaceholder")}
            addMorePlaceholder={t("reading.addMorePlaceholder")}
            onCommit={tags => saveProperty({ tags })}
          />
          <EditableListProperty
            property="aliases"
            entryId={entry.id}
            values={entry.alias}
            badgeVariant="outline"
            editLabel={t("reading.editAliases")}
            placeholder={t("reading.addAliasPlaceholder")}
            addMorePlaceholder={t("reading.addMorePlaceholder")}
            onCommit={alias => saveProperty({ alias })}
          />
          <div className="wiki-properties-row" data-property="created">
            <span className="wiki-properties-key">created</span>
            <span className="text-muted-foreground">{formatTime(entry.ctime)}</span>
          </div>
          <div className="wiki-properties-row" data-property="modified">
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

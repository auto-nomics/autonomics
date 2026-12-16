/**
 * An entry as an ordered list of cells; this is the only editor mode. Markdown cells render with
 * live wikilinks (resolved against the wiki — missing targets become
 * one-click create prompts) and copy-able code blocks; every cell is edited
 * on its own. The whole-document editor is the 编辑 side of the switch.
 */
import { Archive, ChevronDown, ChevronRight, Loader2, PanelRight, Pencil, Tags, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";

import { gatewayRequest } from "@/gateway";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useIsMobile } from "@/hooks/use-mobile";
import { TaskDialog } from "./task-board";
import { WikiCanvas, type StoredCellsBridge } from "./canvas/wiki-canvas";
import "./canvas/wiki-canvas.css";
import { cellKind } from "./cell-kinds";
import { cellSummary } from "./cell-renderers";
import { formatTime, updateEntryMeta } from "./wiki-api";
import {
  getWikiPreferences,
  updateWikiPreferences,
  useWikiPreferences,
} from "./wiki-preferences";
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
            className="h-5 min-w-[4.5rem] flex-1 bg-transparent text-xs text-foreground outline-none placeholder:text-muted-foreground/70 disabled:opacity-60"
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
  const wikiPrefs = useWikiPreferences();
  const [metaOpen, setMetaOpen] = useState(false);
  const [propsOpen, setPropsOpen] = useState(
    () => getWikiPreferences().show_properties_by_default,
  );
  const [rightDrawer, setRightDrawer] = useState<"none" | "stored" | "info">("none");
  const [storedBridge, setStoredBridge] = useState<StoredCellsBridge | null>(null);
  const isMobile = useIsMobile();
  const { t } = useTranslation("wiki");
  const entryIdRef = useRef(entry.id);
  const latestMtimeRef = useRef(entry.mtime);
  const metaSaveChainRef = useRef<Promise<void>>(Promise.resolve());

  useEffect(() => {
    setPropsOpen(wikiPrefs.show_properties_by_default);
  }, [wikiPrefs.show_properties_by_default]);

  function toggleProps() {
    setPropsOpen((prev) => {
      const next = !prev;
      void updateWikiPreferences({ show_properties_by_default: next }).catch(() => {
        // Local cache already updated when offline.
      });
      return next;
    });
  }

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

  const storedCount = storedBridge?.stored.length ?? 0;
  const propertyCount = entry.tags.length + entry.alias.length;

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="shrink-0 border-b px-2 py-1.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            {navigation}
            <h1 className="min-w-0 truncate text-[15px] leading-6 font-semibold">{entry.title}</h1>
          </div>
          <span className="flex shrink-0 items-center gap-1">
            {storedCount > 0 && (
              <Button
                size="sm"
                variant={rightDrawer === "stored" ? "secondary" : "ghost"}
                className="h-7 gap-1 px-2 text-xs"
                title={t("reading.storedDrawerTitle", { count: storedCount })}
                onClick={() => setRightDrawer((cur) => (cur === "stored" ? "none" : "stored"))}
              >
                <Archive className="h-3.5 w-3.5" />
                <span>{t("reading.storedDrawerButton", { count: storedCount })}</span>
              </Button>
            )}
            <Button
              size="icon-sm"
              variant={rightDrawer === "info" ? "secondary" : "ghost"}
              aria-expanded={rightDrawer === "info"}
              aria-label={t("reading.infoDrawerTitle")}
              title={t("reading.infoDrawerTitle")}
              onClick={() => setRightDrawer((cur) => (cur === "info" ? "none" : "info"))}
            >
              <PanelRight className="h-3.5 w-3.5" />
            </Button>
            <Button
              size="icon-sm"
              variant="ghost"
              title={t("reading.editMeta")}
              aria-label={t("reading.editMeta")}
              onClick={() => setMetaOpen(true)}
            >
              <Pencil className="h-3.5 w-3.5" />
            </Button>
            <Button
              size="icon-sm"
              variant="ghost"
              title={t("reading.moveToRecycle")}
              aria-label={t("reading.moveToRecycle")}
              onClick={() => void onDelete()}
            >
              <Trash2 className="h-3.5 w-3.5" />
            </Button>
          </span>
        </div>
      </div>

      {/* Full-viewport 2D spatial canvas + optional slide-over drawer */}
      <div className="relative flex min-h-0 flex-1 overflow-hidden">
        <WikiCanvas
          entry={entry}
          onOpenEntry={onOpenEntry}
          onMissingLink={onMissingLink}
          onTaskAnchor={setTaskAnchor}
          onSaved={() => onChanged()}
          onStoredBridgeChange={setStoredBridge}
        />

        {rightDrawer !== "none" && !isMobile && (
          <aside className="flex w-80 shrink-0 flex-col border-l bg-background shadow-lg">
            {rightDrawer === "stored" ? (
              <div className="flex items-center justify-between border-b px-3 py-2 text-xs font-semibold">
                <span>{t("reading.storedDrawerTitle", { count: storedCount })}</span>
                <Button
                  size="icon-xs"
                  variant="ghost"
                  onClick={() => setRightDrawer("none")}
                  aria-label={t("reading.closeDrawer")}
                >
                  <X className="h-3.5 w-3.5" />
                </Button>
              </div>
            ) : (
              <Button
                className="absolute top-1.5 right-1.5 z-10"
                size="icon-xs"
                variant="ghost"
                onClick={() => setRightDrawer("none")}
                aria-label={t("reading.closeDrawer")}
              >
                <X className="h-3.5 w-3.5" />
              </Button>
            )}
            <div className="min-h-0 flex-1 overflow-y-auto p-3">
              {rightDrawer === "stored" ? (
                storedCount === 0 ? (
                  <p className="text-xs text-muted-foreground">暂无收纳卡片</p>
                ) : (
                  <ul className="m-0 flex list-none flex-col gap-2 p-0">
                    {storedBridge?.stored.map((cell) => (
                      <li
                        key={cell.id}
                        data-stored-cell={cell.id}
                        className="flex items-center gap-2 rounded-md border bg-card px-2.5 py-2 text-xs"
                      >
                        <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                          {cellKind(cell.kind).label}
                        </span>
                        <span className="min-w-0 flex-1 truncate" title={cellSummary(cell)}>
                          {cellSummary(cell)}
                        </span>
                        <Button
                          size="xs"
                          variant="outline"
                          onClick={() => storedBridge.restore(cell)}
                        >
                          放入画布
                        </Button>
                        <Button
                          size="icon-xs"
                          variant="ghost"
                          aria-label="删除收纳卡片"
                          onClick={() => storedBridge.discard(cell)}
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </Button>
                      </li>
                    ))}
                  </ul>
                )
              ) : (
                <div className="space-y-4">
                  <section data-wiki-properties-panel="" aria-label={t("reading.properties")}>
                    <button
                      type="button"
                      aria-expanded={propsOpen}
                      aria-label={t("reading.toggleProperties")}
                      title={t("reading.toggleProperties")}
                      onClick={toggleProps}
                      className="flex w-full items-center gap-1.5 text-sm font-semibold text-foreground transition-colors hover:text-foreground/85"
                    >
                      {propsOpen ? (
                        <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
                      ) : (
                        <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
                      )}
                      <Tags className="size-3.5 shrink-0 text-muted-foreground" />
                      <span>{t("reading.properties")}</span>
                      {propertyCount > 0 && (
                        <span className="text-xs font-normal text-muted-foreground">{propertyCount}</span>
                      )}
                    </button>
                    {propsOpen && (
                      <div className="wiki-properties mt-2 text-xs">
                        <EditableListProperty
                          property="tags"
                          entryId={entry.id}
                          values={entry.tags}
                          badgeVariant="secondary"
                          editLabel={t("reading.editTags")}
                          placeholder={t("reading.addTagPlaceholder")}
                          addMorePlaceholder={t("reading.addMorePlaceholder")}
                          onCommit={(tags) => saveProperty({ tags })}
                        />
                        <EditableListProperty
                          property="aliases"
                          entryId={entry.id}
                          values={entry.alias}
                          badgeVariant="outline"
                          editLabel={t("reading.editAliases")}
                          placeholder={t("reading.addAliasPlaceholder")}
                          addMorePlaceholder={t("reading.addMorePlaceholder")}
                          onCommit={(alias) => saveProperty({ alias })}
                        />
                        <div className="wiki-properties-row" data-property="created">
                          <span className="wiki-properties-key">created</span>
                          <span className="wiki-properties-value text-[11px] text-muted-foreground">
                            {formatTime(entry.ctime)}
                          </span>
                        </div>
                        <div className="wiki-properties-row" data-property="modified">
                          <span className="wiki-properties-key">modified</span>
                          <span className="wiki-properties-value text-[11px] text-muted-foreground">
                            {formatTime(entry.mtime)}
                          </span>
                        </div>
                      </div>
                    )}
                  </section>
                  {footer && <div className="border-t pt-4">{footer}</div>}
                </div>
              )}
            </div>
          </aside>
        )}
      </div>

      <Sheet open={isMobile && rightDrawer !== "none"} onOpenChange={(open) => { if (!open) setRightDrawer("none"); }}>
        <SheetContent side="bottom" className="flex max-h-[82dvh] flex-col p-0">
          <SheetHeader className="border-b px-4 py-3 text-left">
            <SheetTitle className="text-sm">
              {rightDrawer === "stored"
                ? t("reading.storedDrawerTitle", { count: storedCount })
                : t("reading.infoDrawerTitle")}
            </SheetTitle>
          </SheetHeader>
          <div className="min-h-0 flex-1 overflow-y-auto p-4">
            {rightDrawer === "stored" ? (
              storedCount === 0 ? (
                <p className="text-xs text-muted-foreground">暂无收纳卡片</p>
              ) : (
                <ul className="m-0 flex list-none flex-col gap-2 p-0">
                  {storedBridge?.stored.map((cell) => (
                    <li
                      key={cell.id}
                      data-stored-cell={cell.id}
                      className="flex items-center gap-2 rounded-md border bg-card px-2.5 py-2 text-xs"
                    >
                      <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                        {cellKind(cell.kind).label}
                      </span>
                      <span className="min-w-0 flex-1 truncate" title={cellSummary(cell)}>
                        {cellSummary(cell)}
                      </span>
                      <Button
                        size="xs"
                        variant="outline"
                        onClick={() => {
                          storedBridge.restore(cell);
                          setRightDrawer("none");
                        }}
                      >
                        放入画布
                      </Button>
                      <Button
                        size="icon-xs"
                        variant="ghost"
                        aria-label="删除收纳卡片"
                        onClick={() => storedBridge.discard(cell)}
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </Button>
                    </li>
                  ))}
                </ul>
              )
            ) : (
              <div className="space-y-4">
                <section data-wiki-properties-panel="" aria-label={t("reading.properties")}>
                  <button
                    type="button"
                    aria-expanded={propsOpen}
                    aria-label={t("reading.toggleProperties")}
                    title={t("reading.toggleProperties")}
                    onClick={toggleProps}
                    className="flex w-full items-center gap-1.5 text-sm font-semibold text-foreground transition-colors hover:text-foreground/85"
                  >
                    {propsOpen ? (
                      <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
                    ) : (
                      <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
                    )}
                    <Tags className="size-3.5 shrink-0 text-muted-foreground" />
                    <span>{t("reading.properties")}</span>
                    {propertyCount > 0 && (
                      <span className="text-xs font-normal text-muted-foreground">{propertyCount}</span>
                    )}
                  </button>
                  {propsOpen && (
                    <div className="wiki-properties mt-2 text-xs">
                      <EditableListProperty
                        property="tags"
                        entryId={entry.id}
                        values={entry.tags}
                        badgeVariant="secondary"
                        editLabel={t("reading.editTags")}
                        placeholder={t("reading.addTagPlaceholder")}
                        addMorePlaceholder={t("reading.addMorePlaceholder")}
                        onCommit={(tags) => saveProperty({ tags })}
                      />
                      <EditableListProperty
                        property="aliases"
                        entryId={entry.id}
                        values={entry.alias}
                        badgeVariant="outline"
                        editLabel={t("reading.editAliases")}
                        placeholder={t("reading.addAliasPlaceholder")}
                        addMorePlaceholder={t("reading.addMorePlaceholder")}
                        onCommit={(alias) => saveProperty({ alias })}
                      />
                      <div className="wiki-properties-row" data-property="created">
                        <span className="wiki-properties-key">created</span>
                        <span className="wiki-properties-value text-[11px] text-muted-foreground">
                          {formatTime(entry.ctime)}
                        </span>
                      </div>
                      <div className="wiki-properties-row" data-property="modified">
                        <span className="wiki-properties-key">modified</span>
                        <span className="wiki-properties-value text-[11px] text-muted-foreground">
                          {formatTime(entry.mtime)}
                        </span>
                      </div>
                    </div>
                  )}
                </section>
                {footer && <div className="border-t pt-4">{footer}</div>}
              </div>
            )}
          </div>
        </SheetContent>
      </Sheet>

      <TaskDialog
        open={Boolean(taskAnchor)}
        anchor={taskAnchor}
        saving={taskSaving}
        submitError={taskError}
        instruction={taskInstruction}
        onInstruction={setTaskInstruction}
        onAnchor={(value) => {
          setTaskAnchor(value);
          if (!value) setTaskError("");
        }}
        onSubmit={() => void submitTask()}
      />
      <MetadataDialog entry={entry} open={metaOpen} onOpenChange={setMetaOpen} onSaved={(entry) => onChanged(entry)} />
    </div>
  );
}

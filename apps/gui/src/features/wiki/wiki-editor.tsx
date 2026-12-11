/**
 * Wiki entry editor surface: the body of one workbench editor tab. Fetches
 * the entry through the shared cache, renders Reading/Editing views and
 * the collapsible links/attachments/history dock. Navigation (wikilinks,
 * dock rows, missing-link creation) is delegated to the host via
 * `onNavigate` — the host owns the per-tab history stack.
 */

import { insertWikiMarkdown } from "./wiki-document";
import { wikiImageMarkdown } from "@/lib/wiki-attachment-ref";
import { WikiAttachmentImage } from "./wiki-images";
import { DemoAttachment, DemoEditorDialog } from "./demo-attachment";
import { WIKI_DEMO_MIME, wikiDemoMarkdown } from "./demo-reference";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Loader2, Plus, Search } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { EditorView } from "./editor-view";
import { ReadingView, type WikiMode } from "./reading-view";
import {
  deleteEntry,
  detachAttachment,
  formatTime,
  getLinks,
  getEntry,
  getMentions,
  listAttachments,
  listVersions,
  restoreVersion,
  uploadAttachment,
} from "./wiki-api";
import { EntryKindPicker } from "./new-entry-dialog";
import { createEntryOfKind } from "./entry-kinds";
import { useOptionalEditorTab } from "@/app/workbench/editor-tab-api";
import type { AttachmentMeta, VersionSummary, WikiEntry, WikiLinkRef } from "./wiki-types";
import {
  bumpWikiRevision,
  cacheEntry,
  cachedTitle,
  fetchEntryCached,
  resolveTitleCached,
  useWikiRevision,
} from "./wiki-state";

export function WikiEntrySurface({
  entryId,
  navigation,
  mode,
  onModeChange,
  onNavigate,
  onSaved,
  onDeleted,
  onOpenTaskBoard,
}: {
  entryId: string;
  navigation?: ReactNode;
  mode: WikiMode;
  onModeChange: (mode: WikiMode) => void;
  /** Navigation from inside the surface: reading-view links pass
   *  `newTab` (ctrl/middle click); dock rows pass a title. The host owns
   *  the per-tab history stack and decides push vs. new editor tab. */
  onNavigate: (entryId: string, title?: string, newTab?: boolean) => void;
  onSaved?: (entry: WikiEntry) => void;
  onDeleted?: () => void;
  onOpenTaskBoard?: () => void;
}) {
  // undefined = fetching; null = missing.
  const [entry, setEntry] = useState<WikiEntry | undefined | null>(undefined);
  const { t } = useTranslation("wiki");
  const tab = useOptionalEditorTab();
  useEffect(() => {
    if (entry?.title) tab?.setTitle(entry.title);
  }, [entry?.title, tab]);
  const [missingLink, setMissingLink] = useState<string | null>(null);
  // The kind the missing-link prompt will create; a plan page asks for a plan.
  const [missingKind, setMissingKind] = useState("text");
  const [creatingLink, setCreatingLink] = useState(false);
  const revision = useWikiRevision();
  // Live changes (agent writes, other windows) bump the revision and
  // every open entry refetches here. A clean editor moves to the new
  // copy; a dirty one keeps its draft and shows a "有新版本" badge
  // (`useWikiDocument.sync`).
  const deletionNotified = useRef(false);
  useEffect(() => {
    if (!revision) return;
    let cancelled = false;
    void fetchEntryCached(entryId).then(found => {
      if (cancelled) return;
      if (!found && mode === "edit") {
        // Deleted elsewhere while being edited: swapping in the "missing"
        // pane would destroy the draft. Keep the editor (saving it fails
        // with a clear error) and say why.
        if (!deletionNotified.current) toast.warning("此词条已被删除,当前草稿无法再保存");
        deletionNotified.current = true;
        return;
      }
      deletionNotified.current = false;
      setEntry(found);
    });
    return () => { cancelled = true; };
  }, [entryId, revision, mode]);

  useEffect(() => {
    let cancelled = false;
    setEntry(undefined);
    void fetchEntryCached(entryId).then((found) => {
      if (cancelled) return;
      setEntry(found);
    });
    return () => {
      cancelled = true;
    };
  }, [entryId]);

  if (entry === null) {
    return (
      <div className="flex h-full flex-col text-sm text-muted-foreground">
        <div className="flex items-center p-2">{navigation}</div>
        <div className="grid flex-1 place-items-center">{t("surface.missing")}</div>
      </div>
    );
  }
  if (entry === undefined) {
    return (
      <div className="flex h-full items-center justify-center text-muted-foreground">
        <Loader2 className="h-5 w-5 animate-spin" />
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {mode === "edit" ? (
        <div className="flex min-h-0 flex-1 flex-col">
          <EditorView
            key={entry.id}
            entry={entry}
            navigation={navigation}
            onModeChange={onModeChange}
            onSaved={(saved, stayEditing) => {
              cacheEntry(saved);
              if (!stayEditing) onModeChange("read");
              bumpWikiRevision();
              onSaved?.(saved);
            }}
          />
        </div>
      ) : (
        <>
          <div className="flex min-h-0 flex-1 flex-col">
            <ReadingView
              entry={entry}
              navigation={navigation}
              footer={<SidePanel entry={entry} onNavigate={onNavigate} onInsert={meta => {
                const attachmentId = meta.attachment_id ?? meta.id ?? "";
                const markdown = meta.mime === WIKI_DEMO_MIME
                  ? wikiDemoMarkdown({ entryId: entry.id, attachmentId }, meta.filename)
                  : wikiImageMarkdown(entry.id, attachmentId, meta.filename);
                insertWikiMarkdown(entry, markdown);
                onModeChange("edit");
              }} />}
              onModeChange={onModeChange}
              onDelete={() =>
                void (async () => {
                  try {
                    await deleteEntry(entry.id);
                    toast.success(t("surface.recycleToast"));
                    bumpWikiRevision();
                    onDeleted?.();
                  } catch (error) {
                    toast.error((error as Error).message);
                  }
                })()
              }
              onOpenEntry={(id, newTab) => onNavigate(id, undefined, newTab)}
              onMissingLink={(title, kind) => { setMissingKind(kind ?? "text"); setMissingLink(title); }}
              onOpenTaskBoard={onOpenTaskBoard}
            />
          </div>
        </>
      )}

      <Dialog open={missingLink !== null} onOpenChange={(open) => {
        if (!open) setMissingLink(null);
      }}>
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>{t("surface.missingTitle")}</DialogTitle>
            <DialogDescription>
              {t("surface.missingDescription", { title: missingLink ?? "" })}
            </DialogDescription>
          </DialogHeader>
          <EntryKindPicker value={missingKind} onChange={setMissingKind} />
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setMissingLink(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              onClick={() =>
                void (async () => {
                  if (!missingLink) return;
                  setCreatingLink(true);
                  try {
                    const created = await createEntryOfKind(missingKind, missingLink);
                    toast.success(t("surface.createdToast", { title: missingLink }));
                    setMissingLink(null);
                    bumpWikiRevision();
                    onNavigate(created.id, missingLink);
                  } catch (error) {
                    toast.error((error as Error).message);
                  } finally {
                    setCreatingLink(false);
                  }
                })()
              }
              disabled={creatingLink}
            >
              {creatingLink ? <Loader2 className="h-4 w-4 animate-spin" /> : <Plus className="h-4 w-4" />}
              {t("surface.create")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function SidePanel({
  entry,
  onNavigate,
  onInsert,
}: {
  entry: WikiEntry;
  onNavigate: (entryId: string, title?: string) => void;
  onInsert: (meta: AttachmentMeta) => void;
}) {
  const { t } = useTranslation("wiki");
  return (
    <div className="mx-auto mt-12 max-w-3xl border-t pb-8 pt-4 text-sm" aria-label={t("surface.panelAria")}>
      <LinksTab entry={entry} onNavigate={onNavigate} />
      <DetailSection title={t("surface.attachments")}><FilesTab entry={entry} onInsert={onInsert} /></DetailSection>
      <DetailSection title={t("surface.history")}><HistoryTab entry={entry} /></DetailSection>
    </div>
  );
}

function DetailSection({ title, children }: { title: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return <details className="mt-4 border-t py-3 text-muted-foreground" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer font-medium hover:text-foreground">{title}</summary>
    {open && <div className="pt-3 text-foreground">{children}</div>}
  </details>;
}

/**
 * 关联来源的三种类型。`in`/`unlinked` 的上下文在来源词条里(它提到了当前词条),
 * `out` 的上下文在当前词条里(当前词条链接到了目标)。
 */
type LinkKind = "in" | "out" | "unlinked";

function LinksTab({
  entry,
  onNavigate,
}: {
  entry: WikiEntry;
  onNavigate: (entryId: string, title?: string) => void;
}) {
  const [graph, setGraph] = useState<Awaited<ReturnType<typeof getLinks>> | null>(null);
  const [mentions, setMentions] = useState<WikiLinkRef[] | null>(null);
  const [error, setError] = useState(false);
  const [filter, setFilter] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [descending, setDescending] = useState(false);
  const [contexts, setContexts] = useState<Record<string, MentionContext | null>>({});
  const [, setResolvedTick] = useState(0);
  const { t } = useTranslation("wiki");

  useEffect(() => {
    let cancelled = false;
    setGraph(null); setMentions(null); setError(false);
    void getLinks(entry.id).then(value => { if (!cancelled) setGraph(value); }).catch(() => { if (!cancelled) setError(true); });
    void getMentions(entry.id).then(value => { if (!cancelled) setMentions(value); }).catch(() => { if (!cancelled) setMentions([]); });
    return () => { cancelled = true; };
  }, [entry.id]);

  const withTitles = (refs: unknown) => normalizeRefs(refs).map(ref => ({ ...ref, title: cachedTitle(ref.id) ?? ref.title }));
  // One merged list: incoming links, outgoing links and unlinked mentions,
  // each row tagged with its kind. A target can appear more than once (e.g.
  // linked and also named without a link), so the key carries the kind.
  const related = useMemo(() => {
    if (!graph) return [];
    const tag = (refs: unknown, kind: LinkKind) => withTitles(refs).map(ref => ({ ...ref, kind }));
    return [...tag(graph.in_links, "in"), ...tag(graph.out_links, "out"), ...tag(mentions ?? [], "unlinked")];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graph, mentions]);

  useEffect(() => {
    let cancelled = false;
    const unknown = [...new Set(related.filter(ref => ref.title === ref.id).map(ref => ref.id))];
    void Promise.all(unknown.map(id => resolveTitleCached(id))).then(() => { if (!cancelled && unknown.length) setResolvedTick(tick => tick + 1); });
    return () => { cancelled = true; };
  }, [related]);

  // Context snippets: fetched per source entry. The current entry's own body
  // serves every outgoing row, so it is loaded once.
  useEffect(() => {
    if (!graph) return;
    let cancelled = false;
    setContexts({});
    const sourceIds = [...new Set(related.filter(ref => ref.kind !== "out").map(ref => ref.id))];
    const load = async (id: string) => {
      try {
        const source = await getEntry(id);
        // A deleted or unreadable ref resolves to an empty body: the row
        // stays listed without a context snippet.
        return source?.content ? source : null;
      } catch {
        return null;
      }
    };
    const ours = related.filter(ref => ref.kind === "out");
    void (async () => {
      const [self, ...sources] = await Promise.all([
        ours.length ? getEntry(entry.id).catch(() => null) : Promise.resolve(null),
        ...sourceIds.map(load),
      ]);
      if (cancelled) return;
      const sourceMap = new Map(sourceIds.map((id, index) => [id, sources[index]]));
      const next: Record<string, MentionContext | null> = {};
      ours.forEach(ref => { next[contextKey(ref)] = self?.content ? findMentionContext(self.content, { title: ref.title, id: ref.id, alias: [] }, "out") : null; });
      related.filter(item => item.kind !== "out").forEach(ref => {
        const source = sourceMap.get(ref.id);
        next[contextKey(ref)] = source?.content ? findMentionContext(source.content, entry, ref.kind) : null;
      });
      setContexts(next);
    })();
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graph, mentions, entry]);

  const sortRefs = <T extends WikiLinkRef>(refs: T[]) =>
    refs
      .filter(ref => ref.title.toLocaleLowerCase().includes(filter.toLocaleLowerCase()))
      .sort((a, b) => (descending ? -1 : 1) * a.title.localeCompare(b.title, undefined, { numeric: true }));

  const groups: Array<{ kind: LinkKind; label: string; defaultOpen: boolean; items: Array<WikiLinkRef & { kind: LinkKind }> }> = [
    { kind: "in", label: t("links.kindIn"), defaultOpen: true, items: sortRefs(related.filter(ref => ref.kind === "in")) },
    { kind: "out", label: t("links.kindOut"), defaultOpen: true, items: sortRefs(related.filter(ref => ref.kind === "out")) },
    { kind: "unlinked", label: t("links.kindUnlinked"), defaultOpen: false, items: sortRefs(related.filter(ref => ref.kind === "unlinked")) },
  ];
  const visibleCount = groups.reduce((sum, group) => sum + group.items.length, 0);

  return <div>
    <div className="flex items-center gap-2">
      <h2 className="font-semibold">{t("links.related")}</h2>
      <span className="text-xs text-muted-foreground">{graph ? related.length : ""}</span>
      <div className="ml-auto flex items-center gap-1 text-muted-foreground">
        <button type="button" aria-label={t("links.toggleSortAria")} title={t("links.toggleSort")} className="rounded px-1.5 py-1 hover:bg-accent hover:text-foreground" onClick={() => setDescending(value => !value)}>{descending ? "Z → A" : "A → Z"}</button>
        <button type="button" aria-label={t("links.filterAria")} title={t("links.filterAria")} className="rounded p-1 hover:bg-accent hover:text-foreground" onClick={() => setSearchOpen(value => !value)}><Search className="size-4" /></button>
      </div>
    </div>
    {searchOpen && <Input autoFocus aria-label={t("links.filterPlaceholder")} value={filter} onChange={event => setFilter(event.target.value)} placeholder={t("links.filterPlaceholder")} className="my-2 h-8 text-xs" />}
    {error ? <p className="py-3 text-xs text-destructive">{t("links.loadError")}</p>
      : !graph || mentions === null ? <Loader2 className="my-3 size-4 animate-spin" />
      : visibleCount === 0 ? <p className="py-3 text-xs text-muted-foreground">{filter ? t("links.noMatchSources") : t("links.none")}</p>
      : <div className="mt-2 space-y-2">
          {groups.map(group => (
            <MentionGroup
              key={group.kind}
              label={group.label}
              count={group.items.length}
              defaultOpen={group.defaultOpen}
              forceOpen={Boolean(filter.trim())}
            >
              {group.items.map(ref => (
                <MentionRow
                  key={`${ref.kind}:${ref.id}`}
                  entry={entry}
                  source={ref}
                  kind={ref.kind}
                  context={contexts[contextKey(ref)]}
                  onNavigate={onNavigate}
                />
              ))}
            </MentionGroup>
          ))}
        </div>}
  </div>;
}

function MentionGroup({
  label,
  count,
  defaultOpen,
  forceOpen,
  children,
}: {
  label: string;
  count: number;
  defaultOpen: boolean;
  forceOpen: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  if (count === 0) return null;
  const expanded = forceOpen || open;
  return (
    <div>
      <button
        type="button"
        aria-expanded={expanded}
        className="flex w-full items-center gap-1.5 py-1 text-xs font-medium text-muted-foreground hover:text-foreground"
        onClick={() => setOpen(value => !value)}
      >
        {expanded ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
        <span>{label}</span>
        <span className="text-muted-foreground/80">{count}</span>
      </button>
      {expanded && <div className="space-y-1 pl-2">{children}</div>}
    </div>
  );
}

function contextKey(ref: { id: string; kind: LinkKind }): string {
  return `${ref.kind}\0${ref.id}`;
}

type MentionContext = { lines: string[]; count: number };

/** The entry facts the context matchers read; enough to describe an outgoing target. */
type MentionTarget = Pick<WikiEntry, "id" | "title" | "alias">;

function isLinkToEntry(link: string, entry: MentionTarget): boolean {
  const target = link.split("|")[0].split("#")[0].trim().toLocaleLowerCase();
  return [entry.id, entry.title, ...entry.alias].some(value => value.trim().toLocaleLowerCase() === target);
}

function findMentionContext(content: string, entry: MentionTarget, kind: LinkKind): MentionContext {
  const lines: string[] = [];
  let count = 0;
  // Unlinked mentions name the entry as plain text; linked rows match the
  // `[[...]]` syntax only, so a plain-text hit is not reported as a link.
  const names = [entry.title, ...entry.alias].map(value => value.trim()).filter(Boolean);
  const plain = names.length ? new RegExp(names.map(escapeRegExp).join("|"), "gi") : null;
  for (const line of content.split("\n")) {
    if (kind === "unlinked") {
      if (plain) { const hits = line.match(plain)?.length ?? 0; if (hits) { lines.push(line); count += hits; } }
      continue;
    }
    const matches = Array.from(line.matchAll(/\[\[([^\]]+)\]\]/g)).filter(match => isLinkToEntry(match[1], entry));
    if (matches.length) { lines.push(line); count += matches.length; }
  }
  return { lines, count };
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function MentionRow({ entry, source, kind, context, onNavigate }: { entry: WikiEntry; source: WikiLinkRef & { kind: LinkKind }; kind: LinkKind; context: MentionContext | null | undefined; onNavigate: (id: string, title?: string) => void }) {
  const [open, setOpen] = useState(false);
  const { t } = useTranslation("wiki");
  const target: MentionTarget = kind === "out" ? { id: source.id, title: source.title, alias: [] } : entry;
  // Highlighted token in a snippet: the link syntax for linked rows, the
  // bare name for unlinked mentions.
  const highlight = (line: string) => {
    const names = [target.title, ...target.alias].map(value => value.trim()).filter(Boolean);
    const plain = kind === "unlinked" && names.length ? new RegExp(`(${names.map(escapeRegExp).join("|")})`, "gi") : null;
    return line.split(plain ?? /(\[\[[^\]]+\]\])/g).map((part, partIndex) => {
      if (plain ? partIndex % 2 === 1 : part.startsWith("[[") && part.endsWith("]]")) {
        if (plain || isLinkToEntry(part.slice(2, -2), target)) return <mark key={partIndex} className="rounded-sm bg-yellow-500/30 text-foreground">{part}</mark>;
      }
      return part;
    });
  };
  return <div>
    <div className="flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground">
      <button type="button" aria-label={open ? t("links.collapseOf", { title: source.title }) : t("links.expandOf", { title: source.title })} aria-expanded={open} className="rounded p-1 hover:bg-accent" onClick={() => setOpen(value => !value)}>{open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}</button>
      <button type="button" className="min-w-0 flex-1 truncate py-1 text-left hover:underline" title={source.title} onClick={() => onNavigate(source.id, source.title)}>{source.title}</button>
      {context && context.count > 0 && <span className="px-1 text-xs" aria-label={t("links.mentionCountAria", { title: source.title, count: context.count })}>{context.count}</span>}
      {context === null && <span className="px-1 text-xs" title={t("links.countUnavailableTitle")} aria-label={t("links.countUnavailableAria", { title: source.title })}>—</span>}
    </div>
    {open && <div className="space-y-1 pb-1 pl-1">{context === null ? <p className="px-2 text-xs text-muted-foreground">{t("links.loadSourceError")}</p> : context === undefined ? <Loader2 className="m-2 size-3.5 animate-spin" /> : context.lines.length === 0 ? <p className="px-2 text-xs text-muted-foreground">{t("links.noContext")}</p> : context.lines.map((line, index) => <button key={index} type="button" className="block w-full rounded border px-3 py-2 text-left text-xs leading-relaxed text-muted-foreground hover:bg-accent hover:text-foreground" onClick={() => onNavigate(source.id, source.title)}>{highlight(line)}</button>)}</div>}
  </div>;
}

/**
 * 兼容两种 REST 形状:新 daemon 返回 {id,title}(title 缺省回退 id),
 * 旧 daemon 返回裸 id 字符串数组 —— 旧形状不做归一会让 dock 行空白且
 * 点击失效(ref.title/ref.id 双双 undefined)。行点击始终按 id 路由。
 */
function normalizeRefs(refs: unknown): WikiLinkRef[] {
  if (!Array.isArray(refs)) return [];
  return refs.flatMap((ref): WikiLinkRef[] => {
    if (typeof ref === "string") return [{ id: ref, title: ref }];
    if (ref !== null && typeof ref === "object" && typeof (ref as { id?: unknown }).id === "string") {
      const { id, title } = ref as { id: string; title?: unknown };
      return [{ id, title: typeof title === "string" && title ? title : id }];
    }
    return [];
  });
}

function FilesTab({ entry, onInsert }: { entry: WikiEntry; onInsert: (meta: AttachmentMeta) => void }) {
  const [items, setItems] = useState<AttachmentMeta[] | null>(null);
  const [creatingDemo, setCreatingDemo] = useState(false);
  const [preview, setPreview] = useState<AttachmentMeta | null>(null);
  const [refresh, setRefresh] = useState(0);
  const revision = useWikiRevision();
  const { t } = useTranslation("wiki");
  const fileInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let active = true;
    void listAttachments(entry.id).catch(() => []).then(items => { if (active) setItems(items); });
    return () => { active = false; };
  }, [entry.id, refresh, revision]);
  const reload = () => setRefresh(value => value + 1);

  return (
    <div className="space-y-2 text-xs">
      <input
        ref={fileInput}
        type="file"
        accept="image/*"
        className="hidden"
        onChange={(event) => {
          const file = event.target.files?.[0];
          event.target.value = "";
          if (!file) return;
          void (async () => {
            try {
              await uploadAttachment(entry.id, file);
              toast.success(t("attachments.attached", { name: file.name }));
              reload();
            } catch (error) {
              toast.error((error as Error).message);
            }
          })();
        }}
      />
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="outline" onClick={() => fileInput.current?.click()}>{t("attachments.upload")}</Button>
        <Button size="sm" variant="outline" onClick={() => setCreatingDemo(true)}>{t("demo.create")}</Button>
      </div>
      {items === null ? (
        <Loader2 className="h-4 w-4 animate-spin" />
      ) : items.length === 0 ? (
        <p className="text-muted-foreground">{t("attachments.none")}</p>
      ) : (
        <ul className="grid grid-cols-2 gap-2">
          {items.map((item) => {
            const id = item.attachment_id ?? item.id ?? "";
            return (
              <li key={id} className="rounded-md border p-1.5">
                {item.mime === WIKI_DEMO_MIME
                  ? <Button size="xs" variant="outline" onClick={() => setPreview(item)}>{t("demo.preview")}</Button>
                  : <WikiAttachmentImage entryId={entry.id} attachmentId={id} filename={item.filename} />}
                <button type="button" className="mt-1 underline" onClick={() => onInsert(item)}>{t("attachments.insert")}</button>
                <div className="mt-1 flex items-center justify-between gap-1">
                  <span className="truncate text-[11px]">{item.filename}</span>
                  <button
                    type="button"
                    className="rounded p-0.5 hover:bg-accent"
                    title={t("attachments.detach")}
                    onClick={() =>
                      void (async () => {
                        try {
                          await detachAttachment(entry.id, id);
                          reload();
                        } catch (error) {
                          toast.error((error as Error).message);
                        }
                      })()
                    }
                  >
                    ✕
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {creatingDemo && <DemoEditorDialog entryId={entry.id} onClose={() => setCreatingDemo(false)}
        onSaved={(result, insert) => { reload(); if (insert) onInsert(result.attachment); }} />}
      {preview && <Dialog open onOpenChange={open => { if (!open) setPreview(null); }}>
        <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-5xl">
          <DialogHeader>
            <DialogTitle>{t("demo.preview")}</DialogTitle>
            <DialogDescription className="sr-only">{preview.filename}</DialogDescription>
          </DialogHeader>
          <DemoAttachment title={preview.filename} reference={{
            entryId: entry.id, attachmentId: preview.attachment_id ?? preview.id ?? "",
          }} />
        </DialogContent>
      </Dialog>}
    </div>
  );
}

function HistoryTab({ entry }: { entry: WikiEntry }) {
  const [versions, setVersions] = useState<VersionSummary[] | null>(null);
  const { t } = useTranslation("wiki");

  useEffect(() => {
    setVersions(null);
    void listVersions(entry.id).then(setVersions).catch(() => setVersions([]));
  }, [entry.id]);

  if (versions === null) return <Loader2 className="m-4 h-4 w-4 animate-spin" />;
  if (!versions.length) {
    return <p className="text-xs text-muted-foreground">{t("history.none")}</p>;
  }
  return (
    <ul className="space-y-1 text-xs">
      {versions.map((version) => (
        <li key={version.version} className="flex items-center gap-2 rounded px-1 py-1 hover:bg-accent">
          <span className="font-mono">v{version.version}</span>
          <span className="flex-1 text-muted-foreground">{formatTime(version.created_at)}</span>
          <Button
            size="sm"
            variant="ghost"
            className="h-6 px-2"
            onClick={() =>
              void (async () => {
                try {
                  await restoreVersion(entry.id, version.version);
                  toast.success(t("history.rolledBack", { version: version.version }));
                } catch (error) {
                  toast.error((error as Error).message);
                }
              })()
            }
          >
            {t("history.rollback")}
          </Button>
        </li>
      ))}
    </ul>
  );
}

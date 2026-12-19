import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronRight, Folder, Library, Inbox, Plus, Search, Trash2, X } from "lucide-react";
import type { BibCollection } from "@/types";
import { collectionDescendants, collectionFilter, collectionPath, collectionRows, type CollectionRow } from "./collection-tree-model";
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger } from "@/components/ui/context-menu";
import { Button } from "@/components/ui/button";
import { Dialog as ConfirmDialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { cn } from "@/lib/utils";

export type CollectionAction = { method: "POST" | "PATCH" | "DELETE"; path: string; body?: unknown };
type Dialog = { kind: "create" | "rename" | "move" | "trash" | "erase"; id: string | null };
type Props = {
  collections: BibCollection[];
  selected: string | null;
  total: number;
  onSelect: (id: string | null) => void;
  onAction: (action: CollectionAction) => Promise<void>;
};
const storageKey = "autonomics.collections.expanded.v1";
function readExpanded(): Set<string> {
  try { return new Set(JSON.parse(localStorage.getItem(storageKey) ?? "[]")); } catch { return new Set(); }
}

export function CollectionTree({ collections, selected, total, onSelect, onAction }: Props) {
  const { t } = useTranslation("bibliography");
  const [expanded, setExpanded] = useState(readExpanded);
  const [focused, setFocused] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [name, setName] = useState("");
  const [parent, setParent] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [emptyTrashOpen, setEmptyTrashOpen] = useState(false);
  const [filterDraft, setFilterDraft] = useState("");
  const [filter, setFilter] = useState("");
  const composingFilter = useRef(false);
  const tree = useRef<HTMLDivElement>(null);
  const modal = useRef<HTMLDialogElement>(null);
  const trashNode: BibCollection = { id: "@trash", name: t("collectionTree.trash"), article_ids: [], direct_article_count: collections.filter(c => c.deleted).length, deleted: true };
  // Filtering is view-only: dialogs and drop targets still see every collection.
  const visibility = collectionFilter(collections, filter);
  const visibleIds = visibility?.visible;
  const pool = visibleIds ? collections.filter(c => visibleIds.has(c.id)) : collections;
  const filterExpanded = visibility ? new Set([...expanded, ...visibility.expanded]) : expanded;
  // While filtering, the Trash section only appears when it holds matches, opening automatically.
  const showTrash = !visibility || pool.some(c => c.deleted);
  const trashExpanded = expanded.has("@trash") || Boolean(visibility && pool.some(c => c.deleted));
  const rows = [
    ...collectionRows(pool, filterExpanded),
    ...(showTrash ? [{ collection: trashNode, depth: 1, hasChildren: true } as CollectionRow] : []),
    ...(showTrash && trashExpanded ? collectionRows(pool, filterExpanded, true).map(row => ({ ...row, depth: row.depth + 1 })) : []),
  ];
  const focusId = rows.some(row => row.collection.id === focused) ? focused : rows.some(row => row.collection.id === selected) ? selected : rows[0]?.collection.id;
  const pending = collections.find(c => c.id === dialog?.id);
  const excluded = dialog?.id ? collectionDescendants(collections, dialog.id) : new Set<string>();

  useEffect(() => { try { localStorage.setItem(storageKey, JSON.stringify([...expanded])); } catch { /* preference storage may be unavailable */ } }, [expanded]);
  useEffect(() => {
    if (!selected) return;
    const byId = new Map(collections.map(c => [c.id, c]));
    const ancestors: string[] = [];
    const seen = new Set<string>();
    let current = byId.get(selected);
    while (current?.parent_id && !seen.has(current.parent_id)) {
      seen.add(current.parent_id); ancestors.push(current.parent_id); current = byId.get(current.parent_id);
    }
    if (ancestors.length) setExpanded(prev => new Set([...prev, ...ancestors]));
  }, [selected, collections]);
  useEffect(() => { if (dialog && !modal.current?.open) modal.current?.showModal(); }, [dialog]);

  function toggle(id: string) {
    if (expanded.has(id) && focused && collectionDescendants(collections, id).has(focused)) focus(id);
    setExpanded(prev => { const next = new Set(prev); if (next.has(id)) next.delete(id); else next.add(id); return next; });
  }
  function open(kind: Dialog["kind"], id: string | null) {
    const c = collections.find(c => c.id === id);
    setDialog({ kind, id }); setName(kind === "rename" ? c?.name ?? "" : "");
    setParent(kind === "create" ? id ?? "" : c?.parent_id ?? ""); setError("");
  }
  function focus(id: string) {
    setFocused(id);
    const node = Array.from(tree.current?.querySelectorAll<HTMLElement>("[data-collection-id]") ?? []).find(n => n.dataset.collectionId === id);
    node?.focus();
  }
  function clearFilter() {
    setFilterDraft("");
    setFilter("");
  }
  async function action(input: CollectionAction) {
    setBusy(true); setError("");
    try { await onAction(input); } catch (e) { setError(String(e)); throw e; } finally { setBusy(false); }
  }
  async function submit(event: React.FormEvent) {
    event.preventDefault(); if (!dialog) return;
    const path = `/bib/collections${dialog.kind === "create" ? "" : `/${encodeURIComponent(dialog.id!)}`}`;
    let input: CollectionAction;
    if (dialog.kind === "create") input = { method: "POST", path, body: { name: name.trim(), parent_id: parent || null } };
    else if (dialog.kind === "rename") input = { method: "PATCH", path, body: { name: name.trim() } };
    else if (dialog.kind === "move") input = { method: "PATCH", path, body: { parent_id: parent || null } };
    else input = { method: "DELETE", path: `${path}${dialog.kind === "erase" ? "?permanent=true" : ""}` };
    try { await action(input); modal.current?.close(); setDialog(null); } catch { /* keep the dialog and input */ }
  }
  async function emptyTrash() {
    const trashed = collections.filter(c => c.deleted);
    const ids = new Set(trashed.map(c => c.id));
    const roots = trashed.filter(c => !c.parent_id || !ids.has(c.parent_id));
    if (!roots.length) return;
    setBusy(true); setError("");
    try {
      for (const root of roots) await onAction({ method: "DELETE", path: `/bib/collections/${encodeURIComponent(root.id)}?permanent=true` });
      setEmptyTrashOpen(false);
    } catch (e) { setError(t("collectionTree.emptyTrashError", { error: String(e) })); }
    finally { setBusy(false); }
  }
  async function drop(event: React.DragEvent, parentId: string | null) {
    event.preventDefault(); event.stopPropagation();
    const id = event.dataTransfer.getData("application/x-autonomics-collection");
    if (id && !collectionDescendants(collections, id).has(parentId ?? "")) {
      try { await action({ method: "PATCH", path: `/bib/collections/${encodeURIComponent(id)}`, body: { parent_id: parentId } });
        if (parentId) setExpanded(prev => new Set([...prev, parentId]));
      } catch { /* error is visible */ }
    }
    const articleId = event.dataTransfer.getData("application/x-autonomics-article");
    if (articleId && parentId) try { await action({ method: "POST", path: `/bib/collections/${encodeURIComponent(parentId)}/articles`, body: { article_id: articleId } }); } catch { /* error is visible */ }
  }
  return <>
    <div className="flex h-9 shrink-0 items-center gap-1 border-b px-3">
      <div className="relative min-w-0 flex-1">
        <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          aria-label={t("collectionTree.filterAria")}
          placeholder={t("collectionTree.filterPlaceholder")}
          value={filterDraft}
          className="h-7 pl-7 pr-6 text-xs"
          onChange={event => {
            const value = event.currentTarget.value;
            setFilterDraft(value);
            if (!composingFilter.current) setFilter(value);
          }}
          onCompositionStart={() => { composingFilter.current = true; }}
          onCompositionEnd={event => {
            composingFilter.current = false;
            setFilterDraft(event.currentTarget.value);
            setFilter(event.currentTarget.value);
          }}
          onKeyDown={event => {
            if (composingFilter.current || event.nativeEvent.isComposing) return;
            if (event.key === "Escape") clearFilter();
            if (event.key === "ArrowDown" && rows[0]) { event.preventDefault(); focus(rows[0].collection.id); }
          }}
        />
        {filterDraft && <button type="button" tabIndex={-1} aria-label={t("collectionTree.clearFilterAria")} className="absolute top-1/2 right-1 flex size-5 -translate-y-1/2 items-center justify-center rounded text-muted-foreground hover:text-foreground" onClick={clearFilter}><X className="size-3" /></button>}
      </div>
      <Button size="icon-xs" variant="ghost" aria-label={t("collectionTree.newCollection")} onClick={() => open("create", null)}><Plus /></Button>
    </div>
    <div className="p-1.5">
    <button type="button" className={cn("flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs", !selected && "bg-accent")} onClick={() => onSelect(null)} onDragOver={e => e.preventDefault()} onDrop={e => void drop(e, null)}><Library className="size-4" />{t("collectionTree.allArticles")}<span className="ml-auto">{total}</span></button>
    <button type="button" className={cn("flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs", selected === "@unfiled" && "bg-accent")} onClick={() => onSelect("@unfiled")}><Inbox className="size-4" />{t("collectionTree.unfiled")}</button>
    <div ref={tree} role="tree" aria-label={t("collectionTree.treeAria")} className="py-1">
      {rows.map(({ collection: c, depth, hasChildren }, index) => c.id === "@trash" ? <ContextMenu key={c.id}><ContextMenuTrigger render={<div />}><div role="treeitem" data-collection-id={c.id} aria-label={t("collectionTree.trash")} aria-level={1} aria-expanded={expanded.has(c.id)} tabIndex={focusId === c.id ? 0 : -1} onFocus={() => setFocused(c.id)} onKeyDown={event => { if (["Enter", " ", "ArrowRight", "ArrowLeft"].includes(event.key)) { event.preventDefault(); toggle(c.id); } }}><button type="button" className="mt-2 flex w-full items-center gap-2 border-t px-2 py-2 text-left text-xs" aria-label={t("collectionTree.toggleTrashAria")} onClick={() => toggle(c.id)}>{expanded.has(c.id) ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}<Trash2 className="size-3.5" />{t("collectionTree.trash")}<span className="ml-auto">{c.direct_article_count}</span></button></div></ContextMenuTrigger><ContextMenuContent><ContextMenuItem variant="destructive" disabled={busy || !c.direct_article_count} onClick={() => { setError(""); setEmptyTrashOpen(true); }}>{t("collectionTree.emptyTrash")}</ContextMenuItem></ContextMenuContent></ContextMenu> : <ContextMenu key={c.id}>
        <ContextMenuTrigger render={<div />}>
          <div role="treeitem" data-collection-id={c.id} aria-label={c.name} aria-level={depth} aria-selected={selected === c.id} aria-expanded={hasChildren ? expanded.has(c.id) : undefined}
            tabIndex={focusId === c.id ? 0 : -1}
            className={cn("flex min-h-8 cursor-default items-center gap-1 rounded pr-2 text-xs outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring", selected === c.id && "bg-accent", c.deleted && "text-muted-foreground")}
            style={{ paddingLeft: `${(depth - 1) * 16 + 4}px` }}
            onFocus={() => setFocused(c.id)} onClick={() => { if (!c.deleted) onSelect(c.id); }}
            onKeyDown={e => {
              let target: string | undefined;
              if (e.key === "ArrowDown") target = rows[index + 1]?.collection.id;
              if (e.key === "ArrowUp") target = rows[index - 1]?.collection.id;
              if (e.key === "Home") target = rows[0]?.collection.id;
              if (e.key === "End") target = rows.at(-1)?.collection.id;
              if (e.key === "ArrowRight") { if (hasChildren && !expanded.has(c.id)) toggle(c.id); else if (hasChildren) target = rows[index + 1]?.collection.id; }
              if (e.key === "ArrowLeft") { if (expanded.has(c.id)) toggle(c.id); else target = c.parent_id ?? undefined; }
              if (e.key === "Enter" && !c.deleted) onSelect(c.id);
              if (e.key === "F2" && !c.deleted) open("rename", c.id);
              if (e.key === "Delete") open(c.deleted ? "erase" : "trash", c.id);
              if (["ArrowDown", "ArrowUp", "ArrowRight", "ArrowLeft", "Home", "End", "F2", "Delete"].includes(e.key)) e.preventDefault();
              if (target) focus(target);
            }}
            draggable={!c.deleted} onDragStart={e => { e.dataTransfer.setData("application/x-autonomics-collection", c.id); e.dataTransfer.effectAllowed = "move"; }}
            onDragOver={e => { if (!c.deleted) e.preventDefault(); }} onDrop={e => { if (!c.deleted) void drop(e, c.id); }}>
            <button type="button" tabIndex={-1} aria-label={t("collectionTree.toggleAria", { action: expanded.has(c.id) ? t("collectionTree.collapse") : t("collectionTree.expand"), name: c.name })} className="flex size-5 shrink-0 items-center justify-center" onClick={e => { e.stopPropagation(); if (hasChildren) toggle(c.id); }}>{hasChildren ? expanded.has(c.id) ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" /> : null}</button>
            {c.deleted ? <Trash2 className="size-3.5 shrink-0" /> : <Folder className="size-3.5 shrink-0" />}<span className="truncate" title={collectionPath(collections, c.id)}>{c.name}</span><span className="ml-auto text-muted-foreground">{c.direct_article_count ?? c.article_ids?.length ?? 0}</span>
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent>
          {c.deleted ? <><ContextMenuItem disabled={busy} onClick={() => void action({ method: "POST", path: `/bib/collections/${encodeURIComponent(c.id)}/restore` }).catch(() => {})}>{t("collectionTree.restoreCollection")}</ContextMenuItem><ContextMenuItem onClick={() => open("erase", c.id)}>{t("collectionTree.deletePermanently")}</ContextMenuItem></> : <>
            <ContextMenuItem onClick={() => open("create", c.id)}>{t("collectionTree.newSubcollection")}</ContextMenuItem>
            <ContextMenuItem onClick={() => open("rename", c.id)}>{t("collectionTree.renameCollection")}</ContextMenuItem>
            <ContextMenuItem onClick={() => open("move", c.id)}>{t("collectionTree.moveCollection")}</ContextMenuItem>
            <ContextMenuSeparator /><ContextMenuItem onClick={() => open("trash", c.id)}>{t("collectionTree.moveToTrash")}</ContextMenuItem>
          </>}
        </ContextMenuContent>
      </ContextMenu>)}
      {visibility && !pool.length && <p className="px-2 py-1 text-xs text-muted-foreground">{t("collectionTree.noMatching")}</p>}
    </div>
      </div>

    <ConfirmDialog open={emptyTrashOpen} onOpenChange={(open) => { if (!busy) setEmptyTrashOpen(open); }}>
      <DialogContent role="alertdialog" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("collectionTree.emptyTrashTitle")}</DialogTitle>
          <DialogDescription>{t("collectionTree.emptyTrashDescription", { count: collections.filter(c => c.deleted).length })}</DialogDescription>
        </DialogHeader>
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={() => setEmptyTrashOpen(false)}>{t("collectionTree.cancel")}</Button>
          <Button variant="destructive" disabled={busy} onClick={() => void emptyTrash()}>{busy ? t("collectionTree.deleting") : t("collectionTree.emptyTrash")}</Button>
        </DialogFooter>
      </DialogContent>
    </ConfirmDialog>
    {error && !dialog && !emptyTrashOpen && <p role="alert" className="p-2 text-xs text-destructive">{error}</p>}
    {dialog && <dialog ref={modal} aria-labelledby="collection-dialog-title" onCancel={e => { if (busy) e.preventDefault(); else setDialog(null); }} className="fixed inset-0 m-auto w-[min(90vw,420px)] rounded-lg border bg-card p-5 text-foreground shadow-xl backdrop:bg-[var(--scrim)]">
      <form onSubmit={submit} className="space-y-4">
        <h2 id="collection-dialog-title" className="font-semibold">{
          dialog.kind === "create" ? t("collectionTree.dialogCreate")
          : dialog.kind === "rename" ? t("collectionTree.dialogRename")
          : dialog.kind === "move" ? t("collectionTree.dialogMove")
          : dialog.kind === "trash" ? t("collectionTree.dialogTrash")
          : t("collectionTree.dialogErase")}</h2>
        {(dialog.kind === "create" || dialog.kind === "rename") && <label className="block text-sm">{t("collectionTree.nameLabel")}<Input autoFocus value={name} onChange={e => setName(e.target.value)} required /></label>}
        {(dialog.kind === "create" || dialog.kind === "move") && <label className="block text-sm">{t("collectionTree.parentLabel")}<Select items={[{ value: "", label: t("collectionTree.libraryRoot") }, ...collections.filter(c => !c.deleted && (dialog.kind === "create" || !excluded.has(c.id))).map(c => ({ value: c.id, label: collectionPath(collections, c.id) }))]} value={parent} onValueChange={next => next !== null && setParent(next)}>
            <SelectTrigger autoFocus={dialog.kind === "move"} className="mt-1 w-full" aria-label={t("collectionTree.parentLabel")}><SelectValue placeholder={t("collectionTree.libraryRoot")} /></SelectTrigger>
            <SelectContent className="max-w-(--available-width)"><SelectItem value="">{t("collectionTree.libraryRoot")}</SelectItem>{collections.filter(c => !c.deleted && (dialog.kind === "create" || !excluded.has(c.id))).map(c => <SelectItem key={c.id} value={c.id} className="whitespace-normal break-words">{collectionPath(collections, c.id)}</SelectItem>)}</SelectContent>
          </Select></label>}
        {(dialog.kind === "trash" || dialog.kind === "erase") && <p className="text-sm">{t("collectionTree.consequence", { name: pending?.name, count: Math.max(0, excluded.size - 1), action: dialog.kind === "erase" ? t("collectionTree.permanentlyDeleted") : t("collectionTree.movedToTrash") })}</p>}
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
        <div className="flex justify-end gap-2"><Button type="button" variant="outline" disabled={busy} onClick={() => { modal.current?.close(); setDialog(null); }}>{t("collectionTree.cancel")}</Button><Button type="submit" disabled={busy || ((dialog.kind === "create" || dialog.kind === "rename") && !name.trim())}>{busy ? t("collectionTree.saving") : dialog.kind === "trash" ? t("collectionTree.moveToTrash") : dialog.kind === "erase" ? t("collectionTree.deletePermanently") : t("collectionTree.save")}</Button></div>
      </form>
    </dialog>}
  </>;
}

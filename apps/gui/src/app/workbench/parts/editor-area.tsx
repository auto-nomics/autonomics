/** Editor grid with stable portal hosts, so moving panes keeps editor state. */

import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { createPortal } from "react-dom";
import { editorDrag, setEditorDrag, useEditorDrag } from "../editor-drag";
import { useWorkbenchRuntime } from "../runtime-context";
import { BookOpen, Library, Settings } from "lucide-react";
import { cn } from "@/lib/utils";
import i18n from "@/i18n";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { SidebarHostActiveContext } from "@/components/ui/container-sidebar";
import { useIsMobile } from "@/hooks/use-mobile";
import type { Layout } from "react-resizable-panels";
import { editorKind } from "../editor-registry";
import { openPalette } from "../command-registry";
import {
  clearEditorSelection, clearSelectionAssistant, publishSelectionAssistant, renderedTextOffset,
  selectionRangeAnchor, selectionResource, setEditorSelection, setEditorSelectionPreserved,
} from "@/features/context";
import { clearEditorTitleOverride, createEditorTabApi, EditorTabProvider, resolveEditorTitle } from "../editor-tab-api";
import {
  openEditor,
  moveEditor,
  setEditorLayoutRatio,
  setActiveGroup,
  getGroup,
  allGroups,
  getWorkbenchState,
  splitEditorAt,
  useWorkbenchState,
  type EditorGroup,
  type EditorRef,
  type GroupId,
} from "../workbench-store";
import { EditorTabs } from "./editor-tabs";
import type { EditorLayout, DropDirection } from "../editor-layout";

function EditorBody(props: { editor: EditorRef; active: boolean }) {
  const kind = editorKind(props.editor.kind);
  const tab = useMemo(() => createEditorTabApi(props.editor, props.active), [props.editor.id, props.editor.kind, props.active]);
  if (!kind) return null;
  const Body = kind.body;
  const keepAlive = kind.mount === "keep-alive";
  const active = props.active;
  // Keep-alive bodies stay mounted; occlusion mode decides how they hide.
  // "display" (hidden attribute) unmounts layout; "visibility" keeps the
  // subtree laid out so scroll positions / canvas state survive switches.
  const occluded = keepAlive && kind.hideMode === "visibility" && !active;
  const displayHidden = keepAlive && kind.hideMode !== "visibility" ? !active : undefined;
  return (
    <div
      hidden={displayHidden}
      aria-hidden={keepAlive && !active ? true : undefined}
      inert={occluded || undefined}
      className={cn(
        "absolute inset-0 flex min-h-0 min-w-0 flex-col",
        occluded && "editor-body-occluded",
        keepAlive && !active && kind.hideMode !== "visibility" && "pointer-events-none",
      )}
    >
      <EditorTabProvider value={tab}>
        <SidebarHostActiveContext.Provider value={active}>
          <Body editor={props.editor} tab={tab} />
        </SidebarHostActiveContext.Provider>
      </EditorTabProvider>
    </div>
  );
}

function EditorEmptyState() {
  const { t } = useTranslation("workbench");
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-4 p-8 text-center">
      <div className="text-sm text-muted-foreground">
        {t("editorArea.emptyPre")}
        <button
          type="button"
          onClick={() => openPalette("all")}
          className="mx-0.5 inline-flex items-center rounded border bg-muted px-1.5 py-0.5 font-mono text-[11px] text-foreground transition-colors hover:bg-accent"
        >
          Ctrl K
        </button>
        {t("editorArea.emptyPost")}
      </div>
      <div className="flex gap-2">
        <button
          type="button"
          className="flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs hover:bg-accent"
          onClick={() => openEditor({ kind: "bibliography" })}
        >
          <Library className="size-3.5" />{t("editorArea.library")}
        </button>
        <button
          type="button"
          className="flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs hover:bg-accent"
          onClick={() => openEditor({ kind: "wiki" })}
        >
          <BookOpen className="size-3.5" />{t("editorArea.wiki")}
        </button>
        <button
          type="button"
          className="flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs hover:bg-accent"
          onClick={() => openEditor({ kind: "config" })}
        >
          <Settings className="size-3.5" />{t("editorArea.settings")}
        </button>
      </div>
    </div>
  );
}

/** One group pane: tab strip + the zone hosting every keep-alive body of
 *  the group (hidden unless active) plus the active ephemeral body. */
type ScrollPosition = { element: HTMLElement; top: number; left: number };
type HostRegistry = { zones: Map<GroupId, HTMLDivElement>; hosts: Map<string, HTMLDivElement>; scrollPositions: Map<string, ScrollPosition[]> };
function captureScroll(host: HTMLDivElement): ScrollPosition[] {
  return Array.from(host.querySelectorAll<HTMLElement>('[data-slot="scroll-area-viewport"]'), element => ({ element, top: element.scrollTop, left: element.scrollLeft }));
}
/** Reparenting an element can reset descendant scroll offsets in browsers. */
function placeHost(zone: HTMLDivElement, host: HTMLDivElement, id: string, registry: HostRegistry) {
  if (host.parentElement === zone) return;
  const positions = registry.scrollPositions.get(id) ?? captureScroll(host);
  registry.scrollPositions.delete(id);
  zone.appendChild(host);
  for (const { element, top, left } of positions) { element.scrollTop = top; element.scrollLeft = left; }
}
function EditorGroupPane(props: { groupId: GroupId; group: EditorGroup; registry: HostRegistry }) {
  const dragging = useEditorDrag();
  const [dropZone, setDropZone] = useState<"center" | DropDirection | null>(null);
  const runtime = useWorkbenchRuntime();
  const workbench = useWorkbenchState();
  const mobile = useIsMobile();
  const setZone = useCallback((node: HTMLDivElement | null) => {
    if (!node) { props.registry.zones.delete(props.groupId); return; }
    props.registry.zones.set(props.groupId, node);
    const group = getGroup(getWorkbenchState().groups, props.groupId);
    for (const editor of group?.editors ?? []) {
      const host = props.registry.hosts.get(editor.id);
      if (host) placeHost(node, host, editor.id, props.registry);
    }
  }, [props.groupId, props.registry]);
  useLayoutEffect(() => {
    const zone = props.registry.zones.get(props.groupId);
    return () => {
      for (const [id, host] of props.registry.hosts) {
        if (host.parentElement === zone) props.registry.scrollPositions.set(id, captureScroll(host));
      }
    };
  }, [props.groupId, props.registry]);
  const activeId = props.group.activeId;
  const activeEditor = props.group.editors.find((editor) => editor.id === activeId) ?? null;
  const activateGroup = () => {
    if (getWorkbenchState().groups.active === props.groupId) return;
    setActiveGroup(props.groupId);
    if (activeEditor?.kind === "agent") runtime.selectAgent(String(activeEditor.params.path ?? ""));
  };
  return (
    <div className="flex h-full min-h-0 min-w-0 flex-1 flex-col" data-editor-group={props.groupId} onPointerDownCapture={activateGroup} onFocusCapture={activateGroup}>
      {!mobile && <EditorTabs groupId={props.groupId} group={props.group} />}
      <div
        className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
        ref={setZone}
        data-editor-zone={props.groupId}
        onDragOver={(event) => {
          if (!editorDrag) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = "move";
          const rect = event.currentTarget.getBoundingClientRect();
          const x = (event.clientX - rect.left) / rect.width, y = (event.clientY - rect.top) / rect.height;
          const nearest = Math.min(x, 1 - x, y, 1 - y);
          setDropZone(nearest >= 0.25 ? "center" : nearest === x ? "left" : nearest === 1 - x ? "right" : nearest === y ? "top" : "bottom");
        }}
        onDragLeave={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropZone(null); }}
        onDrop={(event) => {
          if (!editorDrag) return;
          event.preventDefault();
          const dragged = getGroup(workbench.groups, editorDrag.groupId)?.editors.find((item) => item.id === editorDrag!.id);
          if (dropZone && dropZone !== "center") splitEditorAt(editorDrag.groupId, editorDrag.id, props.groupId, dropZone);
          else moveEditor(editorDrag.groupId, editorDrag.id, props.groupId, props.group.editors.length);
          if (dragged?.kind === "agent") runtime.selectAgent(String(dragged.params.path ?? ""));
          setEditorDrag(null);
          setDropZone(null);
        }}
      >
        {dragging && <div aria-hidden className="absolute inset-0 z-10" />}
        {dropZone && <div aria-hidden className={cn("pointer-events-none absolute z-20 border-2 border-primary bg-primary/15", dropZone === "right" ? "inset-y-0 right-0 w-1/2" : dropZone === "left" ? "inset-y-0 left-0 w-1/2" : dropZone === "top" ? "inset-x-0 top-0 h-1/2" : dropZone === "bottom" ? "inset-x-0 bottom-0 h-1/2" : "inset-0")} />}
        {!activeEditor && <EditorEmptyState />}
      </div>
    </div>
  );
}

function LayoutNode({ node, path, registry }: { node: EditorLayout; path: string; registry: HostRegistry }) {
  const state = useWorkbenchState();
  if ("group" in node) {
    const group = getGroup(state.groups, node.group);
    return group ? <EditorGroupPane groupId={node.group} group={group} registry={registry} /> : null;
  }
  const first = `layout-${path || "root"}-first`, second = `layout-${path || "root"}-second`;
  const initial: Layout = { [first]: node.ratio, [second]: 100 - node.ratio };
  return <ResizablePanelGroup orientation={node.axis} defaultLayout={initial} onLayoutChanged={layout => {
    const ratio = layout[first];
    if (typeof ratio === "number" && Math.abs(ratio - node.ratio) > 0.1) setEditorLayoutRatio(path, ratio);
  }} className="min-h-0 min-w-0 flex-1">
    <ResizablePanel id={first} minSize="15%" className="flex min-h-0 min-w-0"><LayoutNode node={node.first} path={`${path}0`} registry={registry} /></ResizablePanel>
    <ResizableHandle aria-label={node.axis === "horizontal" ? i18n.t("workbench:editorArea.resizeSplitWidth") : i18n.t("workbench:editorArea.resizeSplitHeight")} className={node.axis === "vertical" ? "h-px w-full after:-inset-x-2 after:-top-1 after:h-2.5 after:w-auto" : undefined} />
    <ResizablePanel id={second} minSize="15%" className="flex min-h-0 min-w-0"><LayoutNode node={node.second} path={`${path}1`} registry={registry} /></ResizablePanel>
  </ResizablePanelGroup>;
}
/** The portal target is stable even when its DOM host moves between panes. */
function EditorHost({ editor, groupId, active, registry }: { editor: EditorRef; groupId: GroupId; active: boolean; registry: HostRegistry }) {
  const runtime = useWorkbenchRuntime();
  const [host] = useState(() => {
    const element = document.createElement("div");
    element.className = "absolute inset-0 min-h-0 min-w-0";
    return element;
  });
  useLayoutEffect(() => {
    registry.hosts.set(editor.id, host);
    const zone = registry.zones.get(groupId);
    if (zone) placeHost(zone, host, editor.id, registry);
    host.style.pointerEvents = active ? "" : "none";
  }, [groupId, host, registry, active, editor.id]);
  useLayoutEffect(() => {
    const focusGroup = () => {
      if (getWorkbenchState().groups.active === groupId) return;
      setActiveGroup(groupId);
      const group = getGroup(getWorkbenchState().groups, groupId);
      const selected = group?.editors.find(item => item.id === group.activeId);
      if (selected?.kind === "agent") runtime.selectAgent(String(selected.params.path ?? ""));
    };
    host.addEventListener("pointerdown", focusGroup, true);
    host.addEventListener("focusin", focusGroup, true);
    return () => { host.removeEventListener("pointerdown", focusGroup, true); host.removeEventListener("focusin", focusGroup, true); };
  }, [groupId, host, runtime]);
  // Manage text selection at the tab-container level so clicking outside this
  // tab preserves the selection highlight instead of destroying it.
  // For agent tabs, selections inside message content are preserved even when
  // the user clicks into the composer input or toolbar.
  useLayoutEffect(() => {
    const isEditableTarget = (node: Node | null): boolean => {
      const el = node instanceof Element ? node : node?.parentElement ?? null;
      return Boolean(el?.closest('textarea, input, [contenteditable="true"], [data-agent-context-binding]'));
    };
    const isModelSelectionTarget = (node: Node) => {
      const el = node instanceof Element ? node : node.parentElement;
      return Boolean(el?.closest("[data-editor-model-selection]"));
    };
    let pointerInsideContent = false;
    const onGlobalPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      const inHost = Boolean(target && host.contains(target));
      pointerInsideContent = inHost && !(editor.kind === "agent" && isEditableTarget(target));
      if (!pointerInsideContent) {
        setEditorSelectionPreserved(editor.id, true);
      }
    };
    const onSelectionChange = () => {
      const sel = window.getSelection();
      if (!sel || sel.rangeCount === 0) {
        if (pointerInsideContent) clearSelectionAssistant(host);
        if (pointerInsideContent || (host.contains(document.activeElement) && !(editor.kind === "agent" && isEditableTarget(document.activeElement)))) {
          clearEditorSelection(editor.id, true);
        } else {
          setEditorSelectionPreserved(editor.id, true);
        }
        return;
      }
      const range = sel.getRangeAt(0);
      const inside = host.contains(range.startContainer) && host.contains(range.endContainer);
      if (inside && (isModelSelectionTarget(range.startContainer) || isModelSelectionTarget(range.endContainer))) return;
      if (!inside || (editor.kind === "agent" && (isEditableTarget(range.startContainer) || isEditableTarget(range.endContainer)))) {
        if (pointerInsideContent) clearSelectionAssistant(host);
        setEditorSelectionPreserved(editor.id, true);
        return;
      }
      if (sel.isCollapsed) {
        if (pointerInsideContent) clearSelectionAssistant(host);
        if (pointerInsideContent) {
          clearEditorSelection(editor.id, true);
        }
        return;
      }
      const text = sel.toString();
      if (!text.trim()) {
        if (pointerInsideContent) clearSelectionAssistant(host);
        if (pointerInsideContent) {
          clearEditorSelection(editor.id, true);
        }
        return;
      }
      const element = (node: Node) => node instanceof Element ? node : node.parentElement;
      const start = element(range.startContainer);
      const end = element(range.endContainer);
      const sourceRoot = start?.closest<HTMLElement>("[data-context-location]");
      const root = sourceRoot?.contains(range.endContainer) ? sourceRoot : host;
      const source = root.dataset.contextLocation ? JSON.parse(root.dataset.contextLocation) : {
        uri: `workbench:${editor.id}`, editorKind: editor.kind,
        ...Object.fromEntries(["path", "entryId", "articleId", "attachmentKey", "workspaceId", "sessionId"]
          .filter(key => typeof editor.params[key] === "string").map(key => [key, editor.params[key]])),
      };
      const point = (el: Element | null) => ({
        cellId: el?.closest<HTMLElement>("[data-cell-id]")?.dataset.cellId,
        row: el?.closest<HTMLElement>("[data-context-row]")?.dataset.contextRow,
        column: el?.closest<HTMLElement>("[data-context-column]")?.dataset.contextColumn,
        gridRow: el?.closest("[aria-rowindex]")?.getAttribute("aria-rowindex") ?? undefined,
        gridColumn: el?.closest("[aria-colindex]")?.getAttribute("aria-colindex") ?? undefined,
      });
      const snapshot = range.cloneRange();
      const location = {
        ...source,
        renderedStart: renderedTextOffset(root, range.startContainer, range.startOffset),
        renderedEnd: renderedTextOffset(root, range.endContainer, range.endOffset),
        start: point(start), end: point(end),
      };
      const title = resolveEditorTitle(editor);
      setEditorSelection({
        source: source.uri,
        location,
        editorId: editor.id,
        editorKind: editor.kind,
        editorTitle: title,
        text,
        range: snapshot,
      });
      const hasOwnToolbar = (element: Element | null) => element?.closest("[data-selection-assistant-native]");
      if (editor.kind !== "agent" && editor.kind !== "acp-session" &&
        !isEditableTarget(start) && !isEditableTarget(end) && !hasOwnToolbar(start) && !hasOwnToolbar(end)) {
        publishSelectionAssistant({
          owner: host,
          resource: selectionResource({ title, source: source.uri, location }, text),
          anchor: () => selectionRangeAnchor(snapshot),
        });
      }
    };
    document.addEventListener("pointerdown", onGlobalPointerDown, true);
    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      document.removeEventListener("pointerdown", onGlobalPointerDown, true);
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [editor, host]);
  useLayoutEffect(() => () => { clearEditorSelection(editor.id); clearSelectionAssistant(host); clearEditorTitleOverride(editor.id); host.remove(); registry.hosts.delete(editor.id); registry.scrollPositions.delete(editor.id); }, [host, editor.id, registry]);
  const kind = editorKind(editor.kind);
  if (!kind || (kind.mount === "ephemeral" && !active)) return null;
  return createPortal(<EditorBody editor={editor} active={active} />, host);
}
export function EditorArea() {
  const state = useWorkbenchState();
  const mobile = useIsMobile();
  const registry = useRef<HostRegistry>({ zones: new Map(), hosts: new Map(), scrollPositions: new Map() }).current;
  const editors = allGroups(state.groups).flatMap(([groupId, group]) => group.editors.map(editor => ({ editor, groupId, active: editor.id === group.activeId })));
  // Phones show one pane at a time (the active group), like VS Code's and
  // Obsidian's mobile layouts; splits persist and return on wider screens.
  const activeGroup = getGroup(state.groups, state.groups.active) ? state.groups.active : "main";
  const layout: EditorLayout = mobile ? { group: activeGroup } : state.editorLayout;
  return <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background">
    <LayoutNode node={layout} path="" registry={registry} />
    {editors.map(item => <EditorHost key={item.editor.id} {...item} registry={registry} />)}
  </div>;
}

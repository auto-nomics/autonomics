import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { LoaderCircle, PencilLine, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import type { SelectionIntent } from "@/features/acp";
import {
  clearSelectionAssistant, takeSelectionAssistantRequest, useSelectionAssistantSource,
  type SelectionAssistantSource,
} from "@/features/context";
import { cn } from "@/lib/utils";
import { SelectionConversation } from "./selection-conversation";

type Operation = {
  id: number;
  source: SelectionAssistantSource;
  intent: SelectionIntent;
};

function SelectionFrame({ source, compact, describedBy, children }: {
  source: SelectionAssistantSource;
  compact: boolean;
  describedBy: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const pane = source.owner.closest<HTMLElement>("[data-editor-group]");
    let frame = 0;
    const place = () => {
      const anchor = source.anchor(compact);
      const paneRect = pane?.getBoundingClientRect();
      const view = window.visualViewport;
      const viewLeft = view?.offsetLeft ?? 0;
      const viewTop = view?.offsetTop ?? 0;
      const left = Math.max(viewLeft, paneRect?.left ?? 0) + 6;
      const top = Math.max(viewTop, paneRect?.top ?? 0) + 6;
      const right = Math.min(viewLeft + (view?.width ?? window.innerWidth), paneRect?.right ?? Infinity) - 6;
      const bottom = Math.min(viewTop + (view?.height ?? window.innerHeight), paneRect?.bottom ?? Infinity) - 6;
      if (!anchor || !source.owner.getClientRects().length || right <= left || bottom <= top ||
        (compact && (anchor.bottom < top || anchor.top > bottom || anchor.right < left || anchor.left > right))) {
        element.style.visibility = "hidden";
        return;
      }
      element.style.maxWidth = Math.max(0, right - left) + "px";
      element.style.maxHeight = Math.max(0, bottom - top) + "px";
      const x = Math.min(right - element.offsetWidth, anchor.left);
      const y = anchor.bottom + 6 + element.offsetHeight <= bottom ? anchor.bottom + 6 : anchor.top - 6 - element.offsetHeight;
      element.style.left = Math.max(left, x) + "px";
      element.style.top = Math.max(top, Math.min(y, bottom - element.offsetHeight)) + "px";
      element.style.visibility = "visible";
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(place);
    };
    const observer = new ResizeObserver(schedule);
    observer.observe(element);
    observer.observe(source.owner);
    if (pane) observer.observe(pane);
    window.addEventListener("scroll", schedule, true);
    window.addEventListener("resize", schedule);
    window.visualViewport?.addEventListener("resize", schedule);
    window.visualViewport?.addEventListener("scroll", schedule);
    place();
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("scroll", schedule, true);
      window.removeEventListener("resize", schedule);
      window.visualViewport?.removeEventListener("resize", schedule);
      window.visualViewport?.removeEventListener("scroll", schedule);
    };
  }, [compact, source]);
  return <div ref={ref} data-selection-assistant={compact ? "toolbar" : "popup"} role={compact ? "toolbar" : "dialog"}
    aria-label={describedBy} style={{ visibility: "hidden" }}
    onMouseDown={event => { if (compact) event.preventDefault(); }}
    className={cn("fixed z-[64] overflow-hidden rounded-lg border bg-popover text-popover-foreground shadow-lg",
      compact ? "flex gap-1 p-1" : "flex w-[420px] flex-col")}>
    {children}
  </div>;
}

function OperationView({ operation, active, onOpen, onFold, onDiscard, onIntentChange }: {
  operation: Operation;
  active: boolean;
  onOpen: () => void;
  onFold: () => void;
  onDiscard: () => void;
  onIntentChange: (mode: SelectionIntent) => void;
}) {
  const { t } = useTranslation("context");
  const [status, setStatus] = useState<"idle" | "running" | "result">("idle");
  // This component owns the request even while the popup is collapsed. The
  // conversation stays mounted, while the positioning frame tracks the anchor.
  return <>
    {!active && <SelectionFrame source={operation.source} compact describedBy={t("assistant.title")}>
      <Button size="xs" variant="ghost" aria-label={t("assistant.resume")} onClick={onOpen}>
        {status === "running" ? <LoaderCircle className="motion-safe:animate-spin" /> : <Sparkles />}
        {t(status === "running" ? "assistant.working" : status === "result" ? "assistant.viewResult" : "assistant.resume")}
      </Button>
    </SelectionFrame>}
    <div hidden={!active}>
      <SelectionFrame source={operation.source} compact={false} describedBy={t("assistant.title")}>
        <SelectionConversation source={operation.source} intent={operation.intent} visible={active}
          onStatus={setStatus} onFold={onFold} onDiscard={onDiscard} onIntentChange={onIntentChange} />
      </SelectionFrame>
    </div>
  </>;
}

export function SelectionAssistant({ viewKey }: { viewKey: string }) {
  const { t } = useTranslation("context");
  const { source, request } = useSelectionAssistantSource();
  const [ready, setReady] = useState<SelectionAssistantSource | null>(null);
  const [operations, setOperations] = useState<Operation[]>([]);
  const [active, setActive] = useState<number | null>(null);
  const [holding, setHolding] = useState(false);
  const next = useRef(1);
  const lastView = useRef(viewKey);

  const open = useCallback((source: SelectionAssistantSource, intent: SelectionIntent) => {
    const existing = operations.find(item => item.source.owner === source.owner);
    if (existing) {
      setActive(existing.id);
      return;
    }
    const id = next.current++;
    setOperations(items => [...items.filter(item => item.source.owner.isConnected), { id, source, intent }]);
    setActive(id);
  }, [operations]);
  useLayoutEffect(() => {
    if (!request) return;
    takeSelectionAssistantRequest(request);
    if (request.source.owner.isConnected) open(request.source, request.intent);
  }, [open, request]);

  useEffect(() => {
    if (lastView.current !== viewKey) {
      lastView.current = viewKey;
      setActive(null);
      setReady(null);
      setOperations(items => items.filter(item => item.source.owner.isConnected));
    }
  }, [viewKey]);

  useEffect(() => {
    if (!source || holding || source.hasToolbar) return;
    const timer = window.setTimeout(() => setReady(source), 175);
    return () => window.clearTimeout(timer);
  }, [source, holding]);

  useEffect(() => {
    function pointerDown(event: PointerEvent) {
      if (event.target instanceof Element && event.target.closest("[data-selection-assistant], [data-selection-assistant-trigger]")) return;
      setHolding(true);
      setReady(null);
      setActive(null);
    }
    const pointerEnd = () => setHolding(false);
    const compose = () => { setHolding(true); setReady(null); };
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape" || event.isComposing || event.defaultPrevented || active === null) return;
      const operation = operations.find(item => item.id === active);
      if (event.target instanceof Element && event.target.closest("[role=dialog]:not([data-selection-assistant])")) return;
      event.preventDefault();
      setActive(null);
      operation?.source.focus?.();
    }
    document.addEventListener("pointerdown", pointerDown, true);
    document.addEventListener("pointerup", pointerEnd, true);
    document.addEventListener("pointercancel", pointerEnd, true);
    document.addEventListener("compositionstart", compose, true);
    document.addEventListener("compositionend", pointerEnd, true);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", pointerDown, true);
      document.removeEventListener("pointerup", pointerEnd, true);
      document.removeEventListener("pointercancel", pointerEnd, true);
      document.removeEventListener("compositionstart", compose, true);
      document.removeEventListener("compositionend", pointerEnd, true);
      document.removeEventListener("keydown", escape);
    };
  }, [active, operations]);

  const affordance = ready && ready === source && !holding && active === null &&
    !ready.hasToolbar && !operations.some(item => item.source.owner === ready.owner) ? ready : null;
  return createPortal(<>
    {affordance && <SelectionFrame source={affordance} compact describedBy={t("assistant.title")}>
      <Button size="xs" variant="ghost" onClick={() => open(affordance, "ask")}>
        <Sparkles className="text-primary" />{t("assistant.ask")}
      </Button>
      {affordance.edit && <Button size="xs" variant="ghost" onClick={() => open(affordance, "rewrite")}>
        <PencilLine />{t("assistant.rewrite")}
      </Button>}
    </SelectionFrame>}
    {operations.map(operation => <OperationView key={operation.id} operation={operation}
      active={active === operation.id} onOpen={() => setActive(operation.id)} onFold={() => setActive(null)}
      onDiscard={() => {
        setActive(null);
        clearSelectionAssistant(operation.source.owner);
        setOperations(items => items.filter(item => item.id !== operation.id));
        operation.source.focus?.();
      }}
      onIntentChange={intent => setOperations(items => items.map(item => item.id === operation.id ? { ...item, intent } : item))} />)}
  </>, document.body);
}


import { useEffect, useRef, useState, type PointerEvent } from "react";
import { createPortal } from "react-dom";
import { Paperclip } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useContextBasket } from "./context-basket";
import type { ContextResource } from "./context-model";

function targetAt(x: number, y: number) {
  return document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-context-drop]");
}

// Keep snapshots in memory. Pointer capture also allows dragging images and
// selections on touch screens without exposing their contents to other apps.
export function useContextDrag(onLoaded: () => void) {
  const { t } = useTranslation("context");
  const basket = useContextBasket();
  const start = useRef<{
    id: number; x: number; y: number; resources: ContextResource[]; moving: boolean;
  } | null>(null);
  const [ghost, setGhost] = useState<{
    x: number; y: number; count: number; rect?: DOMRect;
  } | null>(null);

  function cancel() {
    start.current = null;
    setGhost(null);
  }

  useEffect(() => {
    window.addEventListener("blur", cancel);
    return () => window.removeEventListener("blur", cancel);
  }, []);

  function handlers(resources: ContextResource[]) {
    return {
      onPointerDown(event: PointerEvent<HTMLDivElement>) {
        if (!event.isPrimary || event.button !== 0 || (event.target as Element).closest("button,input")) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        start.current = { id: event.pointerId, x: event.clientX, y: event.clientY, resources, moving: false };
      },
      onPointerMove(event: PointerEvent<HTMLDivElement>) {
        const drag = start.current;
        if (!drag || drag.id !== event.pointerId) return;
        const { clientX: x, clientY: y } = event;
        if (!drag.moving && Math.hypot(x - drag.x, y - drag.y) < 5) return;
        drag.moving = true;
        setGhost({ x, y, count: drag.resources.length, rect: targetAt(x, y)?.getBoundingClientRect() });
      },
      onPointerUp(event: PointerEvent<HTMLDivElement>) {
        const drag = start.current;
        if (!drag || drag.id !== event.pointerId) return;
        cancel();
        if (!drag.moving || !basket) return;
        const target = targetAt(event.clientX, event.clientY);
        const scope = target?.dataset.contextDrop;
        if (!target || !scope) return;
        basket.forScope(scope, "").addMany(drag.resources.map(item => ({ ...item })));
        if (target.role === "tab" || target.hasAttribute("data-acp-session-row")) target.click();
        onLoaded();
      },
      onLostPointerCapture: cancel,
      onPointerCancel: cancel,
    };
  }

  const rect = ghost?.rect;
  const overlay = ghost && createPortal(
    <div className="pointer-events-none fixed inset-0 z-[100] overflow-hidden">
      {rect && <div className="absolute rounded bg-primary/10 ring-2 ring-inset ring-primary"
        style={{ left: rect.left, top: rect.top, width: rect.width, height: rect.height }} />}
      <div className="absolute flex items-center gap-2 rounded-md border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-lg"
        style={{ left: Math.min(ghost.x + 12, window.innerWidth - 210), top: Math.min(ghost.y + 14, window.innerHeight - 48) }}>
        <Paperclip className="size-3.5" />{ghost.count} · {t(rect ? "tray.release" : "tray.drag")}
      </div>
    </div>, document.body,
  );
  return { handlers, overlay };
}

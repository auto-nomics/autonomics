/**
 * Per-container responsive collapsible sidebar layout.
 *
 * Adapts to its own container's width via ResizeObserver (not just viewport
 * width), so split panes switch independently:
 * - Wide container (>= drawerBreakpoint): push/docked mode beside content,
 *   with a draggable width resizer.
 * - Narrow container (< drawerBreakpoint): overlay drawer mode over content
 *   with a dismissible scrim and Escape-to-close, so narrow panes are never
 *   crushed by a docked sidebar.
 *
 * Drawer mode follows mobile navigation-drawer conventions (Material
 * navigation drawer, Obsidian/Slack mobile): it starts closed unless the
 * owner opts in, slides in, opens with a swipe from the container's left
 * edge, closes with a leftward swipe or a tap on the scrim, and closes when
 * its tab goes to the background. Sidebar content can call
 * `useContainerSidebar().closeIfDrawer()` after a navigation so the chosen
 * item is revealed — the master/detail hand-off of compact layouts.
 */

import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

function readStoredWidth(
  key: string | undefined,
  fallback: number,
  min: number,
  max: number,
): number {
  if (!key) return fallback;
  try {
    const parsed = Number(localStorage.getItem(key));
    if (Number.isFinite(parsed)) {
      return Math.round(Math.max(min, Math.min(max, parsed)));
    }
  } catch {
    /* ignore storage errors */
  }
  return fallback;
}

/**
 * Whether the hosting tab is in front. The workbench provides it per editor
 * body; standalone mounts default to visible.
 */
export const SidebarHostActiveContext = createContext(true);

export type ContainerSidebarApi = {
  mode: "drawer" | "push";
  open: boolean;
  close: () => void;
  /** Close only when overlaying content (drawer mode); docked sidebars stay. */
  closeIfDrawer: () => void;
};

const noop = () => {};
const ContainerSidebarContext = createContext<ContainerSidebarApi>({
  mode: "push",
  open: true,
  close: noop,
  closeIfDrawer: noop,
});

/** Access the enclosing container sidebar (safe outside one: no-ops). */
export function useContainerSidebar(): ContainerSidebarApi {
  return useContext(ContainerSidebarContext);
}

const EDGE_SWIPE_ZONE = 24;
const SWIPE_DISTANCE = 56;

export function ContainerSidebarLayout({
  open,
  onOpenChange,
  sidebar,
  sidebarLabel,
  storageKey,
  defaultWidth = 240,
  minWidth = 180,
  maxWidth = 480,
  drawerBreakpoint = 720,
  openInitiallyAsDrawer = false,
  className,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  sidebar: ReactNode;
  sidebarLabel: string;
  storageKey?: string;
  defaultWidth?: number;
  minWidth?: number;
  maxWidth?: number;
  /** Container width threshold (px) below which the sidebar switches from push to overlay drawer. */
  drawerBreakpoint?: number;
  /**
   * Keep an initially-open sidebar open when the container first measures
   * as a drawer. Use for workspaces whose main pane is only an empty state,
   * where the sidebar list is the useful first screen.
   */
  openInitiallyAsDrawer?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const { t } = useTranslation("workbench");
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [containerWidth, setContainerWidth] = useState<number>(() =>
    typeof window !== "undefined" ? window.innerWidth : drawerBreakpoint,
  );
  const [width, setWidth] = useState(() =>
    readStoredWidth(storageKey, defaultWidth, minWidth, maxWidth),
  );

  const hostActive = useContext(SidebarHostActiveContext);
  const measuredRef = useRef(false);

  // Measure the container itself; ignore 0-width ticks from display:none
  // keep-alive tabs so hidden tabs never falsely switch modes.
  useLayoutEffect(() => {
    const element = containerRef.current;
    if (!element) return;
    const initial = element.getBoundingClientRect().width;
    if (initial > 0) {
      setContainerWidth(initial);
      // First real measurement: an initially-open sidebar must not greet a
      // phone user as an overlay hiding the content they navigated to.
      if (!measuredRef.current) {
        measuredRef.current = true;
        if (initial < drawerBreakpoint && openRef.current && !openInitiallyAsDrawer) {
          onOpenChangeRef.current(false);
        }
      }
    }
    const observer = new ResizeObserver(([entry]) => {
      const next = entry?.contentRect.width ?? 0;
      if (next > 0) setContainerWidth(next);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const isDrawer = containerWidth < drawerBreakpoint;

  // Auto-collapse when crossing from wide (push) into narrow (drawer) so
  // splitting a pane or shrinking the window does not suddenly obscure the
  // content with an overlay scrim. Manual opens while already narrow stay open.
  const prevDrawerRef = useRef(isDrawer);
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;
  const openRef = useRef(open);
  openRef.current = open;
  const isDrawerRef = useRef(isDrawer);
  isDrawerRef.current = isDrawer;

  // A drawer belongs to the moment it was opened: leaving the tab dismisses it.
  useEffect(() => {
    if (!hostActive && isDrawerRef.current && openRef.current) onOpenChangeRef.current(false);
  }, [hostActive]);

  useEffect(() => {
    const wasDrawer = prevDrawerRef.current;
    prevDrawerRef.current = isDrawer;
    if (!wasDrawer && isDrawer && openRef.current) {
      onOpenChangeRef.current(false);
    }
  }, [isDrawer]);

  // Escape closes an open overlay drawer.
  useEffect(() => {
    if (!isDrawer || !open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      if (document.activeElement?.closest('[role="dialog"]')) return;
      event.preventDefault();
      onOpenChangeRef.current(false);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isDrawer, open]);

  useEffect(() => {
    if (!storageKey) return;
    try {
      localStorage.setItem(storageKey, String(width));
    } catch {
      /* ignore storage errors */
    }
  }, [storageKey, width]);

  const clampWidth = (next: number) => {
    const currentWidth = containerRef.current?.getBoundingClientRect().width ?? containerWidth;
    const dynamicMax =
      currentWidth && currentWidth > minWidth + 200
        ? Math.min(maxWidth, currentWidth - 200)
        : maxWidth;
    return Math.round(Math.max(minWidth, Math.min(dynamicMax, next)));
  };

  const drawerWidth = Math.max(260, Math.min(360, width));

  const api = useMemo<ContainerSidebarApi>(
    () => ({
      mode: isDrawer ? "drawer" : "push",
      open,
      close: () => onOpenChangeRef.current(false),
      closeIfDrawer: () => {
        if (isDrawerRef.current && openRef.current) onOpenChangeRef.current(false);
      },
    }),
    [isDrawer, open],
  );

  // Touch swipes: from the left edge to open, leftward on an open drawer to
  // close. Mostly-horizontal motion only, so vertical scrolling is untouched.
  const swipeRef = useRef<{ id: number; x: number; y: number; action: "open" | "close" } | null>(null);
  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.pointerType !== "touch" || !isDrawer) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (!open && event.clientX - rect.left <= EDGE_SWIPE_ZONE) {
      swipeRef.current = { id: event.pointerId, x: event.clientX, y: event.clientY, action: "open" };
    } else if (open) {
      swipeRef.current = { id: event.pointerId, x: event.clientX, y: event.clientY, action: "close" };
    }
  };
  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const swipe = swipeRef.current;
    if (!swipe || swipe.id !== event.pointerId) return;
    const dx = event.clientX - swipe.x;
    const dy = event.clientY - swipe.y;
    if (Math.abs(dy) > 32 && Math.abs(dy) > Math.abs(dx)) {
      swipeRef.current = null;
      return;
    }
    if (Math.abs(dx) < SWIPE_DISTANCE || Math.abs(dx) < Math.abs(dy) * 1.5) return;
    if (swipe.action === "open" && dx > 0) onOpenChange(true);
    if (swipe.action === "close" && dx < 0) onOpenChange(false);
    swipeRef.current = null;
  };
  const endSwipe = () => {
    swipeRef.current = null;
  };

  return (
    <ContainerSidebarContext.Provider value={api}>
    <div
      ref={containerRef}
      data-sidebar-mode={isDrawer ? "drawer" : "push"}
      className={cn("relative flex min-h-0 min-w-0 flex-1 overflow-hidden", className)}
      onPointerDownCapture={onPointerDown}
      onPointerMoveCapture={onPointerMove}
      onPointerUpCapture={endSwipe}
      onPointerCancelCapture={endSwipe}
    >
      {isDrawer && open && (
        <button
          type="button"
          aria-label={t("sidebar.collapseAria")}
          onClick={() => onOpenChange(false)}
          className="absolute inset-0 z-30 bg-[var(--scrim)] outline-none animate-in fade-in-0 duration-200 motion-reduce:animate-none"
        />
      )}

      {open && (
        <aside
          aria-label={sidebarLabel}
          data-container-sidebar=""
          data-sidebar-mode={isDrawer ? "drawer" : "push"}
          style={
            isDrawer
              ? { width: `min(86%, ${drawerWidth}px)` }
              : { width, maxWidth: "calc(100% - 200px)" }
          }
          className={cn(
            "flex min-h-0 flex-col border-r bg-sidebar text-sidebar-foreground",
            isDrawer
              ? "absolute inset-y-0 left-0 z-40 shadow-2xl animate-in slide-in-from-left duration-200 ease-out motion-reduce:animate-none"
              : "relative shrink-0",
          )}
        >
          <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
            {sidebar}
          </div>
          {!isDrawer && (
            <div
              role="separator"
              aria-label={t("shell.resizeSidebar")}
              aria-orientation="vertical"
              aria-valuemin={minWidth}
              aria-valuemax={maxWidth}
              aria-valuenow={width}
              tabIndex={0}
              className="absolute inset-y-0 -right-1 z-10 w-2 cursor-col-resize touch-none focus-visible:outline-none after:absolute after:inset-y-0 after:left-1/2 after:w-px after:bg-transparent hover:after:bg-primary focus-visible:after:bg-primary"
              onPointerDown={(event) => {
                if (event.button !== 0) return;
                event.preventDefault();
                event.currentTarget.setPointerCapture(event.pointerId);
              }}
              onPointerMove={(event) => {
                if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
                const aside = event.currentTarget.parentElement;
                if (!aside) return;
                setWidth(clampWidth(event.clientX - aside.getBoundingClientRect().left));
              }}
              onKeyDown={(event) => {
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                event.preventDefault();
                setWidth((current) =>
                  clampWidth(current + (event.key === "ArrowRight" ? 12 : -12)),
                );
              }}
            />
          )}
        </aside>
      )}

      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
        {children}
      </div>
    </div>
    </ContainerSidebarContext.Provider>
  );
}

// Stacked sections that share the container height, following the rules of
// VS Code's sidebar `SplitView` (Source Control and Graph views live in one):
// every view starts at its preferred size (natural content height), a deficit
// is taken proportionally from every view until it is down to its header, a
// surplus is shared proportionally, a dragged sash fixes the two neighbouring
// views and is remembered, and double-clicking a sash returns to content
// sizes.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

/**
 * Splits `available` pixels between views. Each view starts at `base` (a
 * dragged size) or `preferred` (its content height); views with no preferred
 * size (collapsed or empty) stay at zero.
 */
export function allocateHeights(
  available: number,
  preferred: readonly number[],
  base?: readonly (number | null | undefined)[],
): number[] {
  const sizes = preferred.map((want, index) => {
    if (want <= 0) return 0;
    return Math.max(0, base?.[index] ?? want);
  });
  let total = sizes.reduce((sum, size) => sum + size, 0);
  if (total <= 0 || available <= 0) return sizes.map(() => 0);
  // Water-filling: views that hit zero drop out and the rest share what is
  // left in proportion to their size.
  const flex = sizes.map((size) => size > 0);
  for (let pass = 0; pass < sizes.length; pass += 1) {
    total = sizes.reduce((sum, size, index) => sum + (flex[index] ? size : 0), 0);
    const ratio = available / total;
    let clipped = false;
    for (let index = 0; index < sizes.length; index += 1) {
      if (!flex[index]) continue;
      const next = sizes[index]! * ratio;
      if (next < 1e-3) {
        sizes[index] = 0;
        flex[index] = false;
        clipped = true;
      } else {
        sizes[index] = next;
      }
    }
    if (!clipped) break;
  }
  return sizes;
}

function loadStored(storageKey: string): Record<string, number> {
  try {
    const raw = window.localStorage.getItem(storageKey);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    if (!parsed || typeof parsed !== "object") return {};
    return Object.fromEntries(
      Object.entries(parsed).filter(
        (entry): entry is [string, number] => typeof entry[1] === "number" && entry[1] >= 0,
      ),
    );
  } catch {
    return {};
  }
}

export type AcpGitSplitSection = {
  id: string;
  /** A view with nothing to show stays at its header. */
  collapsed?: boolean;
  /** Renders one view `height` pixels tall in total; the body takes what is
   * left under the header and scrolls. */
  render: (height: number) => ReactNode;
};

export function AcpGitSplitSections(props: {
  sections: readonly AcpGitSplitSection[];
  storageKey: string;
}) {
  const { t } = useTranslation("acp");
  const rootRef = useRef<HTMLDivElement>(null);
  const [containerHeight, setContainerHeight] = useState(0);
  const [measured, setMeasured] = useState<Record<string, number>>({});
  const [stored, setStored] = useState<Record<string, number>>(() =>
    loadStored(props.storageKey),
  );
  const [drag, setDrag] = useState<{
    startY: number;
    index: number;
    sizes: number[];
  } | null>(null);

  // Track the container and every header/body that has a natural height.
  useEffect(() => {
    const root = rootRef.current;
    if (!root) return;
    const observer = new ResizeObserver(() => {
      setContainerHeight(root.getBoundingClientRect().height);
      const next: Record<string, number> = {};
      root.querySelectorAll<HTMLElement>("[data-git-measure]").forEach((element) => {
        next[element.dataset.gitMeasure!] = element.getBoundingClientRect().height;
      });
      setMeasured((current) =>
        Object.keys(next).length === Object.keys(current).length &&
        Object.entries(next).every(([key, value]) => current[key] === value)
          ? current
          : next,
      );
    });
    observer.observe(root);
    root.querySelectorAll<HTMLElement>("[data-git-measure]").forEach((element) => {
      observer.observe(element);
    });
    return () => observer.disconnect();
  });

  const ids = props.sections.map((section) => section.id);
  const headerHeights = ids.map((id) => measured[`header:${id}`] ?? 0);
  const preferred = props.sections.map((section) =>
    section.collapsed ? 0 : (measured[`body:${section.id}`] ?? 0),
  );
  const bodyHeights = allocateHeights(
    containerHeight - headerHeights.reduce((sum, height) => sum + height, 0),
    preferred,
    drag ? drag.sizes : ids.map((id) => stored[id]),
  );

  // A sash moves height between its nearest expandable neighbours. The drag
  // starts from the sizes as laid out, so a proportional shrink does not
  // jump when the sash is grabbed.
  const sashProps = (index: number) => ({
    onPointerDown: (event: React.PointerEvent<HTMLDivElement>) => {
      event.preventDefault();
      event.currentTarget.setPointerCapture(event.pointerId);
      setDrag({
        startY: event.clientY,
        index,
        sizes: bodyHeights.map((height, at) => (preferred[at]! > 0 ? height : 0)),
      });
    },
    onPointerMove: (event: React.PointerEvent<HTMLDivElement>) => {
      if (!drag) return;
      const sizes = drag.sizes.slice();
      let above = drag.index - 1;
      while (above >= 0 && preferred[above]! <= 0) above -= 1;
      let below = drag.index;
      while (below < sizes.length && preferred[below]! <= 0) below += 1;
      if (above < 0 || below >= sizes.length) return;
      const delta = Math.max(
        -sizes[above]!,
        Math.min(sizes[below]!, event.clientY - drag.startY),
      );
      if (delta === 0) return;
      sizes[above] = sizes[above]! + delta;
      sizes[below] = sizes[below]! - delta;
      setDrag({ startY: event.clientY, index: drag.index, sizes });
    },
    onPointerUp: () => {
      if (!drag) return;
      const saved: Record<string, number> = {};
      drag.sizes.forEach((size, at) => {
        if (size > 0) saved[ids[at]!] = size;
      });
      try {
        window.localStorage.setItem(props.storageKey, JSON.stringify(saved));
      } catch {
        // Persisting the split is a convenience only.
      }
      setStored(saved);
      setDrag(null);
    },
    onDoubleClick: () => {
      try {
        window.localStorage.removeItem(props.storageKey);
      } catch {
        // Ignore.
      }
      setStored({});
      setDrag(null);
    },
  });

  return (
    <div ref={rootRef} data-git-split className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {props.sections.map((section, index) => (
        <div key={section.id} className="contents">
          {index > 0 ? (
            <div
              role="separator"
              aria-orientation="horizontal"
              aria-label={t("workspace.resizeSections")}
              title={t("workspace.resizeSectionsHint")}
              data-git-sash
              className="group/sash relative z-10 h-0 shrink-0 cursor-row-resize touch-none select-none"
              {...sashProps(index)}
            >
              {/* Overlaps the boundary, so the sash takes no layout height. */}
              <div className="absolute inset-x-0 -top-1.5 h-3">
                <div className="absolute inset-x-0 top-1/2 h-px -translate-y-1/2 bg-border transition-colors group-hover/sash:bg-ring" />
              </div>
            </div>
          ) : null}
          <div
            className="shrink-0"
            style={{ height: headerHeights[index]! + bodyHeights[index]! }}
          >
            {section.render(headerHeights[index]! + bodyHeights[index]!)}
          </div>
        </div>
      ))}
    </div>
  );
}

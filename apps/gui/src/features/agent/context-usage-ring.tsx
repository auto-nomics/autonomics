/*
 * Adapted from Orca's NativeChatContextUsageRing.
 * https://github.com/stablyai/orca/blob/9a532a997b540a1d35ef3b09645a0cf67e6a3ff4/src/renderer/src/components/native-chat/usage/NativeChatContextUsageRing.tsx
 *
 * MIT License
 *
 * Copyright (c) 2026 Lovecast Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Progress } from "@/components/ui/progress";
import { cn } from "@/lib/utils";
import {
  contextUsageRingReadout,
  formatContextTokenCount,
  keyContextUsageRows,
  type ContextUsageRowList,
  type ContextUsageSummary,
} from "./context-usage";

const RING_SIZE = 16;
const RING_STROKE = 2;
const RING_RADIUS = (RING_SIZE - RING_STROKE) / 2;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;
/** Long enough that a pointer crossing the ring toward a neighbour doesn't flash the card. */
const HOVER_OPEN_DELAY_MS = 150;
/** Long enough for the pointer to cross the gap between the ring and the card. */
const HOVER_CLOSE_DELAY_MS = 100;

/** Card open state where only mouse hover waits, to open and to close; any explicit change drops a pending hover. */
function useContextCardOpen() {
  const [open, setOpenState] = useState(false);
  const cancelPendingHover = useRef<(() => void) | null>(null);
  const dropPendingHover = useCallback((): void => {
    cancelPendingHover.current?.();
    cancelPendingHover.current = null;
  }, []);
  useEffect(() => dropPendingHover, [dropPendingHover]);
  const setOpen = useCallback(
    (next: boolean): void => {
      dropPendingHover();
      setOpenState(next);
    },
    [dropPendingHover],
  );
  const setOpenAfterHover = useCallback(
    (next: boolean): void => {
      dropPendingHover();
      // The card isn't mounted yet, so its own Escape handling can't cancel a pending open.
      const onKeyDown = (event: KeyboardEvent): void => {
        if (event.key === "Escape") {
          dropPendingHover();
        }
      };
      const timer = setTimeout(() => setOpen(next), next ? HOVER_OPEN_DELAY_MS : HOVER_CLOSE_DELAY_MS);
      document.addEventListener("keydown", onKeyDown, true);
      cancelPendingHover.current = () => {
        clearTimeout(timer);
        document.removeEventListener("keydown", onKeyDown, true);
      };
    },
    [dropPendingHover, setOpen],
  );
  return { open, setOpen, setOpenAfterHover };
}

/** Deferred rows sit outside the window, so they show tokens rather than a share of it. */
function ContextUsageRows({ rows, className }: { rows: ContextUsageRowList; className?: string }) {
  return (
    <ul className={cn("space-y-1 text-xs", className)}>
      {keyContextUsageRows(rows).map(({ key, row }) => (
        <li key={key} className="flex items-baseline justify-between gap-3">
          <span className={cn("min-w-0 truncate", row.deferred ? "text-muted-foreground" : "text-foreground")}>
            {row.name}
          </span>
          <span className="shrink-0 tabular-nums text-muted-foreground">
            {row.deferred ? formatContextTokenCount(row.tokens) : `${row.percentage}%`}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** Composer ring for context-window usage; hover, click, tap, or Enter shows the breakdown. */
export function ContextUsageRing({ usage }: { usage: ContextUsageSummary }) {
  const { t } = useTranslation("agent");
  const { filled, critical, tokens } = contextUsageRingReadout(usage);
  const percent = String(Math.round(usage.percentage * 10) / 10);
  const label = tokens
    ? t("contextUsage.label", { ...tokens, percent })
    : t("contextUsage.percentLabel", { percent });
  const { open, setOpen, setOpenAfterHover } = useContextCardOpen();
  const counted = usage.rows.filter((row) => !row.deferred);
  const deferred = usage.rows.filter((row) => row.deferred);

  return (
    <div
      className="flex"
      data-composer-popover=""
      data-testid="composer-context-ring"
      // Only mouse hover drives delays; touch leaves before click, and portal entry must cancel pending close.
      onPointerEnter={(event) => {
        if (event.pointerType === "mouse") {
          setOpenAfterHover(true);
        }
      }}
      onPointerLeave={(event) => {
        if (event.pointerType === "mouse") {
          setOpenAfterHover(false);
        }
      }}
      onContextMenu={() => setOpen(false)}
    >
      <Popover open={open} onOpenChange={(next) => setOpen(next)}>
        <PopoverTrigger
          render={
            <button
              type="button"
              aria-label={label}
              aria-expanded={open}
              data-context-usage={percent}
              data-context-usage-estimated={usage.estimated ? "true" : undefined}
              className={cn(
                "flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring pointer-coarse:size-11",
                critical && "text-destructive",
              )}
              // A read-only readout: clicking it must not pull focus out of the composer.
              onMouseDown={(event) => event.preventDefault()}
              onClick={(event) => {
                // Open, never toggle: a hover already opened it, and a click must not close it.
                event.preventDefault();
                setOpen(true);
              }}
            >
              <svg
                width={RING_SIZE}
                height={RING_SIZE}
                viewBox={`0 0 ${RING_SIZE} ${RING_SIZE}`}
                aria-hidden="true"
                className="-rotate-90"
              >
                <circle
                  cx={RING_SIZE / 2}
                  cy={RING_SIZE / 2}
                  r={RING_RADIUS}
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={RING_STROKE}
                  className="opacity-25"
                />
                <circle
                  cx={RING_SIZE / 2}
                  cy={RING_SIZE / 2}
                  r={RING_RADIUS}
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={RING_STROKE}
                  strokeLinecap="round"
                  strokeDasharray={RING_CIRCUMFERENCE}
                  strokeDashoffset={RING_CIRCUMFERENCE * (1 - filled / 100)}
                />
              </svg>
            </button>
          }
        />
        <PopoverContent
          aria-label={label}
          side="top"
          align="end"
          sideOffset={8}
          className="w-72"
          // Closing on pointer leave or Escape would otherwise focus the ring and strand typing.
          initialFocus={false}
          finalFocus={false}
        >
          <div className="p-4">
            <div className="flex items-baseline justify-between gap-3 text-sm">
              <span className="font-medium text-foreground">{t("contextUsage.title")}</span>
              <span className="tabular-nums text-muted-foreground">
                {tokens ? `${tokens.used}/${tokens.window} (${percent}%)` : `${percent}%`}
              </span>
            </div>
            <Progress value={filled} aria-label={label} className="mt-2 h-1.5" />
            {counted.length > 0 ? <ContextUsageRows rows={counted} className="mt-3" /> : null}
            {deferred.length > 0 ? (
              <div className="mt-3 border-t border-border pt-3">
                <p className="text-2xs text-muted-foreground">{t("contextUsage.deferredNote")}</p>
                <ContextUsageRows rows={deferred} className="mt-2" />
              </div>
            ) : null}
            {usage.estimated ? (
              <p className="mt-3 text-2xs text-muted-foreground">{t("contextUsage.estimated")}</p>
            ) : null}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

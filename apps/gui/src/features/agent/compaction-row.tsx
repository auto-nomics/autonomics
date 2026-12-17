/*
 * Adapted from Orca’s NativeChatCompactionRow.
 * https://github.com/stablyai/orca/blob/9a532a997b540a1d35ef3b09645a0cf67e6a3ff4/src/renderer/src/components/native-chat/messages/notices/NativeChatCompactionRow.tsx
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
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { AlertCircle, ChevronDown, LoaderCircle, Minimize2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { formatTokenCount } from "@/lib/token-format";
import type { CompactionView } from "@/types";

export function CompactionRow({ compaction }: { compaction: CompactionView }) {
  const { t } = useTranslation("agent");
  const [open, setOpen] = useState(false);
  const detailsId = useId();
  const { running, phase, summary, plan, stats, tokens, durationMs, skipped, cancelled, error } = compaction;
  const failed = Boolean(error);
  const isSkipped = !failed && !running && !cancelled && Boolean(skipped);
  const state = failed
    ? "failed"
    : running
      ? "running"
      : cancelled
        ? "cancelled"
        : isSkipped
          ? "skipped"
          : "completed";
  const showDuration = Boolean(
    !stats && !running && !failed && !cancelled && !isSkipped && typeof durationMs === "number" && durationMs >= 1000,
  );
  const hasDetails = Boolean(plan || summary || stats || showDuration);
  const Icon = failed ? AlertCircle : running ? LoaderCircle : Minimize2;
  const rule = failed ? "to-destructive/40" : "to-foreground/25 dark:to-foreground/15";
  const label = failed
    ? t("compaction.failureReason", { reason: error })
    : running
      ? phase === "Rebuilding" ? t("compaction.rebuilding") : t("compaction.compressing")
      : cancelled
        ? t("compaction.cancelled")
        : isSkipped
          ? (skipped && skipped.trim().length > 0 ? skipped.trim() : t("compaction.skipped"))
          : t("compaction.done");
  const sizes = stats && stats.freed_tokens > 0
    ? t("compaction.freed", { tokens: formatTokenCount(stats.freed_tokens) })
    : tokens && (tokens.before || tokens.after)
      ? tokens.before && tokens.after
        ? t("compaction.tokensRange", {
            before: formatTokenCount(tokens.before),
            after: formatTokenCount(tokens.after),
          })
        : tokens.before
          ? t("compaction.tokensBefore", { before: formatTokenCount(tokens.before) })
          : t("compaction.tokensAfter", { after: formatTokenCount(tokens.after!) })
      : null;
  const content = (
    <>
      <Icon aria-hidden className={cn("size-3 shrink-0", running && "animate-spin")} />
      <span
        aria-live="polite"
        className={cn("min-w-0 break-words", running && "shimmer motion-reduce:shimmer-none")}
      >
        {label}
        {sizes && <span className="tabular-nums"> · {sizes}</span>}
      </span>
    </>
  );

  return (
    <section aria-label={t("compaction.ariaLabel")} data-compaction-state={state}>
      <div
        title={error ?? undefined}
        className={cn(
          "flex items-center justify-center gap-2.5 py-1 text-xs",
          failed ? "text-destructive" : "text-muted-foreground",
        )}
      >
        <span
          aria-hidden
          className={cn("h-px w-4 shrink-0 bg-linear-to-r from-transparent sm:w-7 rtl:bg-linear-to-l", rule)}
        />
        {hasDetails ? (
          <button
            type="button"
            aria-expanded={open}
            aria-controls={detailsId}
            onClick={() => setOpen(!open)}
            className="inline-flex min-w-0 cursor-pointer items-center gap-1.5 rounded-sm text-left hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          >
            {content}
            <ChevronDown aria-hidden className={cn("size-3 shrink-0", open && "rotate-180")} />
          </button>
        ) : (
          <span className="inline-flex min-w-0 items-center gap-1.5">{content}</span>
        )}
        <span
          aria-hidden
          className={cn("h-px w-4 shrink-0 bg-linear-to-l from-transparent sm:w-7 rtl:bg-linear-to-r", rule)}
        />
      </div>
      {hasDetails && (
        <div id={detailsId} hidden={!open} className="mx-auto max-w-prose space-y-1 px-2 pt-1 text-xs text-muted-foreground">
          {plan && <p>{t("compaction.plan", { head: plan.head_messages, headTokens: plan.head_tokens, tail: plan.tail_messages })}</p>}
          {summary && <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-words font-sans">{summary}</pre>}
          {stats && <p>{t("compaction.stats", { before: stats.messages_before, after: stats.messages_after, freed: stats.freed_tokens, seconds: (stats.duration_ms / 1000).toFixed(1) })}</p>}
          {showDuration && <p>{t("compaction.duration", { seconds: (durationMs! / 1000).toFixed(1) })}</p>}
        </div>
      )}
    </section>
  );
}

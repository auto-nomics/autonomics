/*
 * Adapted from Orca's native-chat-context-usage-summary.
 * https://github.com/stablyai/orca/blob/9a532a997b540a1d35ef3b09645a0cf67e6a3ff4/src/shared/native-chat/native-chat-context-usage-summary.ts
 *
 * MIT License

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
import type { TokenUsage } from "@/lib/token-format";

/** What the composer's context ring draws. */
export type ContextUsageSummary = {
  /** Null, with the window, when the backend states only a percentage. */
  usedTokens: number | null;
  windowTokens: number | null;
  /** Share of the window in use, 0-100. */
  percentage: number;
  /** True when the figure comes from the last response rather than a live count. */
  estimated: boolean;
  /** Largest first, as a share of the window; empty rows are dropped, and
   *  deferred rows sit outside the used total. */
  rows: readonly { name: string; tokens: number; percentage: number; deferred?: true }[];
};

export type ContextUsageRowList = readonly ContextUsageSummary["rows"][number][];

/** Past this the window is nearly spent, so the ring turns red to say so. */
const CRITICAL_PERCENTAGE = 90;

/** What a ring draws: its fill clamped to 0-100, the red state, and the token counts as shown. */
export function contextUsageRingReadout(usage: ContextUsageSummary) {
  return {
    filled: Math.min(Math.max(usage.percentage, 0), 100),
    critical: usage.percentage >= CRITICAL_PERCENTAGE,
    /** Null when the backend states only a percentage. */
    tokens:
      usage.usedTokens === null || usage.windowTokens === null
        ? null
        : {
            used: formatContextTokenCount(usage.usedTokens),
            window: formatContextTokenCount(usage.windowTokens),
          },
  };
}

function rowPercentage(tokens: number, windowTokens: number | null): number {
  return windowTokens !== null && windowTokens > 0
    ? Math.round((tokens / windowTokens) * 1000) / 10
    : 0;
}

/** The ring's input for an internal agent: the last response's usage against
 *  the model's context length. `used` mirrors the backend's `TokenBudget`
 *  (prompt, cache reads, cache writes and output), so the ring fills at the
 *  same rate the 90% auto-compact trigger fires. Null when there is nothing
 *  to draw yet — no response, or no known window. */
export function summarizeTokenUsage(
  usage: TokenUsage,
  windowTokens: number | null | undefined,
  names: { input: string; output: string; cache: string; cacheCreation: string },
): ContextUsageSummary | null {
  const used = usage.input + usage.output + usage.cache + (usage.cacheCreation ?? 0);
  const window = typeof windowTokens === "number" && windowTokens > 0 ? windowTokens : null;
  // Nothing reported yet: no ring, as in Orca.
  if (used <= 0 || window === null) return null;
  return {
    usedTokens: used,
    windowTokens: window,
    percentage: window ? (used / window) * 100 : 0,
    // Counted at the last response: anything appended since is not in it.
    estimated: true,
    rows: [
      { name: names.input, tokens: usage.input },
      { name: names.cache, tokens: usage.cache },
      { name: names.cacheCreation, tokens: usage.cacheCreation ?? 0 },
      { name: names.output, tokens: usage.output },
    ]
      .filter((row) => row.tokens > 0)
      .map((row) => ({ ...row, percentage: rowPercentage(row.tokens, window) }))
      .sort((left, right) => right.tokens - left.tokens),
  };
}

/** The ring's input for a harness that reports its own `used` / `size`
 *  (ACP `usage_update`). No breakdown, and reported rather than estimated. */
export function summarizeReportedUsage(
  used: number | null | undefined,
  size: number | null | undefined,
): ContextUsageSummary | null {
  const usedTokens = typeof used === "number" && Number.isFinite(used) && used >= 0 ? used : null;
  const windowTokens = typeof size === "number" && Number.isFinite(size) && size > 0 ? size : null;
  if (usedTokens === null && windowTokens === null) return null;
  return {
    usedTokens,
    windowTokens,
    percentage: usedTokens !== null && windowTokens ? (usedTokens / windowTokens) * 100 : 0,
    estimated: false,
    rows: [],
  };
}

/** A category name can repeat, so a row's key counts which repeat it is. */
export function keyContextUsageRows(rows: ContextUsageRowList) {
  const seen = new Map<string, number>();
  return rows.map((row) => {
    const repeat = seen.get(row.name) ?? 0;
    seen.set(row.name, repeat + 1);
    return { key: `${repeat}:${row.name}`, row };
  });
}

/** `18.6k`, `981.4k`, `1M`: capital M, since a lowercase one reads as minutes. */
export function formatContextTokenCount(tokens: number): string {
  const safe = Math.max(0, tokens);
  // Compared after rounding, so 999,960 reads `1M` rather than `1000k`.
  if (Math.round(safe / 100) >= 10_000) {
    return `${trimZero((safe / 1_000_000).toFixed(1))}M`;
  }
  if (safe >= 1_000) {
    return `${trimZero((safe / 1_000).toFixed(1))}k`;
  }
  return String(Math.round(safe));
}

function trimZero(value: string): string {
  return value.endsWith(".0") ? value.slice(0, -2) : value;
}

import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Bot,
  Brain,
  Check,
  ChevronRight,
  CodeXml,
  Eye,
  FilePen,
  FolderInput,
  FolderOpen,
  Globe,
  ListChecks,
  LoaderCircle,
  Search,
  SquareTerminal,
  Trash2,
  Wrench,
} from "lucide-react";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { cn } from "@/lib/utils";
import type { ChatItem } from "@/types";
import { parseMaybeJson } from "./agent-json";

export function parseToolCall(text: string): { name: string; input: string; inputJson: object | undefined } {
  const match = text.match(/^([\w.:-]+):\s*([\s\S]*)$/);
  if (!match) return { name: text, input: "", inputJson: undefined };
  const input = match[2];
  return { name: match[1], input, inputJson: parseMaybeJson(input) };
}

export function parseToolResult(text: string) {
  if (text.startsWith("ERR ")) return { ok: false, content: text.slice(4) };
  if (text.startsWith("OK ")) return { ok: true, content: text.slice(3) };
  return { ok: true, content: text };
}

/** True while an agent lifecycle status represents active turn work. */
export function isAgentWorkingStatus(status: string): boolean {
  const value = status.toLowerCase();
  return (
    value === "running" ||
    value.includes("request") ||
    value.includes("stream") ||
    value.includes("tool") ||
    value.includes("retry") ||
    value.includes("compact") ||
    value.includes("waiting")
  );
}

/** Matches Orca's duration formatting: `12s`, `5m 6s`, `1h 2m 3s`. */
export function formatWorkDuration(seconds: number): string {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0;
  if (total < 60) return `${total}s`;
  const minutes = Math.floor(total / 60);
  const remSeconds = total % 60;
  if (minutes < 60) return `${minutes}m ${remSeconds}s`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m ${remSeconds}s`;
}

type ToolCategory =
  | "command"
  | "read"
  | "edit"
  | "search"
  | "list"
  | "browser"
  | "agent"
  | "plan"
  | "other";

function classifyTool(name: string): ToolCategory {
  const lower = name.toLowerCase();
  if (
    lower === "bash" ||
    lower === "run_bash" ||
    lower === "shell" ||
    lower === "exec" ||
    lower === "exec_command" ||
    lower === "run_command" ||
    lower === "execute_command" ||
    lower === "terminal"
  ) {
    return "command";
  }
  if (
    lower === "read_file" ||
    lower === "view_file" ||
    lower === "read" ||
    lower === "cat" ||
    lower === "head" ||
    lower === "tail"
  ) {
    return "read";
  }
  if (
    lower === "edit_file" ||
    lower === "edit" ||
    lower === "write" ||
    lower === "write_file" ||
    lower === "apply_patch" ||
    lower === "patch" ||
    lower === "multi_edit" ||
    lower === "create_file" ||
    lower === "delete_file" ||
    lower === "replace_file_content"
  ) {
    return "edit";
  }
  if (
    lower === "list_dir" ||
    lower === "ls" ||
    lower === "list_files" ||
    lower === "list_directory"
  ) {
    return "list";
  }
  if (
    lower === "grep" ||
    lower === "rg" ||
    lower === "glob" ||
    lower === "search" ||
    lower === "find_by_name" ||
    /(^|_)search($|_)|grep|find/.test(lower)
  ) {
    return "search";
  }
  if (lower.startsWith("browser_")) {
    return "browser";
  }
  if (
    lower === "spawn_agent" ||
    lower === "invoke_subagent" ||
    lower === "send_message" ||
    lower === "delegate" ||
    /^(agent_|subagent_)/.test(lower)
  ) {
    return "agent";
  }
  if (lower === "update_plan" || lower === "todowrite" || lower === "plan" || lower.startsWith("plan_")) {
    return "plan";
  }
  return "other";
}

const TOOL_ICONS = {
  command: SquareTerminal,
  read: Eye,
  edit: FilePen,
  search: Search,
  list: FolderOpen,
  browser: Globe,
  agent: Bot,
  plan: ListChecks,
  other: Wrench,
} satisfies Record<ToolCategory, typeof Wrench>;

export function getToolCallIcon(name: string) {
  switch (name.toLowerCase()) {
    case "execute":
      return CodeXml;
    case "fetch":
    case "web_fetch":
    case "webfetch":
      return Globe;
    case "delete_file":
      return Trash2;
    case "move_file":
      return FolderInput;
    case "think":
      return Brain;
    default:
      return TOOL_ICONS[classifyTool(name)];
  }
}

const LOWERCASE_CONTINUATION_LANGS = new Set(["en", "es", "fr", "pt", "ru", "tr"]);

function formatContinuation(clause: string, lang: string): string {
  const base = lang.split("-")[0]?.toLowerCase() ?? "";
  if (!clause.length || !LOWERCASE_CONTINUATION_LANGS.has(base)) return clause;
  return `${clause.charAt(0).toLocaleLowerCase(lang)}${clause.slice(1)}`;
}

function summarizeWork(items: ChatItem[]) {
  const categoryCounts = new Map<ToolCategory, number>();
  let toolCallCount = 0;
  let toolResultCount = 0;
  let backgroundCount = 0;
  let failedCount = 0;
  let latestToolName: string | null = null;

  for (const item of items) {
    if (item.role !== "tool") continue;
    if (item.kind === "tool_call") {
      const { name } = parseToolCall(item.text);
      const category = classifyTool(name);
      categoryCounts.set(category, (categoryCounts.get(category) ?? 0) + 1);
      toolCallCount += 1;
      latestToolName = name;
    } else if (item.kind === "tool_result") {
      toolResultCount += 1;
      if (!parseToolResult(item.text).ok) failedCount += 1;
    } else {
      backgroundCount += 1;
    }
  }

  return {
    categories: [...categoryCounts.entries()].map(([category, count]) => ({ category, count })),
    toolCallCount,
    toolResultCount,
    backgroundCount,
    failedCount,
    latestToolName,
  };
}

export type WorkContainerProps = {
  items: ChatItem[];
  /** True while this is the trailing work block of an actively running turn. */
  active: boolean;
  /** Live timestamp of the immediately following assistant reply, when present. */
  settledAt?: number | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  children: ReactNode;
};

/**
 * Orca-style collapsible work container that folds consecutive tool calls,
 * tool results, and any interleaved reasoning steps into a single muted header
 * row (collapsed by default).
 */
export function WorkContainer({
  items,
  active,
  settledAt,
  open,
  onOpenChange,
  children,
}: WorkContainerProps) {
  const { t, i18n } = useTranslation("agent");
  const contentId = useId();
  const hasLiveTiming = items.length > 0 && !items[0].fromHistory;
  const startedAt = items[0]?.time ?? Date.now();

  // Latch the finish time when a live work block transitions from active -> settled
  // so the displayed duration freezes accurately even if no assistant reply follows.
  const wasActiveRef = useRef(active);
  const [latchedEndAt, setLatchedEndAt] = useState<number | null>(null);
  useEffect(() => {
    if (wasActiveRef.current && !active && hasLiveTiming && latchedEndAt === null) {
      setLatchedEndAt(settledAt ?? Date.now());
    }
    wasActiveRef.current = active;
  }, [active, hasLiveTiming, settledAt, latchedEndAt]);

  // Tick every second while actively working with live timestamps.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active || !hasLiveTiming) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active, hasLiveTiming]);

  const stats = useMemo(() => summarizeWork(items), [items]);

  const summaryText = useMemo(() => {
    const lang = i18n.resolvedLanguage ?? i18n.language ?? "en";
    if (stats.categories.length > 0) {
      const clauses = stats.categories.map(({ category, count }) => {
        switch (category) {
          case "command":
            return t("work.runCommand", { count });
          case "read":
            return t("work.runRead", { count });
          case "edit":
            return t("work.runEdit", { count });
          case "search":
            return t("work.runSearch", { count });
          case "list":
            return t("work.runListDirs", { count });
          case "browser":
            return count === 1 ? t("work.runBrowserOne") : t("work.runBrowser", { count });
          case "agent":
            return t("work.runAgent", { count });
          case "plan":
            return count === 1 ? t("work.runPlanOne") : t("work.runPlan", { count });
          case "other":
            return t("work.runTool", { count });
        }
      });
      const normalized = clauses.map((clause, index) =>
        index === 0 ? clause : formatContinuation(clause, lang),
      );
      if (normalized.length === 1) return normalized[0];
      if (normalized.length === 2) {
        return t("work.runPair", { first: normalized[0], second: normalized[1] });
      }
      return t("work.runList", {
        head: normalized.slice(0, -1).join(t("work.runListSeparator")),
        last: normalized[normalized.length - 1],
      });
    }
    if (stats.toolResultCount > 0) {
      return t("work.runResult", { count: stats.toolResultCount });
    }
    if (stats.backgroundCount > 0) {
      return t("work.runStep", { count: stats.backgroundCount });
    }
    return "";
  }, [stats.categories, stats.toolResultCount, stats.backgroundCount, t, i18n.language, i18n.resolvedLanguage]);

  const elapsedSeconds = hasLiveTiming && active
    ? Math.max(0, Math.floor((now - startedAt) / 1000))
    : 0;

  const workedSeconds = useMemo(() => {
    if (!hasLiveTiming || active) return null;
    const endAt = settledAt ?? latchedEndAt ?? items[items.length - 1]?.time ?? startedAt;
    const diff = Math.max(0, Math.floor((endAt - startedAt) / 1000));
    return diff >= 1 ? diff : null;
  }, [hasLiveTiming, active, settledAt, latchedEndAt, items, startedAt]);

  const statusLabel = active
    ? (elapsedSeconds >= 1
      ? t("work.workingFor", { duration: formatWorkDuration(elapsedSeconds) })
      : t("work.working"))
    : (workedSeconds !== null
      ? t("work.workedFor", { duration: formatWorkDuration(workedSeconds) })
      : t("work.worked"));

  const allSucceeded =
    !active &&
    stats.failedCount === 0 &&
    (stats.toolResultCount > 0 || stats.backgroundCount > 0);

  return (
    <Collapsible
      open={open}
      onOpenChange={onOpenChange}
      data-agent-work=""
      data-work-state={active ? "live" : "settled"}
      className="flex w-full min-w-0 flex-col"
    >
      <CollapsibleTrigger
        aria-controls={contentId}
        aria-label={`${statusLabel}${summaryText ? ` · ${summaryText}` : ""} — ${t("work.toggleDetails")}`}
        data-slot="work-trigger"
        className="group/work-header flex min-h-6 w-fit max-w-full min-w-0 cursor-pointer items-center gap-1.5 rounded-md py-0.5 text-left text-sm text-muted-foreground tabular-nums transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
      >
        {active ? (
          <LoaderCircle
            className="size-3.5 shrink-0 animate-spin text-muted-foreground motion-reduce:animate-none"
            aria-hidden="true"
          />
        ) : (
          <Wrench
            className="size-3.5 shrink-0 text-muted-foreground/75 transition-colors group-hover/work-header:text-foreground"
            aria-hidden="true"
          />
        )}
        <span
          className={cn(
            "shrink-0",
            active && "animate-pulse text-foreground/85 motion-reduce:animate-none",
          )}
        >
          {statusLabel}
        </span>
        {summaryText && (
          <span className="min-w-0 truncate text-xs text-muted-foreground/80">
            · {summaryText}
          </span>
        )}
        {stats.failedCount > 0 && (
          <span className="shrink-0 text-xs text-destructive" data-work-failed={stats.failedCount}>
            · {t("work.failedCount", { count: stats.failedCount })}
          </span>
        )}
        {allSucceeded && (
          <Check
            className="size-3 shrink-0 text-muted-foreground/70"
            aria-hidden="true"
          />
        )}
        <ChevronRight
          className={cn(
            "size-3.5 shrink-0 transition-transform motion-reduce:transition-none",
            open && "rotate-90",
          )}
          aria-hidden="true"
        />
      </CollapsibleTrigger>
      <CollapsibleContent
        id={contentId}
        data-slot="work-content"
        className="h-(--collapsible-panel-height) min-w-0 overflow-hidden transition-[height] duration-200 data-ending-style:h-0 data-starting-style:h-0"
      >
        <div className="mt-2 mb-1 ml-1.5 flex min-w-0 flex-col gap-2 border-l border-border/60 pl-3.5">
          {children}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}

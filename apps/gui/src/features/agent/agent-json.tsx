import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import i18next from "i18next";
import { Check, ChevronRight, Code2, Copy, Maximize2, Minimize2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { copyText } from "./agent";

/** Structured payload rendering for tool calls and results:
 *  - Compact single-row cards for tiny 1-line payloads
 *  - Full-width stacked blocks for nested objects, arrays, code, and diffs
 *  - Auto-sizing CSS grid for contiguous scalar fields (never fixed-width cramping)
 *  - Embedded JSON string detection, Raw JSON toggle, copy, and height expansion. */

const CODE_KEY_RE =
  /^(code|command|cmd|script|sql|patch|diff|source|program|expression|query_sql|bash|shell|python|js|ts|javascript|typescript|rust|r|html|css|xml|yaml|toml|markdown|md|old_string|new_string|old_text|new_text|oldText|newText)$/i;

const SUBJECT_KEYS = [
  "error",
  "message",
  "summary",
  "command",
  "cmd",
  "code",
  "script",
  "sql",
  "query",
  "pattern",
  "path",
  "file_path",
  "dst",
  "url",
  "ref_id",
  "run_id",
  "name",
  "stdout",
  "output",
  "content",
  "text",
  "result",
];

const WRAPPER_KEYS = ["input", "args", "arguments", "params", "data", "payload", "result"];
const COLLECTION_KEYS = ["entries", "results", "matches", "files", "nodes", "items", "records"];

const ARRAY_PREVIEW_LIMIT = 20;
const LINE_TRUNCATE_THRESHOLD = 200;
const LINE_TRUNCATE_PREVIEW = 120;

/** Parse `text` as a JSON object or array; anything else stays raw text. */
export function parseMaybeJson(text: string): object | undefined {
  const trimmed = text.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return undefined;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return typeof parsed === "object" && parsed !== null ? parsed : undefined;
  } catch {
    return undefined;
  }
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isDiffText(text: string): boolean {
  if (!text.includes("\n")) return false;
  const lines = text.split(/\r?\n/);
  if (lines.length < 2) return false;
  if (lines[0].startsWith("diff --git ")) return true;
  const head = lines.slice(0, 6);
  for (let i = 0; i < head.length - 1; i++) {
    if (head[i].startsWith("--- ") && head[i + 1].startsWith("+++ ")) return true;
  }
  const hasHunk = lines.some((line) => /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/.test(line));
  return hasHunk && lines.some((line) => line.startsWith("+") || line.startsWith("-"));
}

function isCodeLikeValue(text: string, key?: string): boolean {
  if (key && CODE_KEY_RE.test(key)) return true;
  if (!text.includes("\n")) return false;
  const lines = text.split(/\r?\n/);
  const indented = lines.filter((line) => /^(?: {2,}|\t)\S/.test(line)).length;
  if (indented >= 2) return true;
  return /(?:=>|\bfunction\b|\bconst\b|\blet\b|\bimport\b|\breturn\b|\bdef\s+\w|\bfn\s+\w|\bclass\s+\w)/.test(text);
}

function isInlineScalar(value: unknown, key?: string): boolean {
  if (value === null || typeof value === "boolean" || typeof value === "number") return true;
  if (typeof value === "string") {
    if (value.includes("\n") || value.length > 96) return false;
    if (isDiffText(value) || parseMaybeJson(value) !== undefined) return false;
    if (key && CODE_KEY_RE.test(key) && value.length > 48) return false;
    return true;
  }
  if (Array.isArray(value)) return value.length === 0;
  if (isPlainObject(value)) return Object.keys(value).length === 0;
  return false;
}

function isCompactPrimitiveArray(value: unknown): value is Array<string | number | boolean | null> {
  if (!Array.isArray(value) || value.length === 0 || value.length > 12) return false;
  let totalChars = 0;
  for (const item of value) {
    if (item === null || typeof item === "boolean" || typeof item === "number") {
      totalChars += String(item).length;
      continue;
    }
    if (typeof item === "string") {
      if (item.includes("\n") || item.length > 64 || parseMaybeJson(item) !== undefined) return false;
      totalChars += item.length;
      continue;
    }
    return false;
  }
  return totalChars <= 260;
}

function countLines(text: string): number {
  if (!text) return 0;
  return text.split(/\r?\n/).length;
}

function collapseWhitespace(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

function formatLocationSummary(locations: unknown): string {
  if (!Array.isArray(locations) || !locations.length) return "";
  const formatted: string[] = [];
  for (const item of locations) {
    if (typeof item === "string" && item.trim()) {
      formatted.push(item.trim());
    } else if (isPlainObject(item) && typeof item.path === "string" && item.path.trim()) {
      const line = typeof item.line === "number" ? `:${item.line}` : "";
      formatted.push(`${item.path.trim()}${line}`);
    }
  }
  if (!formatted.length) return "";
  return formatted.length === 1 ? formatted[0] : `${formatted[0]} +${formatted.length - 1}`;
}

/** Choose a useful subject instead of exposing serialization order and defaults. */
export function payloadSummary(value: object, exclude?: string, depth = 0): string {
  if (Array.isArray(value)) {
    if (!value.length) return "[]";
    return i18next.t("agent:json.items", { count: value.length });
  }
  const fields = value as Record<string, unknown>;
  const keys = Object.keys(fields);
  if (!keys.length) return "{}";

  const normalizedExclude = exclude ? collapseWhitespace(exclude).toLowerCase() : "";
  const isDuplicate = (candidate: string) =>
    Boolean(normalizedExclude) && collapseWhitespace(candidate).toLowerCase() === normalizedExclude;

  const pickText = (candidates: string[]) => {
    for (const key of candidates) {
      const raw = fields[key];
      if (typeof raw === "string") {
        const cleaned = collapseWhitespace(raw);
        if (cleaned && !isDuplicate(cleaned)) return cleaned;
      }
    }
    return "";
  };

  const subject = pickText(SUBJECT_KEYS) || formatLocationSummary(fields.locations);
  const action = pickText(["action", "operation", "op"]);
  const collection = COLLECTION_KEYS.find((key) => Array.isArray(fields[key]));
  const count = collection
    ? i18next.t("agent:json.collectionCount", {
        count: (fields[collection] as unknown[]).length,
        collection,
      })
    : "";
  const primary = [action, subject].filter(Boolean).join(" · ");
  if (primary || count) return [primary, count].filter(Boolean).join(" · ");

  // Unwrap nested wrapper payloads such as `{ title: "execute", input: { code: "..." } }`.
  if (depth < 2) {
    for (const key of WRAPPER_KEYS) {
      const nested = fields[key];
      if (typeof nested === "object" && nested !== null) {
        const inner = payloadSummary(nested, exclude, depth + 1);
        if (inner && inner !== "{}" && inner !== "[]" && !isDuplicate(inner)) return inner;
      }
    }
  }

  // Unknown schemas get one meaningful string value, never redundant titles or option flags.
  const fallback = Object.entries(fields).find(([key, item]) => {
    if (typeof item !== "string") return false;
    const cleaned = collapseWhitespace(item);
    if (!cleaned || isDuplicate(cleaned)) return false;
    return !/^(fields|filter|sort|format)/.test(key);
  });
  if (fallback) return collapseWhitespace(String(fallback[1]));

  // Surface actual key names and shapes rather than an opaque "2 fields" label.
  if (keys.length <= 4) {
    const parts = keys.slice(0, 3).map((key) => {
      const item = fields[key];
      if (Array.isArray(item)) return `${key} (${item.length})`;
      if (typeof item === "number" || typeof item === "boolean") return `${key}: ${String(item)}`;
      return key;
    });
    if (keys.length > 3) parts.push(`+${keys.length - 3}`);
    return parts.join(" · ");
  }

  return i18next.t("agent:json.fields", { count: keys.length });
}

export function ToolPayloadPreview({ value, exclude }: { value: object; exclude?: string }) {
  const summary = payloadSummary(value, exclude);
  if (!summary) return null;
  return (
    <span className="block truncate" title={summary}>
      {summary}
    </span>
  );
}

function CopyIconButton({
  text,
  compact = false,
  className,
}: {
  text: string;
  compact?: boolean;
  className?: string;
}) {
  const { t } = useTranslation("agent");
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const handleCopy = useCallback(
    (event: React.MouseEvent) => {
      event.stopPropagation();
      void copyText(text).then(() => {
        setCopied(true);
        if (timerRef.current !== null) window.clearTimeout(timerRef.current);
        timerRef.current = window.setTimeout(() => setCopied(false), 1400);
      });
    },
    [text],
  );

  const label = copied ? t("json.copied") : t("json.copy");
  return (
    <button
      type="button"
      onClick={handleCopy}
      title={label}
      aria-label={label}
      className={cn(
        "inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground",
        copied && "text-emerald-600 dark:text-emerald-400",
        className,
      )}
    >
      {copied ? <Check className="size-3 shrink-0" /> : <Copy className="size-3 shrink-0" />}
      {!compact && <span>{label}</span>}
    </button>
  );
}

function JsonLeaf({ value }: { value: unknown }) {
  if (value === null) {
    return <span className="italic text-muted-foreground/75">null</span>;
  }
  if (typeof value === "boolean") {
    return <span className="font-medium text-chart-3">{String(value)}</span>;
  }
  if (typeof value === "number") {
    return <span className="tabular-nums text-chart-1">{String(value)}</span>;
  }
  if (value === "") {
    return <span className="text-muted-foreground/60">&quot;&quot;</span>;
  }
  if (Array.isArray(value)) {
    return <span className="text-muted-foreground/75">[]</span>;
  }
  if (typeof value === "object") {
    return <span className="text-muted-foreground/75">{"{}"}</span>;
  }
  return <span className="break-words text-foreground/90">{String(value)}</span>;
}

function DiffBlock({ text, embedded = false }: { text: string; embedded?: boolean }) {
  const lines = useMemo(() => text.split(/\r?\n/), [text]);
  return (
    <div
      data-tool-diff=""
      className={cn(
        "overflow-x-auto font-mono text-[11px] leading-[1.55]",
        embedded && "rounded border border-border/50 bg-[var(--code-block-bg)] py-1",
      )}
    >
      {lines.map((line, index) => {
        let tone = "text-foreground/85";
        if (line.startsWith("diff --git ") || line.startsWith("--- ") || line.startsWith("+++ ")) {
          tone = "bg-muted/60 font-medium text-muted-foreground";
        } else if (line.startsWith("@@ ")) {
          tone = "bg-primary/10 text-primary";
        } else if (line.startsWith("+")) {
          tone = "bg-emerald-500/12 text-emerald-700 dark:text-emerald-300";
        } else if (line.startsWith("-")) {
          tone = "bg-destructive/12 text-destructive";
        }
        return (
          <div key={index} className={cn("min-w-fit whitespace-pre px-2.5", tone)}>
            {line || " "}
          </div>
        );
      })}
    </div>
  );
}

function TextCodeBlock({
  text,
  fieldKey,
  error = false,
  embedded = false,
}: {
  text: string;
  fieldKey?: string;
  error?: boolean;
  embedded?: boolean;
}) {
  const { t } = useTranslation("agent");
  const [showAll, setShowAll] = useState(false);
  const lines = useMemo(() => text.split(/\r?\n/), [text]);
  const truncated = !showAll && lines.length > LINE_TRUNCATE_THRESHOLD;
  const visibleText = truncated ? lines.slice(0, LINE_TRUNCATE_PREVIEW).join("\n") : text;
  const codeStyle = !error && isCodeLikeValue(text, fieldKey);

  return (
    <div className="min-w-0">
      <pre
        className={cn(
          "m-0 font-mono text-[11px] leading-[1.55]",
          embedded
            ? "rounded border border-border/50 bg-[var(--code-block-bg)] px-2.5 py-2"
            : "px-2.5 py-2",
          codeStyle ? "overflow-x-auto whitespace-pre" : "whitespace-pre-wrap break-words",
          error ? "text-destructive" : "text-foreground/90",
        )}
      >
        {visibleText}
      </pre>
      {truncated && (
        <button
          type="button"
          onClick={() => setShowAll(true)}
          className="mt-1 inline-flex cursor-pointer items-center rounded px-2 py-0.5 text-[10px] font-medium text-primary hover:bg-accent"
        >
          {t("json.showAllLines", { count: lines.length })}
        </button>
      )}
    </div>
  );
}

function StringBlock({
  text,
  fieldKey,
  depth,
  embedded = true,
  error = false,
}: {
  text: string;
  fieldKey?: string;
  depth: number;
  embedded?: boolean;
  error?: boolean;
}) {
  const embeddedJson = useMemo(() => (depth < 4 ? parseMaybeJson(text) : undefined), [text, depth]);
  if (embeddedJson !== undefined) {
    return (
      <div className={cn(embedded ? "rounded border border-border/50 bg-background/50 p-2" : "px-2.5 py-2")}>
        <JsonNode value={embeddedJson} depth={depth + 1} />
      </div>
    );
  }
  if (isDiffText(text)) {
    return (
      <div className={cn(!embedded && "py-1")}>
        <DiffBlock text={text} embedded={embedded} />
      </div>
    );
  }
  return <TextCodeBlock text={text} fieldKey={fieldKey} error={error} embedded={embedded} />;
}

function CollapsibleBranch({
  label,
  badge,
  defaultOpen,
  children,
}: {
  label: string;
  badge: string;
  defaultOpen: boolean;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className="min-w-0">
      <button
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        aria-expanded={open}
        className="group/branch flex w-fit max-w-full cursor-pointer items-center gap-1 rounded py-0.5 text-left text-[11px] text-muted-foreground transition-colors hover:text-foreground"
      >
        <ChevronRight
          className={cn("size-3 shrink-0 transition-transform", open && "rotate-90")}
          aria-hidden="true"
        />
        <span className="truncate font-medium text-foreground/80" title={label}>
          {label}
        </span>
        <span className="shrink-0 rounded bg-muted px-1 py-px text-[10px] text-muted-foreground/80 tabular-nums">
          {badge}
        </span>
      </button>
      {open && <div className="mt-1 ml-1.5 min-w-0 border-l border-border/55 pl-2.5">{children}</div>}
    </div>
  );
}

function JsonArray({ value, depth }: { value: unknown[]; depth: number }) {
  const { t } = useTranslation("agent");
  const [showAll, setShowAll] = useState(false);

  if (!value.length) {
    return <span className="text-muted-foreground/75">[]</span>;
  }

  if (isCompactPrimitiveArray(value)) {
    return (
      <div className="flex flex-wrap gap-1">
        {value.map((item, index) => (
          <span
            key={index}
            className="inline-flex max-w-full items-center rounded border border-border/50 bg-background/70 px-1.5 py-0.5 font-mono text-[11px] break-all"
          >
            <JsonLeaf value={item} />
          </span>
        ))}
      </div>
    );
  }

  const visible = showAll ? value : value.slice(0, ARRAY_PREVIEW_LIMIT);
  const remaining = value.length - visible.length;

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      {visible.map((item, index) => {
        if (isInlineScalar(item)) {
          return (
            <div key={index} className="flex min-w-0 items-baseline gap-2">
              <span className="w-5 shrink-0 text-right text-[10px] text-muted-foreground/60 tabular-nums">
                {index + 1}
              </span>
              <span className="min-w-0 flex-1">
                <JsonLeaf value={item} />
              </span>
            </div>
          );
        }
        if (typeof item === "string") {
          return (
            <div key={index} className="min-w-0">
              <div className="mb-0.5 flex items-center justify-between gap-2 text-[10px] text-muted-foreground/70">
                <span className="tabular-nums">#{index + 1}</span>
                <CopyIconButton text={item} compact />
              </div>
              <StringBlock text={item} depth={depth + 1} embedded />
            </div>
          );
        }
        return (
          <div
            key={index}
            className="min-w-0 rounded border border-border/45 bg-background/40 px-2 py-1.5"
          >
            <div className="mb-1 text-[10px] font-medium text-muted-foreground/70 tabular-nums">
              #{index + 1}
            </div>
            <JsonNode value={item} depth={depth + 1} />
          </div>
        );
      })}
      {remaining > 0 && (
        <button
          type="button"
          onClick={() => setShowAll(true)}
          className="w-fit cursor-pointer rounded px-2 py-0.5 text-[10px] font-medium text-primary hover:bg-accent"
        >
          {t("json.showMoreItems", { count: remaining })}
        </button>
      )}
    </div>
  );
}

type ObjectSegment =
  | { kind: "scalars"; entries: Array<[string, unknown]> }
  | { kind: "complex"; key: string; value: unknown };

function partitionObjectEntries(entries: Array<[string, unknown]>): ObjectSegment[] {
  const segments: ObjectSegment[] = [];
  for (const [key, value] of entries) {
    if (isInlineScalar(value, key)) {
      const last = segments[segments.length - 1];
      if (last && last.kind === "scalars") last.entries.push([key, value]);
      else segments.push({ kind: "scalars", entries: [[key, value]] });
    } else {
      segments.push({ kind: "complex", key, value });
    }
  }
  return segments;
}

function JsonObject({ value, depth }: { value: Record<string, unknown>; depth: number }) {
  const { t } = useTranslation("agent");
  const entries = Object.entries(value);
  if (!entries.length) {
    return <span className="text-muted-foreground/75">{"{}"}</span>;
  }

  const segments = partitionObjectEntries(entries);

  return (
    <div className="flex min-w-0 flex-col gap-2">
      {segments.map((segment, segIndex) => {
        if (segment.kind === "scalars") {
          return (
            <div
              key={`s-${segIndex}`}
              className="grid min-w-0 grid-cols-[minmax(0,max-content)_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1"
            >
              {segment.entries.map(([key, item]) => (
                <div key={key} className="contents">
                  <span
                    className="max-w-[11rem] truncate text-muted-foreground"
                    title={key}
                  >
                    {key}
                  </span>
                  <span className="min-w-0">
                    <JsonLeaf value={item} />
                  </span>
                </div>
              ))}
            </div>
          );
        }

        const { key, value: item } = segment;

        if (typeof item === "string") {
          const embeddedJson = depth < 4 ? parseMaybeJson(item) : undefined;
          const lineCount = countLines(item);
          const metaBadge = embeddedJson
            ? "JSON"
            : isDiffText(item)
              ? t("json.diffLabel")
              : lineCount > 1
                ? t("json.lines", { count: lineCount })
                : null;
          return (
            <div key={key} className="group/field flex min-w-0 flex-col gap-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-1.5">
                  <span className="truncate font-medium text-muted-foreground" title={key}>
                    {key}
                  </span>
                  {metaBadge && (
                    <span className="shrink-0 rounded bg-muted px-1 py-px text-[10px] text-muted-foreground/80">
                      {metaBadge}
                    </span>
                  )}
                </div>
                <CopyIconButton
                  text={item}
                  compact
                  className="opacity-0 transition-opacity group-hover/field:opacity-100 focus-visible:opacity-100"
                />
              </div>
              <StringBlock text={item} fieldKey={key} depth={depth + 1} embedded />
            </div>
          );
        }

        if (isCompactPrimitiveArray(item)) {
          return (
            <div key={key} className="flex min-w-0 flex-col gap-1">
              <div className="flex items-center gap-1.5">
                <span className="truncate font-medium text-muted-foreground" title={key}>
                  {key}
                </span>
                {item.length > 1 && (
                  <span className="shrink-0 rounded bg-muted px-1 py-px text-[10px] text-muted-foreground/80 tabular-nums">
                    [ {item.length} ]
                  </span>
                )}
              </div>
              <JsonArray value={item} depth={depth + 1} />
            </div>
          );
        }

        if (Array.isArray(item)) {
          const defaultOpen = depth < 2 && item.length <= 15;
          return (
            <CollapsibleBranch
              key={key}
              label={key}
              badge={`[ ${item.length} ]`}
              defaultOpen={defaultOpen}
            >
              <JsonArray value={item} depth={depth + 1} />
            </CollapsibleBranch>
          );
        }

        if (isPlainObject(item)) {
          const count = Object.keys(item).length;
          const defaultOpen = depth < 2 && count <= 15;
          return (
            <CollapsibleBranch
              key={key}
              label={key}
              badge={`{ ${count} }`}
              defaultOpen={defaultOpen}
            >
              <JsonObject value={item} depth={depth + 1} />
            </CollapsibleBranch>
          );
        }

        return null;
      })}
    </div>
  );
}

function JsonNode({ value, depth }: { value: unknown; depth: number }) {
  if (typeof value !== "object" || value === null) {
    return <JsonLeaf value={value} />;
  }
  if (Array.isArray(value)) {
    return <JsonArray value={value} depth={depth} />;
  }
  return <JsonObject value={value as Record<string, unknown>} depth={depth} />;
}

/** Render a tool call / result payload with adaptive full-width layout,
 *  syntax/diff styling, Raw JSON toggle, copy action, and height expansion. */
export function ToolPayloadView({
  value,
  fallback,
  error = false,
}: {
  value: object | undefined;
  fallback: string;
  error?: boolean;
}) {
  const { t } = useTranslation("agent");
  const [rawMode, setRawMode] = useState(false);
  const [expandedHeight, setExpandedHeight] = useState(false);
  const [overflows, setOverflows] = useState(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  const prettyJson = useMemo(
    () => (value !== undefined ? JSON.stringify(value, null, 2) : fallback),
    [value, fallback],
  );

  // Fast-path detection for common single-field payloads like `{ code: "..." }` or `{ path: "a.ts" }`.
  const singleEntry = useMemo(() => {
    if (!isPlainObject(value)) return null;
    const entries = Object.entries(value);
    return entries.length === 1 ? entries[0] : null;
  }, [value]);

  const singleBlockString =
    singleEntry && typeof singleEntry[1] === "string" && !isInlineScalar(singleEntry[1], singleEntry[0])
      ? { key: singleEntry[0], text: singleEntry[1] }
      : null;

  const singleInlineScalar =
    singleEntry && isInlineScalar(singleEntry[1], singleEntry[0])
      ? { key: singleEntry[0], value: singleEntry[1] }
      : null;

  const isShortPlainText =
    value === undefined && !fallback.includes("\n") && fallback.length <= 96 && !isDiffText(fallback);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) {
      setOverflows(false);
      return;
    }
    const measure = () => {
      if (!expandedHeight) {
        setOverflows(el.scrollHeight > el.clientHeight + 4);
      }
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [value, fallback, rawMode, expandedHeight]);

  // Compact single-line plain text (e.g. "ok", "/tmp", "boom").
  if (isShortPlainText) {
    return (
      <div
        data-tool-payload=""
        className={cn(
          "group/payload flex min-w-0 items-start justify-between gap-2 rounded-md border px-2.5 py-1.5 font-mono text-[11px] leading-[1.55]",
          error
            ? "border-destructive/35 bg-destructive/5 text-destructive"
            : "border-border/55 bg-muted/25 text-foreground/90",
        )}
      >
        <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">{fallback}</span>
        <CopyIconButton
          text={fallback}
          compact
          className="shrink-0 opacity-0 transition-opacity group-hover/payload:opacity-100 focus-visible:opacity-100"
        />
      </div>
    );
  }

  // Compact single-key inline scalar (e.g. `{ command: "ls" }`, `{ path: "a.ts" }`).
  if (singleInlineScalar && !rawMode) {
    return (
      <div
        data-tool-payload=""
        className={cn(
          "group/payload flex min-w-0 items-baseline justify-between gap-2 rounded-md border px-2.5 py-1.5 font-mono text-[11px] leading-[1.55]",
          error ? "border-destructive/35 bg-destructive/5" : "border-border/55 bg-muted/25",
        )}
      >
        <div className="flex min-w-0 flex-1 items-baseline gap-2.5">
          <span className="max-w-[11rem] shrink-0 truncate text-muted-foreground" title={singleInlineScalar.key}>
            {singleInlineScalar.key}
          </span>
          <span className="min-w-0 flex-1">
            <JsonLeaf value={singleInlineScalar.value} />
          </span>
        </div>
        <div className="flex shrink-0 items-center gap-0.5 opacity-0 transition-opacity group-hover/payload:opacity-100 focus-within:opacity-100">
          <button
            type="button"
            onClick={() => setRawMode(true)}
            title={t("json.showRaw")}
            className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <Code2 className="size-3" />
          </button>
          <CopyIconButton
            text={typeof singleInlineScalar.value === "string" ? singleInlineScalar.value : prettyJson}
            compact
          />
        </div>
      </div>
    );
  }

  // Header metadata for full card mode.
  let headerTitle: string;
  let headerMeta: string | null = null;
  if (value === undefined) {
    const lineCount = countLines(fallback);
    headerTitle = isDiffText(fallback)
      ? t("json.diffLabel")
      : error
        ? t("json.errorLabel")
        : t("json.textLabel");
    if (lineCount > 1) headerMeta = t("json.lines", { count: lineCount });
  } else if (singleBlockString && !rawMode) {
    const embeddedJson = parseMaybeJson(singleBlockString.text);
    const lineCount = countLines(singleBlockString.text);
    headerTitle = singleBlockString.key;
    headerMeta = embeddedJson
      ? "JSON"
      : isDiffText(singleBlockString.text)
        ? t("json.diffLabel")
        : lineCount > 1
          ? t("json.lines", { count: lineCount })
          : null;
  } else if (rawMode) {
    headerTitle = "JSON";
    headerMeta = Array.isArray(value)
      ? t("json.items", { count: value.length })
      : t("json.fields", { count: Object.keys(value).length });
  } else if (Array.isArray(value)) {
    headerTitle = t("json.items", { count: value.length });
  } else {
    headerTitle = t("json.fields", { count: Object.keys(value).length });
  }

  const copyPayload =
    value === undefined
      ? fallback
      : !rawMode && singleBlockString
        ? singleBlockString.text
        : prettyJson;

  return (
    <div
      data-tool-payload=""
      className={cn(
        "min-w-0 overflow-hidden rounded-md border font-mono text-[11px] leading-[1.55]",
        error ? "border-destructive/35 bg-destructive/5" : "border-border/60 bg-muted/25",
      )}
    >
      <div
        className={cn(
          "flex items-center justify-between gap-2 border-b px-2.5 py-1 text-[10px] text-muted-foreground",
          error ? "border-destructive/25 bg-destructive/10" : "border-border/45 bg-muted/45",
        )}
      >
        <div className="flex min-w-0 items-center gap-1.5">
          <span className={cn("truncate font-medium", error ? "text-destructive" : "text-foreground/80")}>
            {headerTitle}
          </span>
          {headerMeta && <span className="shrink-0 text-muted-foreground/75">· {headerMeta}</span>}
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {value !== undefined && (
            <button
              type="button"
              onClick={() => setRawMode((prev) => !prev)}
              className={cn(
                "inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[10px] transition-colors hover:bg-accent hover:text-foreground",
                rawMode ? "bg-accent text-foreground" : "text-muted-foreground",
              )}
            >
              <Code2 className="size-3 shrink-0" />
              <span>{rawMode ? t("json.showStructured") : t("json.showRaw")}</span>
            </button>
          )}
          {(overflows || expandedHeight) && (
            <button
              type="button"
              onClick={() => setExpandedHeight((prev) => !prev)}
              className="inline-flex cursor-pointer items-center gap-1 rounded px-1.5 py-0.5 text-[10px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              {expandedHeight ? (
                <Minimize2 className="size-3 shrink-0" />
              ) : (
                <Maximize2 className="size-3 shrink-0" />
              )}
              <span>{expandedHeight ? t("json.collapse") : t("json.expand")}</span>
            </button>
          )}
          <CopyIconButton text={copyPayload} />
        </div>
      </div>

      <div
        ref={scrollRef}
        className={cn(
          "min-w-0 overflow-y-auto",
          expandedHeight ? "max-h-[70vh]" : "max-h-72",
        )}
      >
        {value === undefined ? (
          isDiffText(fallback) ? (
            <div className="py-1">
              <DiffBlock text={fallback} />
            </div>
          ) : (
            <TextCodeBlock text={fallback} error={error} />
          )
        ) : rawMode ? (
          <pre className="m-0 overflow-x-auto bg-[var(--code-block-bg)] px-2.5 py-2 whitespace-pre text-foreground/90">
            {prettyJson}
          </pre>
        ) : singleBlockString ? (
          <div className="bg-[var(--code-block-bg)]">
            <StringBlock
              text={singleBlockString.text}
              fieldKey={singleBlockString.key}
              depth={0}
              embedded={false}
              error={error}
            />
          </div>
        ) : (
          <div className="px-2.5 py-2">
            <JsonNode value={value} depth={0} />
          </div>
        )}
      </div>
    </div>
  );
}

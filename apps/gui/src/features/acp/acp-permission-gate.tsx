import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Check,
  ChevronRight,
  Copy,
  FileInput,
  FilePenLine,
  FileText,
  Folder,
  Globe,
  LoaderCircle,
  Search,
  ShieldAlert,
  ShieldCheck,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { ToolPayloadView, copyText } from "@/features/agent";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { respondAcpPermission } from "./acp-api";
import { reportAcpSessionError } from "./acp-inspector";
import type { PendingPermission, PermissionDecision, PermissionOption } from "./acp-types";

type PermissionKindKey =
  | "execute"
  | "edit"
  | "delete"
  | "move"
  | "read"
  | "search"
  | "fetch"
  | "other";

const COMMAND_KEYS = ["CommandLine", "command", "cmd", "script"] as const;
const SUMMARY_KEYS = ["toolSummary", "summary", "description", "reason"] as const;
const CWD_KEYS = ["Cwd", "cwd", "workdir", "working_directory", "workingDirectory"] as const;
const PATH_KEYS = ["path", "file_path", "Path", "TargetFile", "filePath", "AbsolutePath"] as const;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseRawObject(raw: unknown): Record<string, unknown> | null {
  if (isPlainObject(raw)) return raw;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      try {
        const parsed: unknown = JSON.parse(trimmed);
        if (isPlainObject(parsed)) return parsed;
      } catch {
        return null;
      }
    }
  }
  return null;
}

function pickString(
  obj: Record<string, unknown> | null,
  keys: readonly string[],
): { key: string; value: string } | null {
  if (!obj) return null;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "string" && raw.trim()) {
      return { key, value: raw.trim() };
    }
  }
  return null;
}

function normalizeText(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

function extractDiffText(obj: Record<string, unknown> | null): string | null {
  if (!obj) return null;
  const direct = pickString(obj, ["diff", "patch"]);
  if (direct) return direct.value;

  const pairs: ReadonlyArray<[string, string]> = [
    ["old_string", "new_string"],
    ["oldText", "newText"],
    ["Target", "Replacement"],
    ["old_text", "new_text"],
  ];
  for (const [oldKey, newKey] of pairs) {
    const oldVal = obj[oldKey];
    const newVal = obj[newKey];
    if (typeof oldVal === "string" && typeof newVal === "string") {
      const lines: string[] = [];
      for (const line of oldVal.split(/\r?\n/)) lines.push(`- ${line}`);
      for (const line of newVal.split(/\r?\n/)) lines.push(`+ ${line}`);
      return lines.join("\n");
    }
  }
  return null;
}

function inferKind(permission: PendingPermission, obj: Record<string, unknown> | null): PermissionKindKey {
  const rawKind = (permission.kind ?? "").toLowerCase();
  if (
    rawKind === "execute" ||
    rawKind === "edit" ||
    rawKind === "delete" ||
    rawKind === "move" ||
    rawKind === "read" ||
    rawKind === "search" ||
    rawKind === "fetch"
  ) {
    return rawKind;
  }
  if (pickString(obj, COMMAND_KEYS)) return "execute";
  if (extractDiffText(obj)) return "edit";
  if (pickString(obj, ["url", "uri"])) return "fetch";
  if (pickString(obj, ["query", "pattern"])) return "search";
  return "other";
}

function KindIcon({ kind, className }: { kind: PermissionKindKey; className?: string }) {
  switch (kind) {
    case "execute":
      return <Terminal className={className} aria-hidden="true" />;
    case "edit":
      return <FilePenLine className={className} aria-hidden="true" />;
    case "delete":
      return <Trash2 className={className} aria-hidden="true" />;
    case "move":
      return <FileInput className={className} aria-hidden="true" />;
    case "read":
      return <FileText className={className} aria-hidden="true" />;
    case "search":
      return <Search className={className} aria-hidden="true" />;
    case "fetch":
      return <Globe className={className} aria-hidden="true" />;
    default:
      return <ShieldAlert className={className} aria-hidden="true" />;
  }
}

function InlineDiffPreview({ text }: { text: string }) {
  const lines = useMemo(() => text.split(/\r?\n/), [text]);
  return (
    <div className="max-h-52 overflow-auto rounded-lg border border-border/70 bg-[var(--code-block-bg)] py-1 font-mono text-[11px] leading-[1.55]">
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

function CommandCopyButton({ command }: { command: string }) {
  const { t } = useTranslation("acp");
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const handleCopy = () => {
    void copyText(command).then(() => {
      setCopied(true);
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => setCopied(false), 1400);
    });
  };

  const label = copied ? t("permissions.copied") : t("permissions.copyCommand");
  return (
    <button
      type="button"
      onClick={handleCopy}
      title={label}
      aria-label={label}
      className={cn(
        "inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground opacity-0 transition-all hover:bg-accent hover:text-foreground group-hover/cmd:opacity-100 focus-visible:opacity-100",
        copied && "opacity-100 text-emerald-600 dark:text-emerald-400",
      )}
    >
      {copied ? <Check className="size-3.5" aria-hidden="true" /> : <Copy className="size-3.5" aria-hidden="true" />}
    </button>
  );
}

function partitionOptions(options: PermissionOption[]) {
  const allow: PermissionOption[] = [];
  const reject: PermissionOption[] = [];
  const other: PermissionOption[] = [];
  for (const option of options) {
    if (option.kind.startsWith("allow")) allow.push(option);
    else if (option.kind.startsWith("reject")) reject.push(option);
    else other.push(option);
  }
  const primaryAllow =
    allow.find((opt) => opt.kind === "allow_once") ?? allow[0] ?? null;
  const secondaryAllow = allow.filter((opt) => opt !== primaryAllow);
  return { primaryAllow, secondaryAllow, reject, other };
}

/**
 * Orca-inspired inline permission approval card at the tail of an ACP turn.
 *
 * Extracts human-readable intent (command line, summary, target paths, diff)
 * so routine shell & edit approvals never dump duplicate raw JSON, while
 * keeping full structured parameters one click away.
 */
export function AcpPermissionGate({
  permission,
  sessionId,
  queueIndex,
  queueTotal,
  onResolved,
}: {
  permission: PendingPermission;
  sessionId: string;
  queueIndex?: number;
  queueTotal?: number;
  onResolved: () => void;
}) {
  const { t } = useTranslation("acp");
  const [submittingKey, setSubmittingKey] = useState<string | null>(null);
  const [showDetails, setShowDetails] = useState(false);

  const submitting = submittingKey !== null;

  const answer = async (key: string, decision: PermissionDecision) => {
    if (submitting) return;
    setSubmittingKey(key);
    try {
      await respondAcpPermission(sessionId, permission.request_id, decision);
      onResolved();
    } catch (cause) {
      reportAcpSessionError(sessionId, cause);
    } finally {
      setSubmittingKey(null);
    }
  };

  const presentation = useMemo(() => {
    const rawObj = parseRawObject(permission.raw_input);
    const kind = inferKind(permission, rawObj);
    const commandEntry = pickString(rawObj, COMMAND_KEYS);
    const summaryEntry = pickString(rawObj, SUMMARY_KEYS);
    const cwdEntry = pickString(rawObj, CWD_KEYS);
    const pathEntry = pickString(rawObj, PATH_KEYS);
    const diffText = extractDiffText(rawObj);

    const rawTitle = permission.title.trim();
    const argv = rawObj?.argv;
    const command = commandEntry?.value
      ?? (Array.isArray(argv) && argv.every((arg) => typeof arg === "string") ? JSON.stringify(argv) : null)
      ?? (kind === "execute" && rawTitle ? rawTitle : null);
    const titleDuplicatesCommand =
      Boolean(command) && normalizeText(rawTitle) === normalizeText(command ?? "");
    const titleDuplicatesSummary =
      Boolean(summaryEntry?.value) &&
      normalizeText(rawTitle) === normalizeText(summaryEntry?.value ?? "");

    // Choose a concise header title without duplicating the command line.
    const heading = titleDuplicatesCommand
      ? summaryEntry?.value || t(`permissions.kinds.${kind}`)
      : rawTitle || summaryEntry?.value || t("permissions.gateTitle");

    // Show summary as a secondary line only when it adds distinct context.
    const subtitle =
      summaryEntry?.value &&
      !titleDuplicatesCommand &&
      !titleDuplicatesSummary &&
      normalizeText(summaryEntry.value) !== normalizeText(heading)
        ? summaryEntry.value
        : null;

    // Deduplicated locations list combining wire locations and path input fields.
    const locations: string[] = [];
    const seen = new Set<string>();
    for (const loc of permission.locations) {
      const formatted = `${loc.path}${loc.line != null ? `:${loc.line}` : ""}`;
      if (!seen.has(formatted)) {
        seen.add(formatted);
        locations.push(formatted);
      }
    }
    if (pathEntry?.value && !seen.has(pathEntry.value)) {
      const alreadyPrefix = locations.some((item) => item.startsWith(`${pathEntry.value}:`));
      if (!alreadyPrefix) {
        seen.add(pathEntry.value);
        locations.push(pathEntry.value);
      }
    }

    const hasHeroPreview = Boolean(command || diffText);
    const rawFallback =
      permission.raw_input === undefined || permission.raw_input === null
        ? ""
        : typeof permission.raw_input === "string"
          ? permission.raw_input
          : JSON.stringify(permission.raw_input, null, 2);
    const rawValue: object | undefined = rawObj ?? (Array.isArray(permission.raw_input) ? permission.raw_input : undefined);
    const rawFieldCount = rawObj ? Object.keys(rawObj).length : 0;

    return {
      kind,
      heading,
      subtitle,
      command,
      cwd: cwdEntry?.value ?? null,
      locations,
      diffText,
      hasHeroPreview,
      hasRawInput: permission.raw_input !== undefined && permission.raw_input !== null && rawFallback.trim().length > 0,
      rawValue,
      rawFallback,
      rawFieldCount,
    };
  }, [permission, t]);

  const { primaryAllow, secondaryAllow, reject, other } = useMemo(
    () => partitionOptions(permission.options),
    [permission.options],
  );
  const hasRejectOption = reject.length > 0;
  const kindLabel = t(`permissions.kinds.${presentation.kind}`);

  return (
    <section
      data-acp-permission-gate={permission.request_id}
      role="region"
      aria-label={t("permissions.gateTitle")}
      className="overflow-hidden rounded-xl border border-border bg-card text-card-foreground shadow-sm max-md:sticky max-md:bottom-2 max-md:z-10 max-md:shadow-md"
    >
      {/* Subtle amber accent hairline signaling an active decision gate */}
      <div
        aria-hidden="true"
        className="h-[2px] w-full bg-gradient-to-r from-amber-500/80 via-amber-500/40 to-transparent"
      />

      {/* Header: icon, human-readable intent, status pill, unobtrusive dismiss */}
      <div className="flex items-start gap-2.5 border-b border-border/60 bg-muted/25 px-3.5 py-2.5">
        <div className="grid size-6 shrink-0 place-items-center rounded-md border border-amber-500/25 bg-amber-500/10 text-amber-600 dark:text-amber-400">
          <KindIcon kind={presentation.kind} className="size-3.5" />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex min-h-6 flex-wrap items-center gap-x-2 gap-y-0.5">
            <h4 className="min-w-0 text-[13px] font-medium leading-snug text-foreground break-words">
              {presentation.heading}
            </h4>
          </div>
          {presentation.subtitle && (
            <p className="mt-0.5 text-[11px] leading-snug text-muted-foreground break-words">
              {presentation.subtitle}
            </p>
          )}
        </div>
        <div className="flex min-h-6 shrink-0 items-center gap-1.5">
          {queueTotal !== undefined && queueTotal > 1 && queueIndex !== undefined && (
            <span className="rounded-full border border-border/70 bg-muted/60 px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-muted-foreground">
              {queueIndex + 1}/{queueTotal}
            </span>
          )}
          <span
            className="inline-flex items-center gap-1.5 rounded-full border border-amber-500/25 bg-amber-500/10 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300"
            title={t("permissions.gateTitle")}
          >
            <span className="size-1.5 rounded-full bg-amber-500 animate-pulse" aria-hidden="true" />
            {kindLabel}
          </span>
          {hasRejectOption && (
            <Button
              size="icon-xs"
              variant="ghost"
              className="text-muted-foreground hover:text-foreground max-md:min-h-9 max-md:px-3"
              disabled={submitting}
              aria-label={t("permissions.cancelDecision")}
              title={t("permissions.cancelDecision")}
              onClick={() => void answer("cancel", { outcome: "cancelled" })}
            >
              {submittingKey === "cancel" ? (
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
              ) : (
                <X className="size-3.5" aria-hidden="true" />
              )}
            </Button>
          )}
        </div>
      </div>

      {/* Body: focused command / diff / locations preview + collapsible raw details */}
      {(presentation.command ||
        presentation.diffText ||
        presentation.locations.length > 0 ||
        presentation.hasRawInput) && (
        <div className="space-y-2.5 px-3.5 py-3">
          {presentation.command && (
            <div className="group/cmd overflow-hidden rounded-lg border border-border/70 bg-[var(--code-block-bg)]">
              {presentation.cwd && (
                <div className="flex items-center gap-1.5 border-b border-border/50 px-2.5 py-1 font-mono text-[10px] text-muted-foreground">
                  <Folder className="size-3 shrink-0 opacity-70" aria-hidden="true" />
                  <span className="truncate" title={presentation.cwd}>
                    {presentation.cwd}
                  </span>
                </div>
              )}
              <div className="flex items-start gap-2 px-3 py-2 font-mono text-xs leading-relaxed">
                <span className="select-none text-muted-foreground/65" aria-hidden="true">
                  $
                </span>
                <code className="min-w-0 flex-1 overflow-x-auto whitespace-pre-wrap break-words text-foreground">
                  {presentation.command}
                </code>
                <CommandCopyButton command={presentation.command} />
              </div>
            </div>
          )}

          {presentation.locations.length > 0 && (
            <div className="flex flex-wrap gap-1.5">
              {presentation.locations.map((loc) => (
                <span
                  key={loc}
                  title={loc}
                  className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/60 bg-muted/40 px-2 py-0.5 font-mono text-[11px] text-muted-foreground"
                >
                  <FileText className="size-3 shrink-0 opacity-70" aria-hidden="true" />
                  <span className="truncate">{loc}</span>
                </span>
              ))}
            </div>
          )}

          {presentation.diffText && <InlineDiffPreview text={presentation.diffText} />}

          {!presentation.hasHeroPreview && presentation.hasRawInput && (
            <ToolPayloadView value={presentation.rawValue} fallback={presentation.rawFallback} />
          )}

          {presentation.hasHeroPreview && presentation.hasRawInput && (
            <div className="min-w-0">
              <button
                type="button"
                onClick={() => setShowDetails((prev) => !prev)}
                aria-expanded={showDetails}
                className="inline-flex cursor-pointer items-center gap-1 text-[11px] text-muted-foreground transition-colors hover:text-foreground"
              >
                <ChevronRight
                  className={cn("size-3 shrink-0 transition-transform", showDetails && "rotate-90")}
                  aria-hidden="true"
                />
                <span>{t("permissions.rawDetails")}</span>
                {presentation.rawFieldCount > 0 && (
                  <span className="rounded bg-muted px-1 py-px text-[10px] tabular-nums text-muted-foreground/80">
                    {presentation.rawFieldCount}
                  </span>
                )}
              </button>
              {showDetails && (
                <div className="mt-2">
                  <ToolPayloadView value={presentation.rawValue} fallback={presentation.rawFallback} />
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Footer: clear decision hierarchy (reject/cancel left, allow actions right) */}
      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 bg-muted/20 px-3.5 py-2.5">
        <div className="flex flex-wrap items-center gap-1.5">
          {reject.map((option) => (
            <Button
              key={option.option_id}
              size="sm"
              variant="outline"
              disabled={submitting}
              className="border-border/80 text-muted-foreground hover:border-destructive/45 hover:bg-destructive/10 hover:text-destructive max-md:min-h-9 max-md:px-3"
              onClick={() =>
                void answer(option.option_id, { outcome: "selected", option_id: option.option_id })
              }
            >
              {submittingKey === option.option_id ? (
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
              ) : (
                <X className="size-3.5" aria-hidden="true" />
              )}
              {option.name}
            </Button>
          ))}
          {!hasRejectOption && (
            <Button
              size="sm"
              variant="ghost"
              disabled={submitting}
              className="text-muted-foreground hover:text-foreground max-md:min-h-9 max-md:px-3"
              onClick={() => void answer("cancel", { outcome: "cancelled" })}
            >
              {submittingKey === "cancel" && (
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
              )}
              {t("permissions.cancelDecision")}
            </Button>
          )}
          {other.map((option) => (
            <Button
              key={option.option_id}
              size="sm"
              variant="outline"
              disabled={submitting}
              onClick={() =>
                void answer(option.option_id, { outcome: "selected", option_id: option.option_id })
              }
            >
              {submittingKey === option.option_id && (
                <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
              )}
              {option.name}
            </Button>
          ))}
        </div>

        {(secondaryAllow.length > 0 || primaryAllow) && (
          <div className="ml-auto flex flex-wrap items-center gap-1.5">
            {secondaryAllow.map((option) => (
              <Button
                key={option.option_id}
                size="sm"
                variant="outline"
                disabled={submitting}
                className="border-border/80 hover:border-primary/40 hover:bg-primary/10 max-md:min-h-9 max-md:px-3"
                onClick={() =>
                  void answer(option.option_id, {
                    outcome: "selected",
                    option_id: option.option_id,
                  })
                }
              >
                {submittingKey === option.option_id ? (
                  <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <ShieldCheck className="size-3.5 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
                )}
                {option.name}
              </Button>
            ))}
            {primaryAllow && (
              <Button
                key={primaryAllow.option_id}
                size="sm"
                variant="default"
                disabled={submitting}
                className="max-md:min-h-9 max-md:px-3"
                onClick={() =>
                  void answer(primaryAllow.option_id, {
                    outcome: "selected",
                    option_id: primaryAllow.option_id,
                  })
                }
              >
                {submittingKey === primaryAllow.option_id ? (
                  <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <Check className="size-3.5" aria-hidden="true" />
                )}
                {primaryAllow.name}
              </Button>
            )}
          </div>
        )}
      </div>
    </section>
  );
}

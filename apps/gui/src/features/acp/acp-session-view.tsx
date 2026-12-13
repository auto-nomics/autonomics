import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  Brain,
  Check,
  CheckCircle2,
  ChevronDown,
  Circle,
  Copy,
  FileCode2,
  FileText,
  Folder,
  Globe,
  ListTodo,
  Loader2,
  Pencil,
  Plug,
  Search,
  Send,
  ShieldAlert,
  ShieldCheck,
  Square,
  Terminal,
  Wrench,
  XCircle,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import {
  cancelAcpTurn,
  respondAcpPermission,
  sendAcpPrompt,
  setAcpConfigOption,
  setAcpMode,
  setAcpModel,
  stopAcpSession,
  updateAcpSession,
} from "./acp-api";
import { useAcpMarkdown } from "./acp-markdown";
import { loadAcpSessionDetail, useAcpState } from "./acp-store";
import type {
  ConfigOption,
  PendingPermission,
  PermissionMode,
  PlanEntry,
  SessionStatus,
  StoredSessionEvent,
} from "./acp-types";

const compactSelectClass =
  "h-7 max-w-[11rem] rounded-md border border-input bg-background px-2 text-xs";

function statusTone(status: SessionStatus): string {
  switch (status) {
    case "running":
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
    case "starting":
      return "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300";
    case "waiting_permission":
      return "border-amber-500/40 bg-amber-500/15 text-amber-800 dark:text-amber-300";
    case "idle":
      return "border-emerald-500/30 bg-emerald-500/5 text-emerald-700 dark:text-emerald-300";
    case "error":
      return "border-destructive/40 bg-destructive/10 text-destructive";
    case "stopped":
    default:
      return "border-border bg-muted text-muted-foreground";
  }
}

function ToolKindIcon({ kind }: { kind?: string | null }) {
  switch (kind) {
    case "read":
      return <FileText className="size-3.5 shrink-0 text-sky-600 dark:text-sky-400" />;
    case "edit":
    case "delete":
    case "move":
      return <FileCode2 className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" />;
    case "execute":
      return <Terminal className="size-3.5 shrink-0 text-purple-600 dark:text-purple-400" />;
    case "search":
      return <Search className="size-3.5 shrink-0 text-indigo-600 dark:text-indigo-400" />;
    case "fetch":
      return <Globe className="size-3.5 shrink-0 text-teal-600 dark:text-teal-400" />;
    case "think":
      return <Brain className="size-3.5 shrink-0 text-muted-foreground" />;
    default:
      return <Wrench className="size-3.5 shrink-0 text-muted-foreground" />;
  }
}

function ToolStatusBadge({ status }: { status?: string | null }) {
  if (status === "completed") {
    return <CheckCircle2 className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />;
  }
  if (status === "failed") {
    return <XCircle className="size-3.5 shrink-0 text-destructive" />;
  }
  return <Loader2 className="size-3.5 shrink-0 animate-spin text-primary" />;
}

function AssistantMarkdownBlock({
  text,
  streaming,
}: {
  text: string;
  streaming?: boolean;
}) {
  const { t } = useTranslation("acp");
  const html = useAcpMarkdown(text, streaming);
  const [copied, setCopied] = useState(false);

  const handleCopy = () => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div className="group relative max-w-full rounded-lg border bg-card/60 px-4 py-3 text-sm">
      {!streaming && (
        <Button
          size="xs"
          variant="ghost"
          onClick={handleCopy}
          className="absolute right-2 top-2 h-6 px-1.5 text-[11px] opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
        >
          {copied ? <Check className="size-3" /> : <Copy className="size-3" />}
          <span>{copied ? t("session.copied") : t("session.copy")}</span>
        </Button>
      )}
      {html ? (
        <div
          className="prose prose-sm dark:prose-invert max-w-none break-words [&>pre]:overflow-x-auto"
          dangerouslySetInnerHTML={{ __html: html }}
        />
      ) : (
        <p className="whitespace-pre-wrap break-words">{text}</p>
      )}
    </div>
  );
}

function ThoughtBlock({ text, streaming }: { text: string; streaming?: boolean }) {
  const { t } = useTranslation("acp");
  const [open, setOpen] = useState(Boolean(streaming));
  return (
    <div className="rounded-md border border-dashed bg-muted/30 px-3 py-2 text-xs">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center gap-1.5 text-left font-medium text-muted-foreground hover:text-foreground"
      >
        <Brain className="size-3.5 shrink-0" />
        <span>{t("session.thoughtTitle")}</span>
        {streaming && <Loader2 className="size-3 animate-spin" />}
        <span className="flex-1" />
        <ChevronDown
          className={cn("size-3.5 transition-transform", open && "rotate-180")}
        />
      </button>
      {open && (
        <p className="mt-1.5 whitespace-pre-wrap break-words font-mono text-[11px] text-muted-foreground">
          {text}
        </p>
      )}
    </div>
  );
}

function InlineDiffBlock({
  path,
  oldText,
  newText,
}: {
  path?: string;
  oldText?: string | null;
  newText?: string | null;
}) {
  const { t } = useTranslation("acp");
  const oldLines = (oldText ?? "").split("\n");
  const newLines = (newText ?? "").split("\n");
  return (
    <div className="overflow-hidden rounded border bg-background text-[11px] font-mono">
      <div className="flex items-center justify-between border-b bg-muted/50 px-2 py-1 text-muted-foreground">
        <span className="truncate">{path || t("session.toolDiff")}</span>
        {oldText == null && (
          <Badge variant="outline" className="h-4 px-1 text-[10px]">
            {t("session.newFileDiff")}
          </Badge>
        )}
      </div>
      <div className="max-h-60 overflow-auto p-2 leading-relaxed">
        {oldText &&
          oldLines.slice(0, 80).map((line, i) => (
            <div
              key={`old-${i}`}
              className="bg-destructive/10 px-1 text-destructive whitespace-pre-wrap break-all"
            >
              - {line}
            </div>
          ))}
        {newText &&
          newLines.slice(0, 80).map((line, i) => (
            <div
              key={`new-${i}`}
              className="bg-emerald-500/10 px-1 text-emerald-700 dark:text-emerald-300 whitespace-pre-wrap break-all"
            >
              + {line}
            </div>
          ))}
      </div>
    </div>
  );
}

function ToolCallCard({ toolCall }: { toolCall: any }) {
  const { t } = useTranslation("acp");
  const [expanded, setExpanded] = useState(
    () =>
      toolCall?.status === "failed" ||
      (Array.isArray(toolCall?.content) &&
        toolCall.content.some((c: any) => c?.type === "diff")),
  );
  const title =
    typeof toolCall?.title === "string" && toolCall.title.trim()
      ? toolCall.title
      : toolCall?.toolCallId || "Tool call";
  const kind = typeof toolCall?.kind === "string" ? toolCall.kind : null;
  const status = typeof toolCall?.status === "string" ? toolCall.status : "in_progress";
  const locations: Array<{ path?: string; line?: number }> = Array.isArray(
    toolCall?.locations,
  )
    ? toolCall.locations
    : [];
  const contentBlocks: any[] = Array.isArray(toolCall?.content) ? toolCall.content : [];
  const hasDetails =
    locations.length > 0 ||
    contentBlocks.length > 0 ||
    toolCall?.rawInput !== undefined ||
    toolCall?.rawOutput !== undefined;

  return (
    <div className="rounded-md border bg-muted/20 text-xs">
      <button
        type="button"
        disabled={!hasDetails}
        onClick={() => setExpanded((v: boolean) => !v)}
        className="flex w-full items-center gap-2 px-3 py-2 text-left hover:bg-accent/40 disabled:cursor-default"
      >
        <ToolStatusBadge status={status} />
        <ToolKindIcon kind={kind} />
        <span className="min-w-0 flex-1 truncate font-medium text-foreground">
          {title}
        </span>
        {kind && (
          <Badge variant="outline" className="h-4 px-1.5 text-[10px] font-mono">
            {kind}
          </Badge>
        )}
        {hasDetails && (
          <ChevronDown
            className={cn(
              "size-3.5 shrink-0 text-muted-foreground transition-transform",
              expanded && "rotate-180",
            )}
          />
        )}
      </button>

      {expanded && hasDetails && (
        <div className="space-y-2 border-t px-3 py-2.5">
          {locations.length > 0 && (
            <div className="flex flex-wrap gap-1.5">
              {locations.map((loc, i) => (
                <code
                  key={i}
                  className="rounded bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground"
                >
                  {loc.path}
                  {loc.line != null ? `:${loc.line}` : ""}
                </code>
              ))}
            </div>
          )}

          {contentBlocks.map((block, idx) => {
            if (block?.type === "diff") {
              return (
                <InlineDiffBlock
                  key={idx}
                  path={block.path}
                  oldText={block.oldText}
                  newText={block.newText}
                />
              );
            }
            const text =
              block?.content?.text ??
              (typeof block?.text === "string" ? block.text : null);
            if (text) {
              return (
                <pre
                  key={idx}
                  className="max-h-56 overflow-auto rounded border bg-background p-2 font-mono text-[11px] whitespace-pre-wrap break-words"
                >
                  {text}
                </pre>
              );
            }
            return null;
          })}

          {toolCall?.rawInput !== undefined && (
            <details>
              <summary className="cursor-pointer font-medium text-muted-foreground">
                {t("session.toolInput")}
              </summary>
              <pre className="mt-1 max-h-48 overflow-auto rounded bg-background p-2 font-mono text-[11px] whitespace-pre-wrap break-all">
                {typeof toolCall.rawInput === "string"
                  ? toolCall.rawInput
                  : JSON.stringify(toolCall.rawInput, null, 2)}
              </pre>
            </details>
          )}

          {toolCall?.rawOutput !== undefined && (
            <details>
              <summary className="cursor-pointer font-medium text-muted-foreground">
                {t("session.toolOutput")}
              </summary>
              <pre className="mt-1 max-h-48 overflow-auto rounded bg-background p-2 font-mono text-[11px] whitespace-pre-wrap break-all">
                {typeof toolCall.rawOutput === "string"
                  ? toolCall.rawOutput
                  : JSON.stringify(toolCall.rawOutput, null, 2)}
              </pre>
            </details>
          )}
        </div>
      )}
    </div>
  );
}

function PermissionGateCard({
  permission,
  onSelect,
  onCancel,
}: {
  permission: PendingPermission;
  onSelect: (optionId: string) => Promise<void>;
  onCancel: () => Promise<void>;
}) {
  const { t } = useTranslation("acp");
  const [submitting, setSubmitting] = useState(false);

  const act = async (fn: () => Promise<void>) => {
    if (submitting) return;
    setSubmitting(true);
    try {
      await fn();
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Card className="space-y-3 border-amber-500/60 bg-amber-500/10 p-3.5 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <ShieldAlert className="size-4 shrink-0 text-amber-600 dark:text-amber-400" />
        <strong className="text-sm text-foreground">
          {t("permissions.gateTitle")}
        </strong>
        {permission.kind && (
          <Badge variant="outline" className="font-mono text-[10px]">
            {permission.kind}
          </Badge>
        )}
      </div>

      <p className="font-medium text-foreground">{permission.title}</p>

      {permission.locations.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {permission.locations.map((loc, i) => (
            <code
              key={i}
              className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-[11px]"
            >
              {loc.path}
              {loc.line != null ? `:${loc.line}` : ""}
            </code>
          ))}
        </div>
      )}

      {permission.raw_input !== undefined && permission.raw_input !== null && (
        <pre className="max-h-40 overflow-auto rounded border bg-background/80 p-2 font-mono text-[11px] whitespace-pre-wrap break-all">
          {typeof permission.raw_input === "string"
            ? permission.raw_input
            : JSON.stringify(permission.raw_input, null, 2)}
        </pre>
      )}

      <div className="flex flex-wrap items-center gap-2 pt-0.5">
        {permission.options.map((opt) => {
          const isAllow = opt.kind.startsWith("allow");
          const isReject = opt.kind.startsWith("reject");
          return (
            <Button
              key={opt.option_id}
              size="xs"
              variant={isAllow ? "default" : isReject ? "destructive" : "outline"}
              disabled={submitting}
              onClick={() => void act(() => onSelect(opt.option_id))}
            >
              {opt.name}
            </Button>
          );
        })}
        <Button
          size="xs"
          variant="ghost"
          disabled={submitting}
          onClick={() => void act(onCancel)}
        >
          {t("permissions.cancelDecision")}
        </Button>
      </div>
    </Card>
  );
}

function ConfigOptionControl({
  option,
  disabled,
  onChange,
}: {
  option: ConfigOption;
  disabled: boolean;
  onChange: (value: string) => void;
}) {
  const groups = useMemo(() => {
    const grouped = new Map<string, ConfigOption["options"]>();
    for (const choice of option.options) {
      const key = choice.group ?? "";
      const list = grouped.get(key) ?? [];
      list.push(choice);
      grouped.set(key, list);
    }
    return Array.from(grouped.entries());
  }, [option.options]);

  if (option.options.length === 0) return null;

  return (
    <label className="flex items-center gap-1 text-xs">
      <span className="hidden text-muted-foreground sm:inline">{option.name}:</span>
      <select
        aria-label={option.name}
        title={option.description ?? option.name}
        disabled={disabled}
        className={compactSelectClass}
        value={option.current_value}
        onChange={(e) => onChange(e.target.value)}
      >
        {groups.map(([group, choices]) =>
          group ? (
            <optgroup key={group} label={group}>
              {choices.map((c) => (
                <option key={c.value} value={c.value}>
                  {c.name}
                </option>
              ))}
            </optgroup>
          ) : (
            choices.map((c) => (
              <option key={c.value} value={c.value}>
                {c.name}
              </option>
            ))
          ),
        )}
      </select>
    </label>
  );
}

function PlanBar({ entries }: { entries: PlanEntry[] }) {
  const { t } = useTranslation("acp");
  const [open, setOpen] = useState(true);
  if (entries.length === 0) return null;
  const doneCount = entries.filter((e) => e.status === "completed").length;
  return (
    <div className="shrink-0 border-b bg-muted/30 px-4 py-2 text-xs">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center gap-2 text-left font-medium"
      >
        <ListTodo className="size-3.5 text-primary" />
        <span>
          {t("session.planTitle")} ({doneCount}/{entries.length})
        </span>
        <span className="flex-1" />
        <ChevronDown
          className={cn("size-3.5 text-muted-foreground transition-transform", open && "rotate-180")}
        />
      </button>
      {open && (
        <ul className="mt-1.5 grid gap-1">
          {entries.map((entry, idx) => (
            <li key={idx} className="flex items-center gap-2 text-muted-foreground">
              {entry.status === "completed" ? (
                <CheckCircle2 className="size-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
              ) : entry.status === "in_progress" ? (
                <Loader2 className="size-3 shrink-0 animate-spin text-primary" />
              ) : (
                <Circle className="size-3 shrink-0 opacity-50" />
              )}
              <span
                className={cn(
                  "min-w-0 flex-1 truncate",
                  entry.status === "completed" && "line-through opacity-70",
                  entry.status === "in_progress" && "font-medium text-foreground",
                )}
              >
                {entry.content}
              </span>
              {entry.priority && (
                <Badge variant="outline" className="h-4 px-1 text-[10px]">
                  {entry.priority}
                </Badge>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Merge successive `tool_call` update events sharing a `toolCallId` into one
 *  chronological entry while keeping every other event intact. */
function compactTimeline(events: StoredSessionEvent[]): StoredSessionEvent[] {
  const out: StoredSessionEvent[] = [];
  const toolIndex = new Map<string, number>();

  for (const ev of events) {
    if (ev.kind === "permission_request" || ev.kind === "plan") {
      // Live pending permissions & plan have dedicated reactive UI surfaces.
      continue;
    }
    if (ev.kind === "tool_call") {
      const id = ev.payload?.toolCallId;
      if (typeof id === "string" && id.length > 0) {
        const key = `${ev.turn_id ?? ""}:${id}`;
        const existingIdx = toolIndex.get(key);
        if (existingIdx !== undefined) {
          out[existingIdx] = ev;
          continue;
        }
        toolIndex.set(key, out.length);
      }
    }
    out.push(ev);
  }
  return out;
}

export function AcpSessionView(props: {
  sessionId: string;
  onTitleChange?: (title: string) => void;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const detail = acp.details[props.sessionId];
  const loading = acp.detailLoading[props.sessionId] ?? false;
  const stream = acp.streaming[props.sessionId];

  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [diagOpen, setDiagOpen] = useState(false);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleInput, setTitleInput] = useState("");
  const [optionBusy, setOptionBusy] = useState(false);
  const bottomRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    void loadAcpSessionDetail(props.sessionId);
  }, [props.sessionId]);

  useEffect(() => {
    if (detail?.title) props.onTitleChange?.(detail.title);
  }, [detail?.title, props.onTitleChange]);

  const timeline = useMemo(
    () => (detail ? compactTimeline(detail.events) : []),
    [detail],
  );

  // Auto-scroll when new messages, streaming chunks, or permission gates arrive.
  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "end", behavior: "smooth" });
  }, [
    timeline.length,
    stream?.text.length,
    detail?.pending_permissions.length,
  ]);

  const slashSuggestions = useMemo(() => {
    if (!detail?.available_commands.length) return [];
    if (!draft.startsWith("/")) return [];
    const query = draft.slice(1).split(/\s+/)[0].toLowerCase();
    return detail.available_commands
      .filter((c) => c.name.toLowerCase().includes(query))
      .slice(0, 6);
  }, [detail?.available_commands, draft]);

  if (!detail) {
    return (
      <div className="flex min-h-0 flex-1 items-center justify-center p-6 text-sm text-muted-foreground">
        {loading ? t("session.loading") : t("session.notFound")}
      </div>
    );
  }

  const busy =
    detail.status === "running" ||
    detail.status === "starting" ||
    detail.status === "waiting_permission";

  const hasModeConfigOption = detail.config_options.some(
    (opt) => opt.category === "mode" || opt.id === "mode",
  );
  const hasModelConfigOption = detail.config_options.some(
    (opt) => opt.category === "model" || opt.id === "model",
  );

  const handleSend = async () => {
    const text = draft.trim();
    if (!text || sending || busy) return;
    setSending(true);
    setDraft("");
    try {
      await sendAcpPrompt(detail.id, text);
    } catch (cause) {
      setDraft(text);
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSending(false);
    }
  };

  const handleCancel = async () => {
    try {
      await cancelAcpTurn(detail.id);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleStop = async () => {
    try {
      await stopAcpSession(detail.id);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleRename = async () => {
    const next = titleInput.trim();
    setEditingTitle(false);
    if (!next || next === detail.title) return;
    try {
      await updateAcpSession(detail.id, { title: next });
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handlePermissionModeChange = async (mode: PermissionMode) => {
    try {
      await updateAcpSession(detail.id, { permission_mode: mode });
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleConfigChange = async (configId: string, value: string) => {
    setOptionBusy(true);
    try {
      await setAcpConfigOption(detail.id, configId, value);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setOptionBusy(false);
    }
  };

  const handleModeChange = async (modeId: string) => {
    setOptionBusy(true);
    try {
      await setAcpMode(detail.id, modeId);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setOptionBusy(false);
    }
  };

  const handleModelChange = async (modelId: string) => {
    setOptionBusy(true);
    try {
      await setAcpModel(detail.id, modelId);
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setOptionBusy(false);
    }
  };

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background">
      {/* Independent ACP Session Header */}
      <header className="flex shrink-0 flex-wrap items-center gap-2 border-b bg-card/40 px-3 py-2">
        <Badge
          variant="outline"
          className={cn("h-6 gap-1.5 text-[11px]", statusTone(detail.status))}
        >
          {busy && <Loader2 className="size-3 animate-spin" />}
          {t(`status.${detail.status}`)}
        </Badge>

        {editingTitle ? (
          <Input
            autoFocus
            value={titleInput}
            onChange={(e) => setTitleInput(e.target.value)}
            onBlur={() => void handleRename()}
            onKeyDown={(e) => {
              if (e.key === "Enter") void handleRename();
              if (e.key === "Escape") setEditingTitle(false);
            }}
            className="h-7 w-52 text-xs"
          />
        ) : (
          <button
            type="button"
            title={t("session.renameTitle")}
            onClick={() => {
              setTitleInput(detail.title);
              setEditingTitle(true);
            }}
            className="flex min-w-0 items-center gap-1 rounded px-1.5 py-0.5 text-sm font-semibold hover:bg-accent"
          >
            <span className="truncate">{detail.title}</span>
            <Pencil className="size-3 shrink-0 opacity-50" />
          </button>
        )}

        <Badge
          variant="secondary"
          title={
            detail.agent_info
              ? `${detail.agent_info.title || detail.agent_info.name} ${detail.agent_info.version ?? ""}`
              : detail.harness_name
          }
          className="text-[11px]"
        >
          <Terminal className="mr-1 size-3" />
          {detail.harness_name}
        </Badge>

        <span
          title={detail.cwd}
          className="inline-flex max-w-[16rem] items-center gap-1 truncate rounded bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground"
        >
          <Folder className="size-3 shrink-0" />
          <span className="truncate">{detail.cwd}</span>
        </span>

        {detail.additional_dirs.length > 0 && (
          <Badge
            variant="outline"
            title={detail.additional_dirs.join("\n")}
            className="h-5 font-mono text-[10px]"
          >
            {t("session.extraDirsCount", { count: detail.additional_dirs.length })}
          </Badge>
        )}

        {detail.mcp_attached && (
          <Badge
            variant="outline"
            className="h-5 gap-1 border-emerald-500/40 text-[10px] text-emerald-700 dark:text-emerald-300"
          >
            <Plug className="size-2.5" />
            {t("session.mcpAttached")}
          </Badge>
        )}

        <span className="flex-1" />

        {/* Dynamic ACP v1 config options */}
        {detail.config_options.map((opt) => (
          <ConfigOptionControl
            key={opt.id}
            option={opt}
            disabled={!detail.live || optionBusy}
            onChange={(val) => void handleConfigChange(opt.id, val)}
          />
        ))}

        {/* Legacy ACP session models switcher */}
        {!hasModelConfigOption &&
          detail.models &&
          detail.models.available_models.length > 0 && (
            <label className="flex items-center gap-1 text-xs">
              <span className="hidden text-muted-foreground sm:inline">
                {t("session.modelLabel")}:
              </span>
              <select
                aria-label={t("session.modelLabel")}
                disabled={!detail.live || optionBusy}
                className={compactSelectClass}
                value={detail.models.current_model_id}
                onChange={(e) => void handleModelChange(e.target.value)}
              >
                {detail.models.available_models.map((m) => (
                  <option key={m.model_id} value={m.model_id}>
                    {m.name}
                  </option>
                ))}
              </select>
            </label>
          )}

        {/* Legacy ACP session modes switcher */}
        {!hasModeConfigOption &&
          detail.modes &&
          detail.modes.available_modes.length > 0 && (
            <label className="flex items-center gap-1 text-xs">
              <span className="hidden text-muted-foreground sm:inline">
                {t("session.modeLabel")}:
              </span>
              <select
                aria-label={t("session.modeLabel")}
                disabled={!detail.live || optionBusy}
                className={compactSelectClass}
                value={detail.modes.current_mode_id}
                onChange={(e) => void handleModeChange(e.target.value)}
              >
                {detail.modes.available_modes.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.name}
                  </option>
                ))}
              </select>
            </label>
          )}

        {/* Per-session permission policy */}
        <select
          aria-label={t("newSessionDialog.permissionMode")}
          className={compactSelectClass}
          value={detail.permission_mode}
          onChange={(e) =>
            void handlePermissionModeChange(e.target.value as PermissionMode)
          }
        >
          <option value="ask">{t("permissions.ask")}</option>
          <option value="auto_allow_workspace">
            {t("permissions.auto_allow_workspace")}
          </option>
          <option value="auto_allow_all">{t("permissions.auto_allow_all")}</option>
        </select>

        <Button
          size="xs"
          variant={diagOpen ? "secondary" : "ghost"}
          onClick={() => setDiagOpen((v) => !v)}
        >
          {t("session.diagnostics")}
          {detail.stderr.length > 0 && (
            <Badge variant="outline" className="ml-1 h-4 px-1 text-[10px]">
              {detail.stderr.length}
            </Badge>
          )}
        </Button>

        {detail.live && (
          <Button size="xs" variant="outline" onClick={() => void handleStop()}>
            <Square className="size-3" />
            {t("session.stop")}
          </Button>
        )}
      </header>

      {/* Live Execution Plan Bar */}
      <PlanBar entries={detail.plan} />

      {/* Main Timeline */}
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-3">
          {timeline.length === 0 && !stream?.text && !stream?.thought && (
            <div className="my-12 rounded-xl border border-dashed p-6 text-center">
              <Terminal className="mx-auto size-7 text-muted-foreground" />
              <p className="mt-2 text-sm font-medium">{t("session.emptyTitle")}</p>
              <p className="mt-1 text-xs text-muted-foreground">
                {t("session.emptyHint")}
              </p>
            </div>
          )}

          {timeline.map((ev) => {
            switch (ev.kind) {
              case "user_prompt":
                return (
                  <div key={ev.seq} className="flex justify-end">
                    <div className="max-w-[85%] rounded-2xl rounded-br-md bg-primary px-3.5 py-2 text-sm text-primary-foreground whitespace-pre-wrap break-words">
                      {String(ev.payload?.text ?? "")}
                    </div>
                  </div>
                );
              case "assistant_message":
                return (
                  <AssistantMarkdownBlock
                    key={ev.seq}
                    text={String(ev.payload?.text ?? "")}
                  />
                );
              case "thought":
                return (
                  <ThoughtBlock
                    key={ev.seq}
                    text={String(ev.payload?.text ?? "")}
                  />
                );
              case "tool_call":
                return <ToolCallCard key={ev.seq} toolCall={ev.payload} />;
              case "permission_resolved": {
                const auto = Boolean(ev.payload?.auto_approved);
                const title = String(ev.payload?.title ?? "");
                const decision = ev.payload?.decision;
                const outcome =
                  decision?.outcome === "selected"
                    ? t("permissions.outcomeSelected", {
                        option: decision.option_id,
                      })
                    : t("permissions.outcomeCancelled");
                return (
                  <div
                    key={ev.seq}
                    className="flex items-center gap-1.5 px-1 text-[11px] text-muted-foreground"
                  >
                    <ShieldCheck className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" />
                    <span className="truncate">
                      {auto
                        ? t("permissions.autoApproved", { title })
                        : t("permissions.manuallyResolved", { title, outcome })}
                    </span>
                  </div>
                );
              }
              case "notice":
                return (
                  <div
                    key={ev.seq}
                    className="rounded-md border bg-muted/40 px-3 py-2 text-xs text-muted-foreground"
                  >
                    {String(ev.payload?.message ?? "")}
                  </div>
                );
              case "error":
                return (
                  <div
                    key={ev.seq}
                    className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
                  >
                    <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                    <span className="break-words">
                      {String(ev.payload?.message ?? "")}
                    </span>
                  </div>
                );
              case "turn_end": {
                const reason = String(ev.payload?.stop_reason ?? "end_turn");
                if (reason === "end_turn") return null;
                return (
                  <div
                    key={ev.seq}
                    className="px-1 text-[11px] text-muted-foreground"
                  >
                    {t("session.turnStopped", { reason })}
                  </div>
                );
              }
              default:
                return null;
            }
          })}

          {/* Live streaming buffers */}
          {stream?.thought && <ThoughtBlock text={stream.thought} streaming />}
          {stream?.text && <AssistantMarkdownBlock text={stream.text} streaming />}

          {/* Inline Pending Permission Decision Gates */}
          {detail.pending_permissions.map((perm) => (
            <PermissionGateCard
              key={perm.request_id}
              permission={perm}
              onSelect={async (optionId) => {
                await respondAcpPermission(detail.id, perm.request_id, {
                  outcome: "selected",
                  option_id: optionId,
                });
              }}
              onCancel={async () => {
                await respondAcpPermission(detail.id, perm.request_id, {
                  outcome: "cancelled",
                });
              }}
            />
          ))}

          <div ref={bottomRef} />
        </div>
      </div>

      {/* Expandable Stderr Diagnostics Drawer */}
      {diagOpen && (
        <div className="shrink-0 border-t bg-muted/30 px-4 py-2">
          <div className="mb-1 flex items-center justify-between text-xs font-medium text-muted-foreground">
            <span>{t("session.diagnosticsTitle")}</span>
            <Button size="xs" variant="ghost" onClick={() => setDiagOpen(false)}>
              ×
            </Button>
          </div>
          {detail.stderr.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              {t("session.diagnosticsEmpty")}
            </p>
          ) : (
            <pre className="max-h-36 overflow-auto rounded border bg-background p-2 font-mono text-[11px] whitespace-pre-wrap text-muted-foreground">
              {detail.stderr.join("\n")}
            </pre>
          )}
        </div>
      )}

      {/* Dedicated ACP Composer */}
      <footer className="shrink-0 border-t bg-card/30 px-4 py-3">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-2">
          {slashSuggestions.length > 0 && (
            <div className="flex flex-wrap gap-1.5 rounded-md border bg-popover p-1.5 text-xs">
              {slashSuggestions.map((cmd) => (
                <button
                  key={cmd.name}
                  type="button"
                  title={cmd.description ?? undefined}
                  onClick={() => setDraft(`/${cmd.name} `)}
                  className="rounded px-2 py-0.5 text-left hover:bg-accent"
                >
                  <span className="font-mono font-medium">/{cmd.name}</span>
                  {cmd.description && (
                    <span className="ml-1.5 text-muted-foreground">
                      {cmd.description}
                    </span>
                  )}
                </button>
              ))}
            </div>
          )}

          <div className="flex items-end gap-2">
            <Textarea
              rows={2}
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  void handleSend();
                }
              }}
              placeholder={t("session.composerPlaceholder")}
              className="min-h-[44px] max-h-40 flex-1 resize-none text-sm"
            />
            {busy ? (
              <Button
                variant="destructive"
                size="sm"
                className="h-10 shrink-0 px-3"
                onClick={() => void handleCancel()}
              >
                <Square className="size-3.5" />
                {t("session.cancelTurn")}
              </Button>
            ) : (
              <Button
                size="sm"
                className="h-10 shrink-0 px-3"
                disabled={!draft.trim() || sending}
                onClick={() => void handleSend()}
              >
                <Send className="size-3.5" />
                {t("session.send")}
              </Button>
            )}
          </div>

          {detail.usage && (detail.usage.used != null || detail.usage.cost_amount != null) && (
            <div className="flex flex-wrap items-center gap-3 text-[11px] text-muted-foreground">
              {detail.usage.used != null && detail.usage.size != null && (
                <span>
                  {t("session.usageLabel", {
                    used: detail.usage.used.toLocaleString(),
                    size: detail.usage.size.toLocaleString(),
                  })}
                </span>
              )}
              {detail.usage.cost_amount != null && (
                <span>
                  {detail.usage.cost_amount.toFixed(4)}{" "}
                  {detail.usage.cost_currency ?? "USD"}
                </span>
              )}
            </div>
          )}
        </div>
      </footer>
    </div>
  );
}

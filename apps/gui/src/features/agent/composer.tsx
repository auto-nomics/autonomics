import { DraftContextAttachments, readContextImage, supportsContextImage, parseContextMessage, resourceKey, serializeContext, type ContextResource } from "@/features/context";
import {
  applyWikiLinkCompletion,
  findActiveWikiLinkQuery,
  queryWikiSuggestions,
  warmWikiEntryCache,
  type ActiveWikiLinkQuery,
  type WikiSuggestEntry,
} from "@/features/wiki";
import i18next from "i18next";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  Archive,
  ArrowUp,
  BookOpen,
  Brain,
  Check,
  ChevronDown,
  Cpu,
  File as FileIcon,
  LoaderCircle,
  Power,
  Shield,
  Sparkles,
  Square,
  SquareSlash,
  Terminal,
} from "lucide-react";
import type { AgentModelInfo, ModelGroup, ModelRow } from "@/types";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useIsMobile } from "@/hooks/use-mobile";
import { cn } from "@/lib/utils";
import { agentStatusTone, statusLabel } from "./agent";
import { ComposerEditor, type ComposerEditorHandle } from "./composer-editor";
import { ContextUsageRing } from "./context-usage-ring";
import type { ContextUsageSummary } from "./context-usage";
import { ModelPicker } from "./model-picker";
import {
  filterAndGroupSlashCommands,
  findActiveSlashCommandQuery,
  formatSlashInvocation,
  matchSubmittedSlashCommand,
  mergeSlashCommands,
  slashCommandInvokePrefix,
  type ActiveSlashCommandQuery,
  type SlashCommandItem,
} from "./slash-commands";

/** Reasoning-effort ladder; mirrors `ReasoningEffort` in
 *  crates/agentik-types/src/reasoning.rs — every variant must appear.
 *  `label` stays a zh fallback for callers outside the i18n tree; the
 *  composer resolves `labelKey` through the "agent" namespace. */
export const EFFORT_OPTIONS = [
  { value: "none", label: "关闭", labelKey: "effort.none", hint: "none" },
  { value: "minimal", label: "极简", labelKey: "effort.minimal", hint: "minimal" },
  { value: "low", label: "低", labelKey: "effort.low", hint: "low" },
  { value: "medium", label: "中", labelKey: "effort.medium", hint: "medium" },
  { value: "high", label: "高", labelKey: "effort.high", hint: "high" },
  { value: "xhigh", label: "超高", labelKey: "effort.xhigh", hint: "xhigh" },
  { value: "max", label: "最大", labelKey: "effort.max", hint: "max" },
  { value: "ultra", label: "极致", labelKey: "effort.ultra", hint: "ultra" },
] as const;

export function effortLabel(effort: string | null | undefined) {
  const key = EFFORT_OPTIONS.find((option) => option.value === effort)?.labelKey ?? "effort.label";
  return i18next.t(`agent:${key}`);
}

/** `provider:model` spec → display short name (last `:` segment). */
export function modelShortLabel(spec: string | null | undefined) {
  return spec ? (spec.split(":").filter(Boolean).pop() ?? spec) : null;
}

/** What the composer shows for the agent's model: `group · member` when a
 *  strategy group is configured, else the plain model. */
export function modelPillLabel(spec: string | null | undefined, group: string | null | undefined) {
  const member = modelShortLabel(spec);
  return group ? `${group} · ${member ?? "?"}` : member;
}

/** Lifecycle states that mean "no turn in flight" — anything else keeps
 *  the composer's send button in cancel mode with the status ring. */
const TERMINAL_LIFECYCLE = new Set([
  "idle",
  "error",
  "cancelled",
  "aborted",
  "completed",
]);

export type EffortOption = {
  value: string;
  label: string;
  hint?: string;
};

/** One row of the permission-policy switcher. */
export type PermissionOption = {
  value: string;
  label: string;
  description?: string;
};

export type AgentComposerProps = {
  activeAgent: string;
  contextControl?: ReactNode;
  /** Context-window usage for the ring beside the model pill. Omit or pass
   *  null to hide it (no response yet, or no known window). */
  contextUsage?: ContextUsageSummary | null;
  contextAttachments?: ReactNode;
  draft: string;
  promptSuggestion?: string | null;
  pendingQuestions?: ReactNode;
  /** Use the primary action for sending a draft during an active turn. */
  replaceCancelWithSend?: boolean;
  /** In-flight POST marker (`"send"` covers the window before the first
   *  lifecycle event arrives). */
  busy: string | null;
  /** True while a streaming delta is attached (text arriving between
   *  lifecycle events). */
  streamingActive: boolean;
  /** Lifecycle status of the active agent, e.g. "idle" / "Streaming". */
  status?: string;
  /** Active agent's current `provider:model` spec (drives the pill label
   *  and the checked row in the switcher). */
  currentModelSpec?: string | null;
  /** Cached catalog rows (all providers) for the composer model switcher. */
  modelCatalog?: ModelRow[];
  /** Strategy groups, listed above the models in the switcher. */
  modelGroups?: ModelGroup[];
  /** Group and switch reason from `GET /agents/{name}/model`, once read. */
  modelInfo?: AgentModelInfo | null;
  /** Fetches the catalog once; the switcher awaits it before opening so
   *  the list never shows a stale empty state. */
  onLoadModelCatalog?: () => Promise<void>;
  /** Hot-swaps the agent's model to a `provider:model` spec. */
  onChangeModel?: (path: string, spec: string) => Promise<void>;
  /** Effective reasoning effort for the active agent (`undefined` = not
   *  loaded yet, `null` = the model has no thinking support). */
  agentEffort?: string | null;
  /** Re-reads the effective effort; called when the active agent changes
   *  and after a model switch. */
  onRefreshEffort?: () => void;
  /** Sets the per-agent reasoning-effort override. */
  onChangeEffort?: (path: string, effort: string) => Promise<void>;
  onDraftChange: (value: string) => void;
  onSend: (textOverride?: string) => void;
  inputLabel?: string;
  placeholder?: string;
  focusInput?: boolean;
  sendDisabled?: boolean;
  activation?: { label: string; onActivate: () => void } | { label: string; pending: true };
  emptyDraftAction?: { label: string; onActivate: () => void };
  /** 终止当前回复(POST /agents/{id}/cancel)。 */
  onCancel: () => void;
  /** 压缩对话(POST /agents/{id}/compact)——composer 内的 Archive 图标。 */
  onCompact?: () => void;
  /** Group catalog rows under collapsible provider headers. Defaults to true
   *  for internal agents; external sessions with a flat list pass false. */
  groupModelsByProvider?: boolean;
  /** Show the reasoning-effort pill. Off for backends with no effort ladder. */
  showEffort?: boolean;
  /** Custom effort choices for backends that advertise their own ladder
   *  (e.g. ACP `thought_level` / `effort` config options). Defaults to `EFFORT_OPTIONS`. */
  effortOptions?: EffortOption[];
  /** Show the compact button. Off when the backend has no compact operation. */
  showCompact?: boolean;
  /** Accept pasted images as context attachments. Off for backends whose
   *  prompt is plain text — the attachment markup would be sent verbatim. */
  imagePaste?: boolean;
  hasAssignedContext?: boolean;
  onPasteContext?: (resources: ContextResource[]) => void;
  /** Permission policy of the active backend (e.g. ACP `permission_mode`).
   *  Omit to hide the pill. */
  permission?: { value: string; label: string; title?: string };
  permissionOptions?: PermissionOption[];
  onChangePermission?: (path: string, value: string) => Promise<void>;
  /** Backend/harness slash commands & skills surfaced when typing `/` (or `$`). */
  slashCommands?: SlashCommandItem[];
  searchWorkspaceFiles?: (query: string, signal: AbortSignal) => Promise<string[]>;
  /** True while backend slash commands are being discovered (e.g. dormant ACP probe). */
  slashLoading?: boolean;
  /** Called when the slash menu opens so callers can lazily probe dormant commands. */
  onSlashOpen?: () => void;
};

/** 回合操作中心:消息输入 + 发送/终止键 + 模型/推理力度切换 + 压缩。
 *  工具条照 Orca:无边框的裸控件——模型 pill 带文字,推理力度和权限
 *  只留图标(名称在 title 和 aria-label 里),上下文用量是环形指示图。
 *  回合进行中发送键变终止键,外圈虚线环旋转,颜色随生命周期状态。 */
export function AgentComposer(props: AgentComposerProps) {
  const { t } = useTranslation("agent");
  const isMobile = useIsMobile();
  const { activeAgent, draft, busy, streamingActive, status, focusInput, activation } = props;
  const showModel = Boolean(props.onLoadModelCatalog && props.onChangeModel);
  const showEffort = Boolean(props.onChangeEffort) && props.showEffort !== false;
  const showCompact = Boolean(props.onCompact) && props.showCompact !== false;
  const imagePaste = props.imagePaste !== false;
  const attachedDraft = parseContextMessage(draft), visibleDraft = attachedDraft?.text ?? draft;

  const latestDraft = useRef({ draft, activeAgent });
  latestDraft.current = { draft, activeAgent };
  const [imageError, setImageError] = useState<string | null>(null);
  const [pasting, setPasting] = useState(false);
  const hasContent = Boolean(props.hasAssignedContext || visibleDraft.trim() || attachedDraft?.resources.some(item => item.kind === "image"));

  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const [effortPickerOpen, setEffortPickerOpen] = useState(false);
  // Set when the catalog fetch fails; the open list shows the error
  // instead of an empty-state that would read as "no models exist".
  const [modelPickerError, setModelPickerError] = useState<string | null>(null);

  const editorRef = useRef<ComposerEditorHandle | null>(null);
  const slashMenuRef = useRef<HTMLDivElement | null>(null);
  const dismissedSlashRef = useRef<{ start: number; prefix: string; query: string } | null>(null);
  const [wikiQuery, setWikiQuery] = useState<ActiveWikiLinkQuery | null>(null);
  const [wikiItems, setWikiItems] = useState<WikiSuggestEntry[]>([]);
  const [wikiLoading, setWikiLoading] = useState(false);
  const [wikiActiveIndex, setWikiActiveIndex] = useState(0);
  const wikiOpen = Boolean(wikiQuery && (wikiItems.length > 0 || wikiLoading));

  const [slashQuery, setSlashQuery] = useState<ActiveSlashCommandQuery | null>(null);
  const [slashActiveIndex, setSlashActiveIndex] = useState(0);

  const [fileQuery, setFileQuery] = useState<{ start: number; end: number; query: string } | null>(null);
  const [fileResults, setFileResults] = useState<{ query: string; paths: string[]; failed?: boolean } | null>(null);
  const [fileActiveIndex, setFileActiveIndex] = useState(0);
  const fileMenuRef = useRef<HTMLDivElement | null>(null);
  const { searchWorkspaceFiles } = props;
  const fileOpen = Boolean(fileQuery && searchWorkspaceFiles);
  const currentFileResults = fileResults?.query === fileQuery?.query ? fileResults : null;
  const filePaths = currentFileResults?.paths ?? [];

  // Composer turn state: a turn is in flight unless the lifecycle rests on
  // a terminal state — busy covers the POST window before the first
  // lifecycle event, streaming covers text deltas between events.
  const lifecycle = (status ?? "idle").toLowerCase();
  const turnActive =
    busy === "send" || streamingActive || !TERMINAL_LIFECYCLE.has(lifecycle);
  const primaryAction = activation ?? (
    !turnActive && !draft && !hasContent && !pasting ? props.emptyDraftAction : undefined
  );
  const tone = agentStatusTone(status);
  const running = statusLabel(status);
  const currentGroup = props.modelGroups?.find(group => group.name === props.modelInfo?.group) ?? null;
  const currentModelShort = modelPillLabel(props.currentModelSpec ?? null, currentGroup?.name);
  const switchReason = currentGroup ? props.modelInfo?.switch_reason ?? null : null;
  const showPermission = Boolean(props.permission && props.permissionOptions?.length && props.onChangePermission);
  const showToolbar = showModel || showEffort || showPermission || showCompact || props.contextUsage ||
    props.contextControl || props.slashCommands?.length || props.onSlashOpen;
  const effortItems: EffortOption[] = props.effortOptions
    ?? EFFORT_OPTIONS.map((option) => ({ value: option.value, label: t(option.labelKey), hint: option.hint }));
  const currentEffortLabel = props.effortOptions
    ? (props.effortOptions.find((option) => option.value === props.agentEffort)?.label ?? props.agentEffort ?? t("effort.label"))
    : effortLabel(props.agentEffort);

  const openModelPicker = async () => {
    setEffortPickerOpen(false);
    setSlashQuery(null);
    setWikiQuery(null);
    setModelPickerError(null);
    try {
      await props.onLoadModelCatalog?.();
    } catch (cause) {
      setModelPickerError(String(cause));
    }
    setModelPickerOpen(true);
  };

  const toggleModelPicker = async () => {
    if (modelPickerOpen) {
      setModelPickerOpen(false);
      return;
    }
    await openModelPicker();
  };

  const openEffortPicker = () => {
    setModelPickerOpen(false);
    setSlashQuery(null);
    setWikiQuery(null);
    setEffortPickerOpen(true);
  };

  const toggleEffortPicker = () => {
    if (effortPickerOpen) {
      setEffortPickerOpen(false);
      return;
    }
    openEffortPicker();
  };

  const actionRefs = useRef({
    onCompact: props.onCompact,
    onCancel: props.onCancel,
    onSlashOpen: props.onSlashOpen,
    openModelPicker,
    openEffortPicker,
  });
  actionRefs.current = {
    onCompact: props.onCompact,
    onCancel: props.onCancel,
    onSlashOpen: props.onSlashOpen,
    openModelPicker,
    openEffortPicker,
  };

  // Merge caller-supplied backend commands (taking precedence) with built-in
  // composer UI slash commands so `/` works consistently on every agent surface.
  const allSlashCommands = useMemo<SlashCommandItem[]>(() => {
    const builtins: SlashCommandItem[] = [];
    if (showCompact) {
      builtins.push({
        name: "compact",
        kind: "command",
        description: t("composer.slashCompactDesc"),
        builtin: true,
        onRun: () => actionRefs.current.onCompact?.(),
      });
    }
    if (showModel) builtins.push({
      name: "model",
      kind: "command",
      description: t("composer.slashModelDesc"),
      builtin: true,
      onRun: () => void actionRefs.current.openModelPicker(),
    });
    if (showEffort && props.agentEffort !== null) {
      builtins.push({
        name: "effort",
        kind: "command",
        description: t("composer.slashEffortDesc"),
        builtin: true,
        onRun: () => actionRefs.current.openEffortPicker(),
      });
    }
    if (turnActive) {
      builtins.push({
        name: "cancel",
        kind: "command",
        description: t("composer.slashCancelDesc"),
        builtin: true,
        onRun: () => actionRefs.current.onCancel(),
      });
    }
    return mergeSlashCommands(props.slashCommands ?? [], builtins);
  }, [props.slashCommands, showCompact, showModel, showEffort, props.agentEffort, turnActive, t]);

  const supportsDollarSlash = useMemo(
    () => allSlashCommands.some((command) => slashCommandInvokePrefix(command) === "$"),
    [allSlashCommands],
  );

  const slashMatch = useMemo(() => {
    if (!slashQuery) return { groups: [], flat: [] as SlashCommandItem[] };
    return filterAndGroupSlashCommands(allSlashCommands, slashQuery);
  }, [allSlashCommands, slashQuery]);

  const slashOpen = Boolean(slashQuery && (slashMatch.flat.length > 0 || props.slashLoading));

  // Pre-warm the wiki entry cache so `[[` completion opens with 0ms local hits.
  useEffect(() => {
    void warmWikiEntryCache();
  }, []);

  // Reset completion menus when switching agents.
  useEffect(() => {
    setWikiQuery(null);
    setSlashQuery(null);
    setFileQuery(null);
    setFileResults(null);
    dismissedSlashRef.current = null;
  }, [activeAgent, searchWorkspaceFiles]);

  const fileSearch = fileQuery?.query;
  useEffect(() => {
    setFileResults(null);
    setFileActiveIndex(0);
    if (fileSearch === undefined || !searchWorkspaceFiles) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void searchWorkspaceFiles(fileSearch, controller.signal).then(
        (paths) => {
          if (!controller.signal.aborted) setFileResults({ query: fileSearch, paths });
        },
        () => {
          if (!controller.signal.aborted) setFileResults({ query: fileSearch, paths: [], failed: true });
        },
      );
    }, 150);
    return () => {
      window.clearTimeout(timer);
      controller.abort();
    };
  }, [fileSearch, searchWorkspaceFiles, activeAgent]);

  useEffect(() => {
    if (!fileOpen) return;
    fileMenuRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [fileOpen, fileActiveIndex]);

  // Keep slash menu highlight valid and scroll active row into view.
  useEffect(() => {
    setSlashActiveIndex(0);
  }, [slashQuery?.start, slashQuery?.prefix, slashQuery?.query]);

  useEffect(() => {
    if (slashMatch.flat.length > 0 && slashActiveIndex >= slashMatch.flat.length) {
      setSlashActiveIndex(slashMatch.flat.length - 1);
    }
  }, [slashMatch.flat.length, slashActiveIndex]);

  useEffect(() => {
    if (!slashOpen) return;
    const activeEl = slashMenuRef.current?.querySelector<HTMLElement>('[aria-selected="true"]');
    activeEl?.scrollIntoView({ block: "nearest" });
  }, [slashOpen, slashActiveIndex]);

  // Notify caller when the slash menu transitions open (e.g. dormant ACP probe).
  const slashMenuWasOpenRef = useRef(false);
  useEffect(() => {
    const active = Boolean(slashQuery);
    if (active && !slashMenuWasOpenRef.current) {
      actionRefs.current.onSlashOpen?.();
    }
    slashMenuWasOpenRef.current = active;
  }, [slashQuery]);

  // Stream wiki entry suggestions for the active `[[query` token.
  useEffect(() => {
    if (!wikiQuery) {
      setWikiItems([]);
      setWikiLoading(false);
      return;
    }
    setWikiActiveIndex(0);
    return queryWikiSuggestions(wikiQuery.query, (items, loading) => {
      setWikiItems(items);
      setWikiLoading(loading);
      setWikiActiveIndex((prev) => (items.length === 0 ? 0 : Math.min(prev, items.length - 1)));
    });
  }, [wikiQuery?.start, wikiQuery?.query]);

  const syncComposerQueries = (value: string, selStart: number, selEnd: number) => {
    const nextWiki = findActiveWikiLinkQuery(value, selStart, selEnd);
    setWikiQuery(nextWiki);
    const mention = !nextWiki && searchWorkspaceFiles && selStart === selEnd
      ? /(?:^|\s)@([^\s@`[\]]*)$/.exec(value.slice(0, selStart))
      : null;
    const fileToken = mention ? {
      start: selStart - mention[1].length - 1,
      end: selEnd + (value.slice(selEnd).match(/^[^\s@`[\]]*/)?.[0].length ?? 0),
      query: mention[1],
    } : null;
    setFileQuery(fileToken);
    if (nextWiki || fileToken) {
      setSlashQuery(null);
      setModelPickerOpen(false);
      setEffortPickerOpen(false);
      return;
    }
    const nextSlash = findActiveSlashCommandQuery(value, selStart, selEnd, {
      allowDollar: supportsDollarSlash,
    });
    if (!nextSlash) {
      dismissedSlashRef.current = null;
      setSlashQuery(null);
      return;
    }
    const dismissed = dismissedSlashRef.current;
    if (
      dismissed &&
      dismissed.start === nextSlash.start &&
      dismissed.prefix === nextSlash.prefix &&
      dismissed.query === nextSlash.query
    ) {
      setSlashQuery(null);
      return;
    }
    dismissedSlashRef.current = null;
    setSlashQuery(nextSlash);
    setModelPickerOpen(false);
    setEffortPickerOpen(false);
  };

  const selectSlashCommand = (command: SlashCommandItem) => {
    if (!slashQuery) return;
    const invocation = formatSlashInvocation(command);
    let tokenEnd = slashQuery.end;
    while (tokenEnd < visibleDraft.length && !/\s/.test(visibleDraft[tokenEnd])) {
      tokenEnd++;
    }
    setSlashQuery(null);
    dismissedSlashRef.current = null;

    const hasFollowingSpace = visibleDraft[tokenEnd] === " ";
    const insert = hasFollowingSpace ? invocation : `${invocation} `;
    const caret = slashQuery.start + invocation.length + 1;
    if (editorRef.current) {
      editorRef.current.replaceRange(slashQuery.start, tokenEnd, insert, caret);
    } else {
      const nextText = visibleDraft.slice(0, slashQuery.start) + insert + visibleDraft.slice(tokenEnd);
      props.onDraftChange(nextText + serializeContext(attachedDraft?.resources ?? []));
    }
  };

  const submitComposer = () => {
    if (activation) {
      if ("onActivate" in activation && hasContent && !pasting) activation.onActivate();
      return;
    }
    if (props.sendDisabled || pasting || busy === "send" || !hasContent) return;
    setFileQuery(null);
    const hasImages = Boolean(props.hasAssignedContext || attachedDraft?.resources.some((item) => item.kind === "image"));
    if (!hasImages) {
      const matched = matchSubmittedSlashCommand(visibleDraft, allSlashCommands);
      if (matched?.command.onRun) {
        setSlashQuery(null);
        setWikiQuery(null);
        props.onDraftChange(serializeContext(attachedDraft?.resources ?? []));
        void matched.command.onRun(matched.args);
        return;
      }
    }
    setSlashQuery(null);
    setWikiQuery(null);
    props.onSend();
  };

  const selectWorkspaceFile = (path: string) => {
    if (!fileQuery || !editorRef.current) return;
    const fence = "`".repeat(1 + Math.max(0, ...(path.match(/`+/g) ?? []).map((run) => run.length)));
    const padded = /^[ `]|[ `]$/.test(path) ? ` ${path} ` : path;
    const reference = /[\r\n]/.test(path) ? JSON.stringify(path) : `${fence}${padded}${fence}`;
    const insert = reference + (/^[ \t]/.test(visibleDraft.slice(fileQuery.end)) ? "" : " ");
    setFileQuery(null);
    editorRef.current.replaceRange(fileQuery.start, fileQuery.end, insert, fileQuery.start + insert.length);
  };

  const selectWikiSuggestion = (title: string) => {
    if (!wikiQuery) return;
    const applied = applyWikiLinkCompletion(visibleDraft, wikiQuery, title);
    const consumeEnd =
      visibleDraft.slice(wikiQuery.end, wikiQuery.end + 2) === "]]"
        ? wikiQuery.end + 2
        : wikiQuery.end;
    setWikiQuery(null);
    if (editorRef.current) {
      editorRef.current.replaceRange(wikiQuery.start, consumeEnd, `[[${title}]]`, applied.caret);
    } else {
      props.onDraftChange(applied.value + serializeContext(attachedDraft?.resources ?? []));
    }
  };

  const handlePasteImages = async (files: File[], pastedText: string) => {
    if (!files.length || !imagePaste || pasting) return;
    const agent = activeAgent;
    setPasting(true);
    setImageError(null);
    try {
      const images = await Promise.all(
        files.map(async (file) => {
          if (!supportsContextImage(file.type)) {
            throw new Error(t("image.unsupported"));
          }
          if (file.size > 1300000) throw new Error(t("image.tooLarge"));
          const content = await readContextImage(file).catch(() => { throw new Error(t("image.readFailed")); });
          return {
            kind: "image" as const,
            id: crypto.randomUUID(),
            title: file.name || t("image.pastedTitle"),
            scope: t("image.scope"),
            source: "clipboard",
            content,
          };
        }),
      );
      if (latestDraft.current.activeAgent !== agent) return;
      const current = parseContextMessage(latestDraft.current.draft);
      const resources = [...(current?.resources ?? []), ...images];
      const next = (current?.text ?? latestDraft.current.draft) + pastedText + serializeContext(resources);
      if (new TextEncoder().encode(next).length > 1800000) throw new Error(t("image.totalTooLarge"));
      if (props.onPasteContext) {
        props.onPasteContext(images);
        if (pastedText) props.onDraftChange((current?.text ?? latestDraft.current.draft) + pastedText + serializeContext(current?.resources ?? []));
      } else {
        props.onDraftChange(next);
      }
    } catch (cause) {
      setImageError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPasting(false);
    }
  };

  const promptSuggestion =
    !turnActive && !draft && !hasContent && !activation && !pasting &&
    !slashOpen && !wikiOpen && !fileOpen && !modelPickerOpen && !effortPickerOpen &&
    !props.sendDisabled && !props.pendingQuestions
      ? props.promptSuggestion : null;
  const acceptPromptSuggestion = () => {
    if (!promptSuggestion) return;
    props.onDraftChange(promptSuggestion);
    editorRef.current?.focus();
  };

  const handleMenuKeyDown = (event: KeyboardEvent): boolean => {
    if (fileOpen) {
      const count = filePaths.length;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setFileQuery(null);
        return true;
      }
      if (count > 0 && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
        event.preventDefault();
        const step = event.key === "ArrowDown" ? 1 : -1;
        setFileActiveIndex((index) => (index + step + count) % count);
        return true;
      }
      if (count > 0 && (event.key === "Enter" || event.key === "Tab") &&
          !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
        event.preventDefault();
        selectWorkspaceFile(filePaths[fileActiveIndex] ?? filePaths[0]);
        return true;
      }
      return false;
    }
    if (slashOpen) {
      const count = slashMatch.flat.length;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        if (count > 0) setSlashActiveIndex((i) => (i + 1) % count);
        return true;
      }
      if (event.key === "ArrowUp") {
        event.preventDefault();
        if (count > 0) setSlashActiveIndex((i) => (i - 1 + count) % count);
        return true;
      }
      if (event.key === "Tab" && count > 0) {
        event.preventDefault();
        selectSlashCommand(slashMatch.flat[slashActiveIndex] ?? slashMatch.flat[0]);
        return true;
      }
      if (
        event.key === "Enter" &&
        !event.shiftKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        !event.altKey &&
        count > 0
      ) {
        event.preventDefault();
        selectSlashCommand(slashMatch.flat[slashActiveIndex] ?? slashMatch.flat[0]);
        return true;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (slashQuery) {
          dismissedSlashRef.current = {
            start: slashQuery.start,
            prefix: slashQuery.prefix,
            query: slashQuery.query,
          };
        }
        setSlashQuery(null);
        return true;
      }
      return false;
    }
    if (!wikiOpen) {
      if (promptSuggestion && event.key === "Tab" && !event.shiftKey &&
          !event.ctrlKey && !event.metaKey && !event.altKey && !event.isComposing) {
        event.preventDefault();
        acceptPromptSuggestion();
        return true;
      }
      return false;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (wikiItems.length > 0) setWikiActiveIndex((i) => (i + 1) % wikiItems.length);
      return true;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      if (wikiItems.length > 0) setWikiActiveIndex((i) => (i - 1 + wikiItems.length) % wikiItems.length);
      return true;
    }
    if (
      (event.key === "Enter" && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) ||
      event.key === "Tab"
    ) {
      if (wikiItems.length > 0) {
        event.preventDefault();
        selectWikiSuggestion(wikiItems[wikiActiveIndex]?.title ?? wikiItems[0].title);
        return true;
      }
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setWikiQuery(null);
      return true;
    }
    return false;
  };

  // Re-read the effective effort whenever the active agent changes; the
  // model switch refreshes its own path.
  useEffect(() => {
    if (!activeAgent || !showEffort) return;
    props.onRefreshEffort?.();
  }, [activeAgent, showEffort, props.onRefreshEffort]);

  useEffect(() => {
    if (focusInput) editorRef.current?.focus();
  }, [focusInput]);

  // Click-outside closes whichever composer popover is open. pointerdown
  // (capture) so the close lands before any click the same gesture
  // triggers elsewhere — e.g. the send button submits while the list is
  // already folding away. Both pills stay excluded: their own clicks go
  // through the toggles.
  useEffect(() => {
    if (!modelPickerOpen && !effortPickerOpen && !wikiOpen && !slashOpen && !fileOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!(event.target instanceof Element)) return;
      if (event.target.closest("[data-composer-popover]")) return;
      setModelPickerOpen(false);
      setEffortPickerOpen(false);
      setWikiQuery(null);
      setSlashQuery(null);
      setFileQuery(null);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => document.removeEventListener("pointerdown", onPointerDown, true);
  }, [modelPickerOpen, effortPickerOpen, wikiOpen, slashOpen, fileOpen]);

  const modelPickerBody = (
    <ModelPicker
      modelCatalog={props.modelCatalog ?? []}
      modelGroups={props.modelGroups ?? []}
      modelInfo={props.modelInfo}
      currentModelSpec={props.currentModelSpec ?? null}
      error={modelPickerError}
      autoFocus={!isMobile}
      groupByProvider={props.groupModelsByProvider !== false}
      onSelect={(spec) => void props.onChangeModel?.(activeAgent, spec)}
      onClose={() => setModelPickerOpen(false)}
    />
  );

  const effortPickerBody = props.agentEffort === null ? (
    <div className="p-3 text-xs text-muted-foreground">{t("composer.noThinking")}</div>
  ) : (
    <div className="p-1">
      {effortItems.map((option) => {
        const active = props.agentEffort === option.value;
        return (
          <button
            key={option.value}
            type="button"
            onClick={() => {
              setEffortPickerOpen(false);
              if (!active) void props.onChangeEffort?.(activeAgent, option.value);
            }}
            data-checked={active ? "true" : undefined}
            data-effort-option={option.value}
            className="flex min-h-10 w-full items-center gap-2 rounded-md px-3 py-2 text-sm outline-none hover:bg-accent focus-visible:bg-accent md:min-h-0 md:px-2 md:py-1.5"
          >
            <span>{option.label}</span>
            {option.hint && option.hint !== option.label && (
              <span className="text-xs text-muted-foreground">{option.hint}</span>
            )}
            {active && <Check className="ml-auto size-3.5 shrink-0" />}
          </button>
        );
      })}
    </div>
  );

  return (
    <form
      className="relative shrink-0 px-2 pb-2 pt-0 sm:px-3 sm:pb-3 keyboard-open:pb-1"
      onSubmit={(event) => {
        event.preventDefault();
        submitComposer();
      }}
    >
      {/* Model switcher: bottom sheet on mobile, floating popover on desktop. */}
      {isMobile ? (
        <Sheet open={modelPickerOpen} onOpenChange={setModelPickerOpen}>
          <SheetContent side="bottom" data-composer-popover="" className="p-0 pb-safe">
            <SheetHeader className="px-4 pb-2 pt-3">
              <SheetTitle className="text-sm">{t("composer.switchModel")}</SheetTitle>
            </SheetHeader>
            {modelPickerOpen && modelPickerBody}
          </SheetContent>
        </Sheet>
      ) : modelPickerOpen && (
        <div
          data-composer-popover=""
          className="absolute inset-x-2 bottom-full z-30 mb-2 overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg sm:inset-x-3"
        >
          {modelPickerBody}
        </div>
      )}
      {/* Reasoning-effort switcher: bottom sheet on mobile, floating popover on desktop. */}
      {isMobile ? (
        <Sheet open={effortPickerOpen} onOpenChange={setEffortPickerOpen}>
          <SheetContent side="bottom" data-composer-popover="" className="px-2 pb-safe pt-2">
            <SheetHeader className="px-2 pb-1">
              <SheetTitle className="text-sm">{t("composer.effortLabel")}</SheetTitle>
            </SheetHeader>
            {effortPickerBody}
          </SheetContent>
        </Sheet>
      ) : effortPickerOpen && (
        <div
          data-composer-popover=""
          className="absolute bottom-full left-2 z-30 mb-2 w-48 overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg sm:left-3"
        >
          {effortPickerBody}
        </div>
      )}
      {props.pendingQuestions}
      {/* Slash command & skill autocomplete popover triggered by `/` (or Codex `$`). */}
      {slashOpen && (
        <div
          ref={slashMenuRef}
          data-composer-popover=""
          data-testid="composer-slash-menu"
          role="listbox"
          aria-label={t("composer.slashCommands")}
          className="absolute inset-x-2 bottom-full z-30 mb-2 overflow-hidden rounded-xl border bg-popover text-popover-foreground shadow-lg sm:inset-x-3"
        >
          <div className="max-h-56 overflow-y-auto p-1 md:max-h-72">
            {slashMatch.flat.length > 0 ? (() => {
              let flatOffset = 0;
              return slashMatch.groups.map((group) => {
                const startIndex = flatOffset;
                flatOffset += group.items.length;
                const showHeading = slashMatch.groups.length > 1 || group.kind === "skill";
                return (
                  <div key={group.kind} className={startIndex > 0 ? "mt-1 border-t pt-1" : undefined}>
                    {showHeading && (
                      <div className="px-2 py-1 text-[11px] font-medium text-muted-foreground">
                        {group.kind === "skill" ? t("composer.slashSkillsGroup") : t("composer.slashCommandsGroup")}
                      </div>
                    )}
                    {group.items.map((command, offset) => {
                      const index = startIndex + offset;
                      const active = index === slashActiveIndex;
                      const invocation = formatSlashInvocation(command);
                      const isSkill = command.kind === "skill";
                      return (
                        <button
                          key={`${command.kind ?? "command"}:${invocation}`}
                          type="button"
                          role="option"
                          aria-selected={active}
                          data-slash-option={invocation}
                          data-slash-kind={command.kind ?? "command"}
                          onMouseDown={(event) => {
                            event.preventDefault();
                            selectSlashCommand(command);
                          }}
                          onMouseEnter={() => setSlashActiveIndex(index)}
                          className={cn(
                            "flex min-h-10 w-full items-center gap-2 rounded-md px-2.5 py-2 text-left text-sm outline-none transition-colors md:min-h-0 md:px-2 md:py-1.5",
                            active ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
                          )}
                        >
                          {isSkill ? (
                            <Sparkles className="size-3.5 shrink-0 text-muted-foreground" />
                          ) : (
                            <Terminal className="size-3.5 shrink-0 text-muted-foreground" />
                          )}
                          <span className="shrink-0 font-mono text-[13px] font-medium">{invocation}</span>
                          {command.inputHint && (
                            <span className="shrink-0 truncate max-w-36 font-mono text-[11px] text-muted-foreground/80">
                              {command.inputHint}
                            </span>
                          )}
                          {command.description && (
                            <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
                              {command.description}
                            </span>
                          )}
                        </button>
                      );
                    })}
                  </div>
                );
              });
            })() : (
              <div className="px-2.5 py-2 text-xs text-muted-foreground" data-slash-loading="">
                {t("composer.slashLoading")}
              </div>
            )}
          </div>
          {slashMatch.flat.length > 0 && (
            <div className="hidden items-center justify-between border-t bg-muted/35 px-2.5 py-1 text-[10px] text-muted-foreground md:flex">
              <span>{t("composer.slashMenuHint")}</span>
              {props.slashLoading && <span>{t("composer.slashLoading")}</span>}
            </div>
          )}
        </div>
      )}
      {/* Wikilink completion popover triggered by `[[` or `【【`. */}
      {fileOpen && (
        <div
          ref={fileMenuRef}
          data-composer-popover=""
          data-testid="composer-file-menu"
          className="absolute inset-x-2 bottom-full z-30 mb-2 max-h-48 overflow-y-auto rounded-xl border bg-popover p-1 text-popover-foreground shadow-lg sm:inset-x-3 md:max-h-64"
        >
          {filePaths.length > 0 ? (
            <div role="listbox" aria-label={t("composer.workspaceFiles")}>
              {filePaths.map((path, index) => (
                <button
                  key={path}
                  type="button"
                  role="option"
                  aria-selected={index === fileActiveIndex}
                  tabIndex={-1}
                  title={path}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => selectWorkspaceFile(path)}
                  onMouseEnter={() => setFileActiveIndex(index)}
                  className={cn(
                    "flex min-h-10 w-full items-center gap-2 rounded-md px-2.5 py-2 text-left text-sm outline-none md:min-h-0 md:px-2 md:py-1.5",
                    index === fileActiveIndex ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
                  )}
                >
                  <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 truncate">{path}</span>
                </button>
              ))}
            </div>
          ) : (
            <div role="status" className="px-2.5 py-2 text-xs text-muted-foreground">
              {t(!currentFileResults ? "composer.workspaceFilesLoading" :
                currentFileResults.failed ? "composer.workspaceFilesError" : "composer.workspaceFilesEmpty")}
            </div>
          )}
        </div>
      )}
      {wikiOpen && (
        <div
          data-composer-popover=""
          data-testid="composer-wikilink-menu"
          role="listbox"
          className="absolute inset-x-2 bottom-full z-30 mb-2 max-h-48 overflow-y-auto rounded-xl border bg-popover p-1 text-popover-foreground shadow-lg sm:inset-x-3 md:max-h-64"
        >
          {wikiItems.length > 0 ? (
            wikiItems.map((item, index) => {
              const active = index === wikiActiveIndex;
              return (
                <button
                  key={item.id}
                  type="button"
                  role="option"
                  aria-selected={active}
                  data-wikilink-option={item.title}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    selectWikiSuggestion(item.title);
                  }}
                  onMouseEnter={() => setWikiActiveIndex(index)}
                  className={cn(
                    "flex min-h-10 w-full items-center gap-2 rounded-md px-2.5 py-2 text-left text-sm outline-none transition-colors md:min-h-0 md:px-2 md:py-1.5",
                    active ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
                  )}
                >
                  <BookOpen className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate">{item.title}</span>
                </button>
              );
            })
          ) : (
            <div className="px-2.5 py-1.5 text-xs text-muted-foreground" data-wiki-hint-loading="">…</div>
          )}
        </div>
      )}
      <div
        className="agent-composer-card rounded-2xl border border-border bg-card shadow-xs transition-[border-color,box-shadow]"
        onMouseDown={(event) => {
          if (event.button !== 0 || !(event.target instanceof Element)) return;
          if (
            event.target.closest(
              "button, a, input, select, textarea, summary, [role='button'], [data-composer-input], .cm-editor",
            )
          ) {
            return;
          }
          event.preventDefault();
          editorRef.current?.focus();
        }}
      >
        {imageError && <p role="alert" className="px-3 pt-2 text-xs text-destructive">{imageError}</p>}
        {pasting && <p role="status" className="px-3 pt-2 text-xs text-muted-foreground">{t("image.reading")}</p>}
        <DraftContextAttachments resources={attachedDraft?.resources ?? []} onRemove={resource => props.onDraftChange(visibleDraft + serializeContext((attachedDraft?.resources ?? []).filter(item => resourceKey(item) !== resourceKey(resource))))}>
          {props.contextAttachments}
        </DraftContextAttachments>
        <div className={cn("flex items-end gap-2 px-2.5 pt-2", !showToolbar && "pb-2")}>
          <ComposerEditor
            ref={editorRef}
            value={visibleDraft}
            ariaLabel={props.inputLabel ?? t("composer.placeholder")}
            placeholder={promptSuggestion ?? props.placeholder ?? t("composer.inputPlaceholder", { prompt: t("composer.placeholder") })}
            slashCommands={allSlashCommands}
            onChange={(nextValue) => {
              props.onDraftChange(nextValue + serializeContext(attachedDraft?.resources ?? []));
            }}
            onSelectionChange={syncComposerQueries}
            onPasteImages={imagePaste ? (files, pastedText) => void handlePasteImages(files, pastedText) : undefined}
            onSubmitShortcut={submitComposer}
            onMenuKeyDown={handleMenuKeyDown}
          />
          {promptSuggestion && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="mb-0.5 shrink-0 text-xs text-muted-foreground"
              aria-label={t("composer.acceptSuggestion")}
              title={t("composer.acceptSuggestion")}
              onClick={acceptPromptSuggestion}
            >
              {isMobile ? t("composer.acceptSuggestion") : "Tab"}
            </Button>
          )}
          {primaryAction ? (
            <Button
              type="button"
              size="icon"
              variant="secondary"
              className="mb-0.5 shrink-0 rounded-full"
              disabled={"pending" in primaryAction}
              aria-busy={"pending" in primaryAction}
              aria-label={primaryAction.label}
              title={primaryAction.label}
              onClick={"onActivate" in primaryAction ? primaryAction.onActivate : undefined}
            >
              {"pending" in primaryAction
                ? <LoaderCircle className="animate-spin motion-reduce:animate-none" />
                : activation ? <Power /> : <Square className="size-3.5 fill-current" />}
            </Button>
          ) : turnActive && !(props.replaceCancelWithSend && hasContent) ? (
            /* 回合进行中:保留终止键(外圈虚线环旋转,颜色跟随生命周期状态);
             * 用户输入了新内容时同时展示发送键,便于鼠标/移动端直接入队。 */
            <div className="mb-0.5 flex shrink-0 items-center gap-1.5">
              {hasContent && (
                <Button
                  type="submit"
                  size="icon"
                  className="shrink-0 rounded-full"
                  disabled={props.sendDisabled || pasting || busy === "send"}
                  aria-label={t("composer.send")}
                  title={t("composer.sendTitle")}
                >
                  <ArrowUp />
                </Button>
              )}
              <span className="relative flex shrink-0">
                <span
                  aria-hidden
                  data-status-ring=""
                  className={cn(
                    "pointer-events-none absolute -inset-1 animate-spin rounded-full border-2 border-dashed motion-reduce:animate-none",
                    tone.border,
                  )}
                />
                <Button
                  type="button"
                  size="icon"
                  variant="secondary"
                  className={cn("rounded-full", tone.text)}
                  onClick={props.onCancel}
                  aria-label={t("composer.cancel")}
                  title={t("composer.cancelTitle", { status: running || t("composer.runningDefault") })}
                >
                  <Square className="size-3.5 fill-current" />
                </Button>
              </span>
            </div>
          ) : (
            <Button
              type="submit"
              size="icon"
              className="mb-0.5 shrink-0 rounded-full"
              disabled={props.sendDisabled || !hasContent || pasting || busy === "send"}
              aria-label={t("composer.send")}
              title={t("composer.sendTitle")}
            >
              <ArrowUp />
            </Button>
          )}
        </div>
        {Boolean(showToolbar) && <div className="flex flex-wrap items-center gap-x-2 gap-y-1 px-2.5 pb-2 pt-1 text-xs text-muted-foreground md:flex-nowrap md:text-[11px]">
          {showModel && <button
            type="button"
            data-composer-popover=""
            onClick={() => void toggleModelPicker()}
            aria-expanded={modelPickerOpen}
            aria-label={t("composer.switchModel")}
            title={currentGroup
              ? t("modelGroup.groupTitle", { group: currentGroup.name, model: props.currentModelSpec ?? "?", reason: switchReason ? t("modelGroup.switched", { reason: switchReason }) : "" })
              : props.currentModelSpec ? t("composer.currentModelTitle", { spec: props.currentModelSpec }) : t("composer.chooseModel")}
            className={cn(
              "flex min-h-8 max-w-[55%] shrink-0 items-center gap-1 rounded-md px-2 py-1 text-foreground transition hover:bg-accent hover:text-accent-foreground sm:max-w-[45%] md:min-h-0 md:px-1.5 md:py-0.5",
              modelPickerOpen && "bg-accent",
            )}
          >
            <Cpu className="size-3 shrink-0 text-muted-foreground" />
            <span className="truncate" data-testid="composer-model-label">{currentModelShort ?? t("composer.chooseModel")}</span>
            <ChevronDown className={cn("size-3 shrink-0 transition-transform", modelPickerOpen && "rotate-180")} />
          </button>}
          {/* Why the strategy group changed member this turn — outside the
              pill, which truncates, so the reason stays readable. */}
          {switchReason && (
            <span data-model-switch-reason="" className="min-w-0 truncate rounded bg-secondary px-1.5 py-0.5 text-[10px] text-secondary-foreground" title={switchReason}>
              {t("modelGroup.switched", { reason: switchReason })}
            </span>
          )}
          {showEffort && <button
            type="button"
            data-composer-popover=""
            onClick={toggleEffortPicker}
            aria-expanded={effortPickerOpen}
            aria-label={t("composer.effortLabel")}
            disabled={props.agentEffort === null}
            title={props.agentEffort === null ? t("composer.noThinking") : t("composer.iconTitle", { label: t("composer.effortLabel"), value: currentEffortLabel })}
            className={cn(
              "flex size-7 shrink-0 items-center justify-center rounded-md transition hover:bg-accent hover:text-accent-foreground disabled:pointer-events-none disabled:opacity-50 pointer-coarse:size-11",
              effortPickerOpen && "bg-accent",
            )}
          >
            <Brain className="size-3.5" />
            {/* The name lives in the tooltip; kept in the DOM for the accessible label and tests. */}
            <span className="sr-only" data-testid="composer-effort-label">{currentEffortLabel}</span>
          </button>}
          {showPermission && <DropdownMenu>
            <DropdownMenuTrigger
              type="button"
              data-composer-popover=""
              aria-label={t("composer.permissionLabel")}
              title={props.permission?.title ?? t("composer.iconTitle", { label: t("composer.permissionLabel"), value: props.permission!.label })}
              className={cn(
                "flex size-7 shrink-0 items-center justify-center rounded-md transition hover:bg-accent hover:text-accent-foreground data-[state=open]:bg-accent pointer-coarse:size-11",
              )}
            >
              <Shield className="size-3.5" />
              <span className="sr-only" data-testid="composer-permission-label">{props.permission!.label}</span>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="w-64" data-permission-option-menu="">
              <DropdownMenuGroup>
                {props.permissionOptions!.map((option) => (
                  <DropdownMenuItem
                    key={option.value}
                    data-permission-option={option.value}
                    data-checked={option.value === props.permission!.value ? "true" : undefined}
                    onClick={() => {
                      if (option.value !== props.permission!.value) void props.onChangePermission!(activeAgent, option.value);
                    }}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-sm">{option.label}</div>
                      {option.description && <div className="text-xs text-muted-foreground">{option.description}</div>}
                    </div>
                    {option.value === props.permission!.value && <Check className="size-3.5 shrink-0" />}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>}
          <div className="ml-auto flex shrink-0 items-center gap-0.5">
            {props.contextUsage && <ContextUsageRing usage={props.contextUsage} />}
            {props.contextControl}
            {(allSlashCommands.length > 0 || props.onSlashOpen) && (
              <Button
                type="button"
                size="icon-xs"
                variant="ghost"
                data-composer-popover=""
                data-testid="composer-slash-trigger"
                aria-label={t("composer.slashCommands")}
                title={t("composer.slashCommandsTitle")}
                aria-expanded={slashOpen}
                disabled={!activeAgent}
                onClick={() => {
                  if (slashOpen) {
                    setSlashQuery(null);
                    return;
                  }
                  dismissedSlashRef.current = null;
                  editorRef.current?.insertSlashTrigger();
                }}
              >
                <SquareSlash className="size-3.5" />
              </Button>
            )}
            {showCompact && <Button
              size="icon-xs"
              variant="ghost"
              aria-label={t("composer.compact")}
              title={t("composer.compactTitle")}
              disabled={!activeAgent}
              onClick={props.onCompact}
            >
              <Archive className="size-3.5" />
            </Button>}
          </div>
        </div>}
      </div>
    </form>
  );
}

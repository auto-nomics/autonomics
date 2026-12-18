import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  CornerDownLeft,
  Folder,
  Loader2,
  Plug,
  Search,
  Settings2,
  ShieldAlert,
  ShieldCheck,
  ShieldOff,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";
import { createAcpSession } from "./acp-api";
import { ensureAcpWorkspacesLoaded, useAcpWorkspaces } from "./acp-workspace-store";
import { AcpAgentIcon } from "./acp-agent-icon";
import {
  cacheAcpSessionDetail,
  ensureAcpLoaded,
  openAcpHarnessesTab,
  openAcpSessionTab,
  submitAcpPrompt,
  useAcpState,
} from "./acp-store";
import { leafName } from "@/features/agent";
import type {
  HarnessConfig,
  McpAccessMode,
  PermissionMode,
  SessionDetail,
} from "./acp-types";

const PERMISSION_MODES: PermissionMode[] = [
  "ask",
  "auto_allow_workspace",
  "auto_allow_all",
];
const PERMISSION_ICONS: Record<PermissionMode, typeof ShieldAlert> = {
  ask: ShieldAlert,
  auto_allow_workspace: ShieldCheck,
  auto_allow_all: ShieldOff,
};
const PERMISSION_DESCRIPTION_KEYS: Record<PermissionMode, string> = {
  ask: "permissions.askDesc",
  auto_allow_workspace: "permissions.autoAllowWorkspaceDesc",
  auto_allow_all: "permissions.autoAllowAllDesc",
};

/** MCP is one choice: off, or an access tier (which implies attaching). */
type McpChoice = "off" | McpAccessMode;
const MCP_CHOICES: McpChoice[] = ["off", "read_only", "curate", "full"];

/** The option-bar panels; at most one is unfolded at a time. */
type Panel = "permission" | "mcp" | "cwd" | "more" | null;

/** Above this many harnesses the rail gets a filter box (Orca's picker search). */
const RAIL_FILTER_THRESHOLD = 8;

const chipClass =
  "inline-flex h-7 max-w-full items-center gap-1.5 rounded-md px-2 text-xs font-normal text-muted-foreground transition-colors hover:bg-accent hover:text-foreground aria-expanded:bg-accent aria-expanded:text-foreground aria-pressed:bg-accent aria-pressed:text-foreground disabled:pointer-events-none disabled:opacity-50 [&_svg]:size-3.5 [&_svg]:shrink-0";

/**
 * New ACP session launcher, laid out like Orca's agent launch card: pick the
 * agent on an icon rail, optionally type the first prompt, adjust the few
 * launch options inline, and Enter starts. Everything else stays folded so the
 * common path is one click.
 */
export function NewAcpSessionDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  initialHarnessId?: string;
  /** Opens the session in this workspace: its directory, mounts and defaults apply. */
  initialWorkspaceId?: string;
  /** When supplied, receives the newly created session instead of opening a workbench tab. */
  onCreated?: (detail: SessionDetail) => void;
  /** Mirrors the in-flight create so the triggering harness row can show it. */
  onCreatingChange?: (harnessId: string | null) => void;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const enabledHarnesses = useMemo(
    () => acp.harnesses.filter((h) => h.enabled),
    [acp.harnesses],
  );
  const recentCwds = useMemo(() => {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const s of acp.sessions) {
      if (s.cwd && !seen.has(s.cwd)) {
        seen.add(s.cwd);
        out.push(s.cwd);
      }
      if (out.length >= 5) break;
    }
    return out;
  }, [acp.sessions]);

  const [harnessId, setHarnessId] = useState("");
  const [prompt, setPrompt] = useState("");
  const [title, setTitle] = useState("");
  const [cwd, setCwd] = useState("");
  const [workspaceId, setWorkspaceId] = useState<string | null>(null);
  const [additionalDirsText, setAdditionalDirsText] = useState("");
  const [permissionMode, setPermissionMode] = useState<PermissionMode>("ask");
  const [mcpChoice, setMcpChoice] = useState<McpChoice>("read_only");
  const [panel, setPanel] = useState<Panel>(null);
  const [railQuery, setRailQuery] = useState("");
  const [creating, setCreating] = useState(false);

  const harness = enabledHarnesses.find((h) => h.id === harnessId);
  const wasOpen = useRef(false);
  const workspaces = useAcpWorkspaces().workspaces ?? [];
  const chosenWorkspace = workspaceId ? workspaces.find((item) => item.id === workspaceId) : undefined;
  // Workspaces without a session are still places to start one.
  const recentWorkspaces = useMemo(
    () => workspaces.filter((item) => !item.archived).slice(0, 6),
    [workspaces],
  );

  const applyHarness = (target: HarnessConfig) => {
    setHarnessId(target.id);
    setCwd(target.default_cwd ?? "");
    setPermissionMode(target.permission_mode);
    setMcpChoice(target.attach_mcp ? target.mcp_access ?? "read_only" : "off");
  };

  // Fields reset per open, not per store change: a slow harness load must not
  // wipe a prompt that is already typed.
  useEffect(() => {
    if (!props.open) {
      wasOpen.current = false;
      return;
    }
    ensureAcpLoaded();
    void ensureAcpWorkspacesLoaded();
    if (!wasOpen.current) {
      wasOpen.current = true;
      setPrompt("");
      setTitle("");
      setAdditionalDirsText("");
      // A session started from a workspace shows which directory it binds to.
      setPanel(props.initialWorkspaceId ? "cwd" : null);
      setRailQuery("");
      setWorkspaceId(props.initialWorkspaceId ?? null);
      const chosen =
        enabledHarnesses.find((h) => h.id === props.initialHarnessId) ??
        enabledHarnesses[0];
      if (chosen) applyHarness(chosen);
      else setHarnessId("");
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.open]);

  // Harnesses that arrive after the dialog opened select the preselected or first one.
  useEffect(() => {
    if (!props.open || enabledHarnesses.length === 0) return;
    if (enabledHarnesses.some((h) => h.id === harnessId)) return;
    applyHarness(
      enabledHarnesses.find((h) => h.id === props.initialHarnessId) ??
        enabledHarnesses[0],
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.open, enabledHarnesses, props.initialHarnessId, harnessId]);

  const togglePanel = (next: Exclude<Panel, null>) =>
    setPanel((current) => (current === next ? null : next));

  const handleCreate = async () => {
    if (!harness || creating) return;
    const text = prompt.trim();
    setCreating(true);
    props.onCreatingChange?.(harness.id);
    try {
      const additional_dirs = additionalDirsText
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
      // A workspace names the directory; a loose `cwd` is for a session in none.
      const detail = await createAcpSession({
        harness_id: harness.id,
        workspace_id: workspaceId ?? undefined,
        title: title.trim() || undefined,
        cwd: workspaceId ? undefined : cwd.trim() || undefined,
        additional_dirs,
        permission_mode: permissionMode,
        attach_mcp: mcpChoice !== "off",
        mcp_access: mcpChoice === "off" ? "read_only" : mcpChoice,
        auto_start: true,
      });
      cacheAcpSessionDetail(detail);
      props.onOpenChange(false);
      if (props.onCreated) {
        props.onCreated(detail);
      } else {
        openAcpSessionTab(detail.id, detail.title);
      }
      if (text) {
        // The prompt queues through the store like any other send; the session
        // view shows it while the harness warms up.
        void submitAcpPrompt(detail.id, text).catch((cause) =>
          toast.error(cause instanceof Error ? cause.message : String(cause)),
        );
      }
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : String(cause));
      props.onCreatingChange?.(null);
    } finally {
      setCreating(false);
    }
  };

  const visibleHarnesses = useMemo(() => {
    const query = railQuery.trim().toLowerCase();
    if (!query) return enabledHarnesses;
    return enabledHarnesses.filter(
      (h) =>
        h.name.toLowerCase().includes(query) ||
        h.command.toLowerCase().includes(query),
    );
  }, [enabledHarnesses, railQuery]);

  const PermissionIcon = PERMISSION_ICONS[permissionMode];
  const canCreate = Boolean(harness) && !creating;
  const hasPrompt = prompt.trim().length > 0;

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent className="sm:max-w-lg" data-acp-launch-dialog="">
        <DialogHeader>
          <DialogTitle>{t("newSessionDialog.title")}</DialogTitle>
          <DialogDescription>{t("newSessionDialog.description")}</DialogDescription>
        </DialogHeader>

        {enabledHarnesses.length === 0 ? (
          <div className="space-y-3 py-2 text-sm text-muted-foreground">
            <p>{t("newSessionDialog.noEnabledHarness")}</p>
            <Button
              size="sm"
              onClick={() => {
                props.onOpenChange(false);
                openAcpHarnessesTab();
              }}
            >
              {t("sidebar.configureHarness")}
            </Button>
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            {/* Harness rail: the whole agent list as icons, like Orca's picker rail. */}
            <div className="flex flex-col gap-1.5">
              <div role="radiogroup" aria-label={t("newSessionDialog.harness")} className="flex flex-wrap gap-1">
                {visibleHarnesses.map((h) => {
                  const checked = h.id === harnessId;
                  const label = t("newSessionDialog.launchWith", { name: h.name });
                  return (
                    <button
                      key={h.id}
                      type="button"
                      role="radio"
                      aria-checked={checked}
                      aria-label={label}
                      title={label}
                      data-acp-launch-harness={h.id}
                      onClick={() => applyHarness(h)}
                      onKeyDown={(event) => {
                        if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                        event.preventDefault();
                        const step = event.key === "ArrowRight" ? 1 : -1;
                        const index = visibleHarnesses.findIndex((item) => item.id === h.id);
                        const next =
                          visibleHarnesses[(index + step + visibleHarnesses.length) % visibleHarnesses.length];
                        applyHarness(next);
                        event.currentTarget.parentElement
                          ?.querySelector<HTMLButtonElement>(`[data-acp-launch-harness="${next.id}"]`)
                          ?.focus();
                      }}
                      className={cn(
                        "inline-flex h-7 max-w-40 items-center gap-1.5 rounded-md border border-transparent px-2 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                        checked && "border-border/60 bg-muted/60 text-foreground",
                      )}
                    >
                      <AcpAgentIcon
                        preset={h.preset}
                        name={h.name}
                        variant="inline"
                        size={14}
                        custom={!h.preset}
                      />
                      <span className="truncate">{h.name}</span>
                    </button>
                  );
                })}
              </div>
              {enabledHarnesses.length > RAIL_FILTER_THRESHOLD && (
                <div className="relative">
                  <Search
                    aria-hidden
                    className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground"
                  />
                  <Input
                    value={railQuery}
                    onChange={(e) => setRailQuery(e.target.value)}
                    onKeyDown={(event) => {
                      // Clearing the filter keeps the dialog; a second Escape closes it.
                      if (event.key === "Escape" && railQuery) {
                        event.stopPropagation();
                        setRailQuery("");
                      }
                    }}
                    placeholder={t("newSessionDialog.searchHarnesses")}
                    aria-label={t("newSessionDialog.searchHarnesses")}
                    className="h-7 pl-7 text-xs"
                  />
                </div>
              )}
              {harness ? (
                <p
                  className="flex min-w-0 items-center gap-1.5 px-1 text-[11px] text-muted-foreground"
                  data-acp-launch-harness-summary={harness.id}
                >
                  <span className="truncate font-mono">{harness.command}</span>
                  {harness.default_cwd ? (
                    <>
                      <span aria-hidden>·</span>
                      <span className="truncate" title={harness.default_cwd}>
                        {t("newSessionDialog.cwdDefault", { dir: harness.default_cwd })}
                      </span>
                    </>
                  ) : null}
                </p>
              ) : (
                visibleHarnesses.length === 0 && (
                  <p className="px-1 text-[11px] text-muted-foreground">
                    {t("newSessionDialog.noHarnessMatch")}
                  </p>
                )
              )}
            </div>

            {/* The first prompt: Enter starts the session and sends it. */}
            <Textarea
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter" || event.shiftKey) return;
                if (event.nativeEvent.isComposing) return;
                event.preventDefault();
                void handleCreate();
              }}
              placeholder={t("newSessionDialog.promptPlaceholder")}
              aria-label={t("newSessionDialog.promptPlaceholder")}
              data-acp-launch-prompt=""
              rows={3}
              className="min-h-[4.5rem] resize-y text-sm"
              autoFocus
            />

            {/* Option bar: bare controls; each unfolds its choices inline. */}
            <div className="flex items-center gap-0.5" data-acp-launch-options="">
              <button
                type="button"
                className={chipClass}
                aria-expanded={panel === "permission"}
                aria-label={t("newSessionDialog.options.permission")}
                title={t("newSessionDialog.options.permission")}
                onClick={() => togglePanel("permission")}
              >
                <PermissionIcon />
                <span className={cn("max-w-32 truncate", panel === "permission" && "text-foreground")}>
                  {t(`permissions.${permissionMode}`)}
                </span>
              </button>
              <button
                type="button"
                className={chipClass}
                aria-expanded={panel === "mcp"}
                aria-label={t("mcpAccess.label")}
                title={t("mcpAccess.label")}
                onClick={() => togglePanel("mcp")}
              >
                <Plug />
                <span className={cn("max-w-32 truncate", panel === "mcp" && "text-foreground")}>
                  {mcpChoice === "off"
                    ? t("newSessionDialog.mcpOff")
                    : `${t("newSessionDialog.options.mcp")} · ${t(`mcpAccess.${mcpChoice}`)}`}
                </span>
              </button>
              <button
                type="button"
                className={chipClass}
                aria-expanded={panel === "cwd"}
                aria-label={t("newSessionDialog.cwd")}
                title={cwd.trim() || t("newSessionDialog.cwd")}
                onClick={() => togglePanel("cwd")}
              >
                <Folder />
                <span className={cn("max-w-40 truncate", panel === "cwd" && "text-foreground")}>
                  {cwd.trim() ? leafName(cwd.trim()) || cwd.trim() : t("newSessionDialog.cwdLeafDefault")}
                </span>
              </button>
              <span className="flex-1" />
              <button
                type="button"
                className={chipClass}
                aria-expanded={panel === "more"}
                onClick={() => togglePanel("more")}
              >
                <Settings2 />
                <span>{t("newSessionDialog.options.more")}</span>
                <ChevronDown className={cn("transition-transform", panel === "more" && "rotate-180")} />
              </button>
            </div>

            {panel === "permission" && (
              <div role="radiogroup" aria-label={t("newSessionDialog.options.permission")} className="grid gap-0.5">
                {PERMISSION_MODES.map((mode) => {
                  const Icon = PERMISSION_ICONS[mode];
                  return (
                    <ChoiceRow
                      key={mode}
                      checked={permissionMode === mode}
                      onSelect={() => { setPermissionMode(mode); setPanel(null); }}
                      icon={<Icon />}
                      label={t(`permissions.${mode}`)}
                      description={t(PERMISSION_DESCRIPTION_KEYS[mode])}
                      testId={`permission:${mode}`}
                    />
                  );
                })}
              </div>
            )}

            {panel === "mcp" && (
              <div role="radiogroup" aria-label={t("mcpAccess.label")} className="grid gap-0.5">
                {MCP_CHOICES.map((choice) => (
                  <ChoiceRow
                    key={choice}
                    checked={mcpChoice === choice}
                    onSelect={() => { setMcpChoice(choice); setPanel(null); }}
                    label={
                      choice === "off"
                        ? t("newSessionDialog.mcpOff")
                        : `${t("newSessionDialog.options.mcp")} · ${t(`mcpAccess.${choice}`)}`
                    }
                    description={
                      choice === "off"
                        ? t("newSessionDialog.mcpOffDesc")
                        : t(`mcpAccess.hint.${choice}`)
                    }
                    testId={`mcp:${choice}`}
                  />
                ))}
              </div>
            )}

            {panel === "cwd" && (
              <div className="grid gap-1.5 rounded-lg border border-border/60 p-2">
                <Input
                  value={chosenWorkspace ? chosenWorkspace.root_path : cwd}
                  onChange={(e) => setCwd(e.target.value)}
                  disabled={Boolean(chosenWorkspace)}
                  placeholder={t("newSessionDialog.cwdPlaceholder")}
                  aria-label={t("newSessionDialog.cwd")}
                  data-acp-launch-cwd=""
                  data-acp-launch-workspace={chosenWorkspace?.id ?? ""}
                  className="h-8 font-mono text-xs"
                  autoCapitalize="none"
                  autoCorrect="off"
                  spellCheck={false}
                  autoFocus
                />
                {recentWorkspaces.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1" data-testid="acp-launch-workspaces">
                    <span className="text-[11px] text-muted-foreground">
                      {t("newSessionDialog.workspaces")}:
                    </span>
                    {chosenWorkspace && (
                      <button
                        type="button"
                        className="rounded border bg-muted/50 px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                        onClick={() => { setWorkspaceId(null); setCwd(harness?.default_cwd ?? ""); }}
                      >
                        {t("newSessionDialog.noWorkspace")}
                      </button>
                    )}
                    {recentWorkspaces.map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        title={item.root_path}
                        aria-pressed={workspaceId === item.id}
                        data-acp-launch-workspace-pick={item.id}
                        onClick={() => setWorkspaceId(item.id)}
                        className={cn(
                          "rounded border px-1.5 py-0.5 text-[11px] hover:bg-accent hover:text-foreground",
                          workspaceId === item.id ? "border-primary bg-accent text-foreground" : "bg-muted/50 text-muted-foreground",
                        )}
                      >
                        {item.name}
                      </button>
                    ))}
                  </div>
                )}
                {recentCwds.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1">
                    <span className="text-[11px] text-muted-foreground">
                      {t("newSessionDialog.recentCwds")}:
                    </span>
                    {recentCwds.map((dir) => (
                      <button
                        key={dir}
                        type="button"
                        title={dir}
                        onClick={() => setCwd(dir)}
                        className="rounded border bg-muted/50 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground"
                      >
                        {leafName(dir)}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            )}

            {panel === "more" && (
              <div className="grid gap-2">
                <label className="grid gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    {t("newSessionDialog.sessionTitle")}
                  </span>
                  <Input
                    value={title}
                    onChange={(e) => setTitle(e.target.value)}
                    placeholder={t("newSessionDialog.sessionTitlePlaceholder")}
                  />
                </label>
                <label className="grid gap-1">
                  <span className="text-xs font-medium text-muted-foreground">
                    {t("newSessionDialog.additionalDirs")}
                  </span>
                  <Textarea
                    rows={2}
                    value={additionalDirsText}
                    onChange={(e) => setAdditionalDirsText(e.target.value)}
                    placeholder={t("newSessionDialog.additionalDirsPlaceholder")}
                    className="font-mono text-xs"
                    autoCapitalize="none"
                    autoCorrect="off"
                    spellCheck={false}
                  />
                </label>
              </div>
            )}
          </div>
        )}

        <div className="flex items-center gap-2">
          <span className="min-w-0 flex-1 text-[11px] text-muted-foreground">
            {hasPrompt ? t("newSessionDialog.promptHint") : null}
          </span>
          <Button variant="ghost" size="sm" disabled={creating} onClick={() => props.onOpenChange(false)}>
            {t("newSessionDialog.cancel")}
          </Button>
          {enabledHarnesses.length > 0 && (
            <Button size="sm" disabled={!canCreate} onClick={() => void handleCreate()}>
              {creating ? (
                <Loader2 aria-hidden className="animate-spin" />
              ) : (
                <CornerDownLeft aria-hidden className="opacity-60" />
              )}
              {creating
                ? t("newSessionDialog.creating")
                : hasPrompt
                  ? t("newSessionDialog.startWithPrompt")
                  : t("newSessionDialog.create")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** One radio row of an unfolded option: bare icon, name, and a one-line reason. */
function ChoiceRow(props: {
  checked: boolean;
  onSelect: () => void;
  label: string;
  description: string;
  icon?: React.ReactNode;
  testId: string;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={props.checked}
      data-launch-option={props.testId}
      onClick={props.onSelect}
      className={cn(
        "flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
        props.checked && "bg-accent",
      )}
    >
      <span
        className={cn(
          "mt-0.5 grid size-3.5 shrink-0 place-items-center [&_svg]:size-3.5",
          props.checked ? "text-foreground" : "text-muted-foreground",
        )}
      >
        {props.icon}
      </span>
      <span className="grid min-w-0 flex-1 gap-0.5">
        <span className={cn("truncate", props.checked ? "font-medium text-foreground" : "text-foreground/90")}>
          {props.label}
        </span>
        <span className="text-[11px] leading-snug text-muted-foreground">{props.description}</span>
      </span>
    </button>
  );
}

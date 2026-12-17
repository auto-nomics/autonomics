import { useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowLeftRight, ExternalLink, MessageSquareText, Plus, Search, Settings2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  AcpAgentIcon,
  AcpSessionBody,
  NewAcpSessionDialog,
  acpAgentStatus,
  cacheAcpSessionDetail,
  createAcpSession,
  ensureAcpLoaded,
  loadAcpSessionDetail,
  openAcpHarnessesTab,
  openAcpSessionTab,
  useAcpState,
  type HarnessConfig,
  type SessionDetail,
  type SessionSummary,
} from "@/features/acp";
import { AgentStatusIcon } from "@/features/agent";
import { Button } from "@/components/ui/button";
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command";
import type { AcpBody } from "./cell-kinds";

function sessionLabel(session: SessionSummary): string {
  return session.title || session.id;
}

/** Choose which ACP session a cell references: pick an existing session,
 *  quick-start a new one on a configured harness, or open the full creation dialog. */
function AcpSessionPicker({
  currentSessionId,
  saving,
  onPick,
  onCreate,
  onCreated,
  onCancel,
}: {
  currentSessionId?: string;
  saving: boolean;
  onPick: (session: SessionSummary) => void;
  onCreate: (harness: HarnessConfig) => Promise<boolean>;
  onCreated: (created: SessionDetail) => void;
  onCancel: () => void;
}) {
  const { t } = useTranslation("acp");
  const acp = useAcpState();
  const [creating, setCreating] = useState<string | null>(null);
  const [showCustom, setShowCustom] = useState(false);
  const enabled = acp.harnesses.filter((harness) => harness.enabled);
  const busy = saving || creating !== null;

  const create = async (harness: HarnessConfig) => {
    if (busy) return;
    setCreating(harness.id);
    try {
      await onCreate(harness);
    } finally {
      setCreating(null);
    }
  };

  return (
    <div
      className="flex h-full min-h-0 flex-1 flex-col text-sm"
      data-acp-cell-picker=""
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onCancel();
        }
      }}
    >
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden border-b border-border/50">
        <Command loop className="jump-palette-command flex min-h-0 flex-1 flex-col rounded-none! bg-transparent p-0">
          <CommandInput autoFocus placeholder="搜索现有 ACP 会话，或选择 Harness 快速新建…" />
          <CommandList className="min-h-0 flex-1 max-h-none overflow-y-auto px-0 py-1 [scrollbar-gutter:stable]">
            <CommandEmpty>未找到匹配的 ACP 会话或 Harness</CommandEmpty>
            {acp.sessions.length > 0 && (
              <CommandGroup heading="现有 ACP 会话">
                {acp.sessions.map((session) => (
                  <CommandItem
                    key={session.id}
                    disabled={busy}
                    shape="palette-row"
                    className="mx-0 gap-2.5 px-2.5 py-2"
                    value={`${sessionLabel(session)} ${session.harness_name} ${session.cwd}`}
                    data-checked={currentSessionId === session.id ? "true" : undefined}
                    onSelect={() => onPick(session)}
                  >
                    <span className="flex size-7 shrink-0 items-center justify-center rounded-md border border-border/50 bg-muted/35">
                      <AgentStatusIcon status={acpAgentStatus(session.status)} />
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate font-medium text-foreground">{sessionLabel(session)}</span>
                        {currentSessionId === session.id && (
                          <span className="shrink-0 rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                            {t("wiki:acpCell.currentBadge")}
                          </span>
                        )}
                      </div>
                      <div className="truncate text-[11px] text-muted-foreground/75" title={session.cwd || undefined}>
                        {session.harness_name}
                        {session.cwd ? ` · ${session.cwd}` : ""}
                      </div>
                    </div>
                    <span className="ml-auto shrink-0 text-[11px] text-muted-foreground">
                      {t(`status.${session.status}`)}
                    </span>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
            {enabled.length > 0 && (
              <CommandGroup heading="快速新建会话">
                {enabled.map((harness) => (
                  <CommandItem
                    key={harness.id}
                    disabled={busy}
                    shape="palette-row"
                    className="mx-0 gap-2.5 px-2.5 py-2"
                    value={`新建 new ${harness.name} ${harness.command}`}
                    onSelect={() => void create(harness)}
                  >
                    <span className="flex size-7 shrink-0 items-center justify-center rounded-md border border-border/50 bg-muted/35">
                      <AcpAgentIcon preset={harness.preset} name={harness.name} variant="inline" custom />
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate font-medium text-foreground">
                        {creating === harness.id ? `正在启动 ${harness.name}…` : `新建 · ${harness.name}`}
                      </div>
                      {harness.default_cwd && (
                        <div title={harness.default_cwd} className="truncate text-[11px] text-muted-foreground/75">
                          {harness.default_cwd}
                        </div>
                      )}
                    </div>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
          </CommandList>
        </Command>
      </div>
      <div className="flex shrink-0 items-center justify-between gap-2 pt-2 text-[11px] text-muted-foreground">
        <button
          type="button"
          disabled={busy}
          onClick={enabled.length > 0 ? () => setShowCustom(true) : openAcpHarnessesTab}
          className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 font-medium transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
        >
          {enabled.length > 0 ? <Plus className="size-3" /> : <Settings2 className="size-3" />}
          <span>{enabled.length > 0 ? "自定义新建会话…" : t("sidebar.configureHarness")}</span>
        </button>
        <Button type="button" size="xs" variant="ghost" disabled={busy} onClick={onCancel}>
          取消
        </Button>
      </div>
      {showCustom && <NewAcpSessionDialog open onOpenChange={setShowCustom} onCreated={onCreated} />}
    </div>
  );
}

/**
 * Embedded ACP cell inside a wiki entry: references a session of an external
 * ACP harness (`acp.db`). The cell keeps only the handle (`session_id`, title,
 * harness) plus a server-synced plain-text transcript; live timeline, process
 * control and permission gates come from the ACP store.
 */
export function AcpCell({
  body,
  editing,
  saving,
  fullscreen = false,
  onStartEdit,
  onCancelEdit,
  onBind,
}: {
  body: AcpBody | null;
  editing: boolean;
  saving: boolean;
  fullscreen?: boolean;
  onStartEdit: () => void;
  onCancelEdit: () => void;
  onBind: (next: AcpBody) => Promise<boolean>;
}) {
  const { t } = useTranslation(["acp", "wiki"]);
  const acp = useAcpState();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [picking, setPicking] = useState(false);
  const [newDialogOpen, setNewDialogOpen] = useState(false);
  const [createError, setCreateError] = useState("");
  const [checkedSessionId, setCheckedSessionId] = useState<string | null>(null);
  // "New session" on an unbound cell: open the creation dialog once edit mode is active.
  const [unboundCreate, setUnboundCreate] = useState(false);
  const [openedCreateDialog, setOpenedCreateDialog] = useState(false);

  const sessionId = body?.session_id ?? "";
  const detail = sessionId ? acp.details[sessionId] : undefined;
  const loading = sessionId ? (acp.detailLoading[sessionId] ?? false) : false;

  useEffect(() => {
    ensureAcpLoaded();
  }, []);

  useEffect(() => {
    if (!sessionId) {
      setCheckedSessionId(null);
      return;
    }
    let cancelled = false;
    setCheckedSessionId(null);
    void loadAcpSessionDetail(sessionId).finally(() => {
      if (!cancelled) setCheckedSessionId(sessionId);
    });
    return () => {
      cancelled = true;
    };
  }, [sessionId]);

  useEffect(() => {
    if (!editing) {
      setPicking(false);
      setNewDialogOpen(false);
      setUnboundCreate(false);
      setOpenedCreateDialog(false);
    }
  }, [editing]);

  useEffect(() => {
    if (!editing || !unboundCreate || openedCreateDialog) return;
    setOpenedCreateDialog(true);
    setNewDialogOpen(true);
  }, [editing, unboundCreate, openedCreateDialog]);

  // Leave edit mode when clicking outside the cell unless the target lives in
  // an overlay opened by the composer or picker (dialog, popover, select, menu).
  useEffect(() => {
    if (!editing || newDialogOpen) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      const cell = rootRef.current?.closest("[data-canvas-cell-boundary], [data-cell-kind='acp']") ?? rootRef.current;
      if (cell?.contains(target)) return;
      if (
        target instanceof Element &&
        target.closest(
          "[role='dialog'], [role='alertdialog'], [role='menu'], [role='listbox'], [data-composer-popover], [data-slot='popover-content'], [data-slot='dialog-content'], [data-slot='select-content'], [data-slot='dropdown-menu-content'], [data-acp-cell-picker]",
        )
      ) {
        return;
      }
      onCancelEdit();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [editing, newDialogOpen, onCancelEdit]);

  const bind = async (next: AcpBody): Promise<boolean> => {
    const ok = await onBind(next);
    if (ok) {
      setPicking(false);
      setCreateError("");
    }
    return ok;
  };

  const bindDetail = (created: SessionDetail) => {
    void bind({
      session_id: created.id,
      title: created.title,
      harness_id: created.harness_id,
      harness_name: created.harness_name,
    });
  };

  const createQuick = async (harness: HarnessConfig): Promise<boolean> => {
    setCreateError("");
    try {
      const created = await createAcpSession({
        harness_id: harness.id,
        title: undefined,
        cwd: harness.default_cwd?.trim() || undefined,
        permission_mode: harness.permission_mode,
        attach_mcp: harness.attach_mcp,
        mcp_access: harness.mcp_access,
        auto_start: true,
      });
      cacheAcpSessionDetail(created);
      return await bind({
        session_id: created.id,
        title: created.title,
        harness_id: created.harness_id,
        harness_name: created.harness_name,
      });
    } catch (cause) {
      setCreateError(cause instanceof Error ? cause.message : String(cause));
      return false;
    }
  };

  const renderPicker = (cancelAction: () => void) => (
    <div ref={rootRef} className="flex h-full min-h-0 flex-1 flex-col">
      <AcpSessionPicker
        currentSessionId={sessionId || undefined}
        saving={saving}
        onCancel={cancelAction}
        onCreated={bindDetail}
        onPick={(session) =>
          void bind({
            session_id: session.id,
            title: session.title,
            harness_id: session.harness_id,
            harness_name: session.harness_name,
          })
        }
        onCreate={createQuick}
      />
      {createError && (
        <p role="alert" className="mt-2 mb-0 text-xs text-destructive">
          {createError}
        </p>
      )}
      <NewAcpSessionDialog
        open={newDialogOpen}
        onOpenChange={setNewDialogOpen}
        onCreated={bindDetail}
      />
    </div>
  );

  // Unbound cell: read mode invites binding; edit mode opens the picker.
  if (!body || !sessionId) {
    if (!editing) {
      return (
        <div
          ref={rootRef}
          className="flex h-full min-h-[160px] flex-1 flex-col items-center justify-center gap-3.5 px-4 py-6 text-center"
          data-acp-cell-empty=""
        >
          <div className="flex size-10 items-center justify-center rounded-xl border border-border/60 bg-muted/40 text-muted-foreground">
            <MessageSquareText className="size-5" />
          </div>
          <div className="space-y-1">
            <p className="m-0 text-sm font-medium text-foreground">{t("wiki:acpCell.emptyTitle")}</p>
            <p className="m-0 max-w-sm text-xs leading-relaxed text-muted-foreground">
              {t("wiki:acpCell.emptyDescription")}
            </p>
          </div>
          <div className="flex flex-wrap items-center justify-center gap-2">
            <Button type="button" size="sm" variant="default" onClick={onStartEdit}>
              <Search className="size-3.5" />
              {t("wiki:acpCell.selectExistingAction")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => {
                setUnboundCreate(true);
                onStartEdit();
              }}
            >
              <Plus className="size-3.5" />
              {t("wiki:acpCell.createNewAction")}
            </Button>
          </div>
        </div>
      );
    }
    return renderPicker(onCancelEdit);
  }

  const missing = checkedSessionId === sessionId && !loading && !detail;

  if (editing && picking) {
    return renderPicker(() => setPicking(false));
  }

  if (!detail) {
    if (missing) {
      return (
        <div
          ref={rootRef}
          className={
            fullscreen
              ? "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-3 text-sm"
              : "flex flex-col gap-2 p-3 text-sm"
          }
          data-acp-cell={sessionId}
        >
          <div className="flex items-center gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span className="flex-1">引用的 ACP 会话（{body.title || sessionId}）已不存在或已被删除。</span>
            {editing ? (
              <Button type="button" size="xs" variant="outline" onClick={() => setPicking(true)}>
                重新选择
              </Button>
            ) : (
              <Button type="button" size="xs" variant="outline" onClick={onStartEdit}>
                切换会话
              </Button>
            )}
          </div>
          {body.transcript?.trim() && (
            <div className="max-h-64 overflow-y-auto rounded-md border bg-muted/20 p-3 text-xs whitespace-pre-wrap text-muted-foreground">
              {body.transcript}
            </div>
          )}
        </div>
      );
    }
    return (
      <div
        ref={rootRef}
        className="flex min-h-[72px] items-center justify-center px-3 py-1 text-xs text-muted-foreground"
        data-acp-cell={sessionId}
      >
        <Search className="mr-2 size-3 animate-pulse" />
        {acp.error ?? t("session.loading")}
      </div>
    );
  }

  return (
    <div
      ref={rootRef}
      className={fullscreen ? "flex h-full min-h-0 flex-1 min-w-0 flex-col" : "flex min-h-full min-w-0 flex-col"}
      data-acp-cell={sessionId}
    >
      <AcpSessionBody
        detail={detail}
        autoHeight={!fullscreen}
        showComposer={editing}
        contentClassName={fullscreen ? "space-y-3 py-3 px-2" : "space-y-3 py-3 px-0"}
        composerClassName={
          fullscreen
            ? "shrink-0 pt-2"
            : "sticky bottom-0 z-10 -mx-3.5 mt-auto -mb-3 shrink-0 bg-card/95 px-3.5 pt-2 pb-3 backdrop-blur-sm"
        }
        emptyMessage={editing ? undefined : "暂无对话记录，双击进入编辑模式发送消息"}
        headerActions={
          <>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              title="在独立标签页打开"
              aria-label="在独立标签页打开"
              onClick={() => openAcpSessionTab(detail.id, detail.title)}
            >
              <ExternalLink className="size-3" />
            </Button>
            {editing && (
              <>
                <Button
                  type="button"
                  size="xs"
                  variant={picking ? "secondary" : "ghost"}
                  onClick={() => setPicking((open) => !open)}
                >
                  <ArrowLeftRight className="size-3" />
                  切换会话
                </Button>
                <Button type="button" size="xs" variant="ghost" onClick={onCancelEdit}>
                  完成
                </Button>
              </>
            )}
          </>
        }
      />
    </div>
  );
}

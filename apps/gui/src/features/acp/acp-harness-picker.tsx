import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Search } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { leafName } from "@/features/agent";
import { createAcpSession } from "./acp-api";
import { AcpAgentIcon } from "./acp-agent-icon";
import { cacheAcpSessionDetail, openAcpSessionTab } from "./acp-store";
import type { AcpWorkspace, HarnessConfig, SessionDetail } from "./acp-types";

/** Above this many harnesses the picker gets a filter box. */
const FILTER_THRESHOLD = 8;

/** Where a one-click session with this harness runs: the workspace, else the harness default. */
export function quickLaunchDir(harness: HarnessConfig, workspace?: AcpWorkspace): string {
  return (workspace?.root_path || harness.default_cwd || "").trim();
}

/**
 * Start a session with the harness's saved settings as they are; the only
 * variable is where it runs. Used by every "pick a harness, go" entry point.
 */
export async function launchHarnessSession(
  harness: HarnessConfig,
  workspace?: AcpWorkspace,
): Promise<SessionDetail> {
  try {
    const detail = await createAcpSession({
      harness_id: harness.id,
      workspace_id: workspace?.id,
      permission_mode: harness.permission_mode,
      attach_mcp: harness.attach_mcp,
      mcp_access: harness.mcp_access ?? "read_only",
      auto_start: true,
    });
    cacheAcpSessionDetail(detail);
    openAcpSessionTab(detail.id, detail.title);
    return detail;
  } catch (cause) {
    toast.error(cause instanceof Error ? cause.message : String(cause));
    throw cause;
  }
}

/**
 * Orca-style launch picker: "+" unfolds the configured harnesses, and clicking
 * one starts a session right away in `workspace` (or the harness's default
 * folder) with that harness's saved options. The full form stays one item away.
 */
export function AcpHarnessPicker(props: {
  harnesses: HarnessConfig[];
  workspace?: AcpWorkspace;
  /** Id of the harness whose session is being created, to hold its row still. */
  creatingHarnessId?: string | null;
  onCreatingChange?: (harnessId: string | null) => void;
  onLaunched?: () => void;
  onCustom: () => void;
  className?: string;
  iconClassName?: string;
  label: string;
}) {
  const { t } = useTranslation("acp");
  const [query, setQuery] = useState("");
  const enabled = props.harnesses.filter((h) => h.enabled);
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return enabled;
    return enabled.filter(
      (h) => h.name.toLowerCase().includes(needle) || h.command.toLowerCase().includes(needle),
    );
  }, [enabled, query]);

  return (
    <DropdownMenu onOpenChange={(open) => { if (!open) setQuery(""); }}>
      <DropdownMenuTrigger
        render={
          <Button
            size="icon-xs"
            variant="ghost"
            aria-label={props.label}
            title={props.label}
            className={props.className}
          />
        }
      >
        <Plus className={props.iconClassName ?? "size-3"} />
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="w-64 p-0"
        data-acp-harness-picker={props.workspace?.id ?? ""}
      >
        <DropdownMenuGroup>
          <DropdownMenuLabel className="px-2 py-1.5">
            {props.workspace
              ? t("picker.inWorkspace", { name: props.workspace.name })
              : t("picker.pickHarness")}
          </DropdownMenuLabel>
        </DropdownMenuGroup>
        {enabled.length > FILTER_THRESHOLD && (
          <div className="relative px-1.5 pb-1">
            <Search
              aria-hidden
              className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground"
            />
            <Input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(event) => event.stopPropagation()}
              placeholder={t("newSessionDialog.searchHarnesses")}
              aria-label={t("newSessionDialog.searchHarnesses")}
              className="h-7 pl-7 text-xs"
              autoFocus
            />
          </div>
        )}
        {visible.length === 0 ? (
          <p className="px-2 py-1.5 text-xs text-muted-foreground">
            {enabled.length === 0 ? t("newSessionDialog.noEnabledHarness") : t("newSessionDialog.noHarnessMatch")}
          </p>
        ) : (
          visible.map((harness) => {
            const dir = quickLaunchDir(harness, props.workspace);
            return (
              <DropdownMenuItem
                key={harness.id}
                data-acp-pick-harness={harness.id}
                disabled={props.creatingHarnessId === harness.id}
                onClick={() => {
                  props.onCreatingChange?.(harness.id);
                  launchHarnessSession(harness, props.workspace)
                    .then(() => props.onLaunched?.())
                    .finally(() => props.onCreatingChange?.(null));
                }}
                className="py-1.5"
              >
                {props.creatingHarnessId === harness.id ? (
                  <span className="size-3.5 animate-spin rounded-full border border-current border-t-transparent" />
                ) : (
                  <AcpAgentIcon
                    preset={harness.preset}
                    name={harness.name}
                    variant="inline"
                    size={14}
                    custom={!harness.preset}
                  />
                )}
                <span className="min-w-0 flex-1 truncate">{harness.name}</span>
                {dir && (
                  <span className="max-w-24 truncate font-mono text-[10px] text-muted-foreground" title={dir}>
                    {leafName(dir) || dir}
                  </span>
                )}
              </DropdownMenuItem>
            );
          })
        )}
        <DropdownMenuSeparator className="my-1" />
        {enabled.length > 0 && (
          <DropdownMenuItem onClick={props.onCustom} className="text-muted-foreground">
            {t("picker.custom")}
          </DropdownMenuItem>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// "+12 -3" change stats, ported from Orca's `DiffLineCounts` component.
// The spoken form keeps screen readers from reading the signs as words.
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";

export function AcpGitDiffLineCounts(props: {
  added?: number;
  removed?: number;
  size?: "xs" | "sm";
}) {
  const { t } = useTranslation("acp");
  const added = props.added != null && props.added > 0 ? props.added : 0;
  const removed = props.removed != null && props.removed > 0 ? props.removed : 0;
  if (added === 0 && removed === 0) return null;
  const spoken =
    added > 0 && removed > 0
      ? t("workspace.linesAddedDeleted", { added, removed })
      : added > 0
        ? t("workspace.linesAdded", { count: added })
        : t("workspace.linesDeleted", { count: removed });
  return (
    <span className={cn("shrink-0 tabular-nums", props.size === "sm" ? "text-xs" : "text-[10px]")}>
      <span aria-hidden="true">
        {added > 0 && <span style={{ color: "var(--git-decoration-added)" }}>+{added}</span>}
        {added > 0 && removed > 0 && <span> </span>}
        {removed > 0 && <span style={{ color: "var(--git-decoration-deleted)" }}>-{removed}</span>}
      </span>
      <span className="sr-only">{spoken}</span>
    </span>
  );
}

// Collapsible change-group header, ported from Orca's `SectionHeader`.
import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function AcpGitSectionHeader(props: {
  label: string;
  count: number;
  countTitle?: string;
  collapsed: boolean;
  onToggle: () => void;
  actions?: ReactNode;
}) {
  return (
    <div className="pt-3 pr-3 pb-1 pl-1">
      <div className="group/section flex items-center gap-x-1 rounded-md pr-1 hover:bg-accent hover:text-accent-foreground">
        <Button
          type="button"
          variant="ghost"
          size="xs"
          className="h-auto min-h-6 min-w-0 flex-1 justify-start text-left"
          aria-expanded={!props.collapsed}
          onClick={props.onToggle}
        >
          <span className="min-w-0 flex-1 text-xs font-semibold tracking-wider text-foreground/70 uppercase group-hover/section:text-accent-foreground">
            <span className="flex min-w-0 items-center gap-1">
              <span className="min-w-0 truncate" title={props.label}>
                {props.label}
              </span>
              <span className="shrink-0 text-[11px] font-medium tabular-nums" title={props.countTitle}>
                {props.count}
              </span>
              <ChevronDown
                aria-hidden
                className={cn(
                  "size-3.5 shrink-0 transition-transform",
                  props.collapsed && "-rotate-90",
                )}
              />
            </span>
          </span>
        </Button>
        {props.actions ? (
          <div className="ml-auto flex shrink-0 items-center justify-end">{props.actions}</div>
        ) : null}
      </div>
    </div>
  );
}

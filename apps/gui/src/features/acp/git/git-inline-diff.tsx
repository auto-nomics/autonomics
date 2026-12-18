// Inline diff body for one changed file, ported from Orca's
// `TaskFolderInlineDiff` (and its `diffLineClass`): per-line add/remove fills
// from the shared --diff-* variables, muted hunk headers, loading and retry
// states, and no-text fallback for untracked or binary files.
import { LoaderCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

export function diffLineClass(line: string): string {
  if (line.startsWith("@@") || line.startsWith("=== ")) {
    return "bg-muted/60 text-muted-foreground";
  }
  if (line.startsWith("+")) {
    return "bg-[var(--diff-added-background)] text-[var(--diff-added)]";
  }
  if (line.startsWith("-")) {
    return "bg-[var(--diff-removed-background)] text-[var(--diff-removed)]";
  }
  return "text-muted-foreground";
}

export function AcpGitInlineDiff(props: {
  loading: boolean;
  text: string | null;
  error: string | null;
  onRetry: () => void;
}) {
  const { t } = useTranslation("acp");
  const lines = props.text ? props.text.split("\n") : [];
  return (
    <div
      data-testid="acp-git-inline-diff"
      aria-busy={props.loading}
      className="my-1 mr-3 ml-7 max-h-72 overflow-auto rounded-md border border-border/70 bg-background font-mono text-[10px] leading-4"
    >
      {props.error !== null ? (
        <div className="space-y-1 px-2.5 py-2 font-sans text-xs text-muted-foreground">
          <p className="break-words">{props.error}</p>
          <Button variant="outline" size="xs" onClick={props.onRetry}>
            {t("workspace.retryDiff")}
          </Button>
        </div>
      ) : props.loading ? (
        <div className="flex items-center gap-1.5 px-2.5 py-2 font-sans text-xs text-muted-foreground">
          <LoaderCircle className="size-3 motion-safe:animate-spin" />
          {t("workspace.loadingDiff")}
        </div>
      ) : !props.text ? (
        <div className="px-2.5 py-2 font-sans text-xs text-muted-foreground">
          {t("workspace.noDiff")}
        </div>
      ) : (
        <pre className="m-0 font-mono text-[10px] leading-4 break-all whitespace-pre-wrap">
          {lines.map((line, index) => (
            <div key={index} className={cn("px-2.5", diffLineClass(line))}>
              {line || " "}
            </div>
          ))}
        </pre>
      )}
    </div>
  );
}

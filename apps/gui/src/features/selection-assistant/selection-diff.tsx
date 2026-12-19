import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { changedSpan, selectionDiff } from "./selection-result";

export function SelectionDiff({ original, replacement }: { original: string; replacement: string }) {
  const { t } = useTranslation("context");
  const rows = useMemo(() => replacement.length ? selectionDiff(original, replacement)
    : original.split("\n").map(text => ({ kind: "remove" as const, text })), [original, replacement]);
  return <div role="region" aria-label={t("assistant.diff")} tabIndex={0}
    className="max-h-48 overflow-auto rounded-md border font-mono text-xs">
    {rows.map(({ text, kind }, index) => {
      const paired = kind === "add" ? rows[index - 1] : kind === "remove" ? rows[index + 1] : undefined;
      const [before, difference, after] = paired && paired.kind !== kind && paired.kind !== "same"
        ? changedSpan(text, paired.text) : [text, "", ""];
      return <div key={index} className={cn("flex min-w-full whitespace-pre-wrap break-all px-2 py-0.5",
        kind === "add" && "bg-[var(--diff-added-background)] text-[var(--diff-added)]",
        kind === "remove" && "bg-[var(--diff-removed-background)] text-[var(--diff-removed)]")}>
        <span className="mr-2 w-3 shrink-0 opacity-80" aria-hidden>
          {kind === "add" ? "+" : kind === "remove" ? "−" : " "}
        </span>
        {kind !== "same" && <span className="sr-only">{t(kind === "add" ? "assistant.added" : "assistant.removed")} </span>}
        <span>{before}{difference && <mark className="rounded-sm bg-current/15 text-inherit">{difference}</mark>}{after || (!text && "\u00a0")}</span>
      </div>;
    })}
  </div>;
}


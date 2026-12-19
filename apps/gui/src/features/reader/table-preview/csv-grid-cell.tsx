// Read-only rendering path adapted from Orca v1.4.297 CsvGridCell. See ORCA-LICENSE.
import type { ReactNode } from "react";

export function CsvGridCell({ value, column, header = false, label, sort, children }: {
  value: string;
  column: number;
  header?: boolean;
  label?: ReactNode;
  sort?: "ascending" | "descending";
  children?: ReactNode;
}) {
  return (
    <div
      role={header ? "columnheader" : "cell"}
      aria-colindex={column + 2}
      data-context-column={column + 1}
      aria-sort={sort}
      className={header
        ? "relative flex min-w-0 items-center border-b border-r border-border/60 font-medium text-foreground"
        : "flex min-w-0 items-center overflow-hidden border-b border-r border-border/40 text-foreground"}
      title={value}
    >
      <div className="flex min-w-0 flex-1 items-center px-2">
        {label ?? <span className="truncate">{value}</span>}
      </div>
      {children}
    </div>
  );
}

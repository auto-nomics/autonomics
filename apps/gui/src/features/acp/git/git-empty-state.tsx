// Orca-style empty state: a medium heading with a one-line explanation.
export function AcpGitEmptyState(props: { heading: string; supportingText: string }) {
  return (
    <div className="px-4 py-6">
      <div className="text-sm font-medium text-foreground [overflow-wrap:anywhere]">
        {props.heading}
      </div>
      <div className="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]">
        {props.supportingText}
      </div>
    </div>
  );
}

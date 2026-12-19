// Git change status decorations, ported from Orca's source control panel
// (`shared/git/status/git-status-labels.ts` and
// `lib/source-control/paths/git-path-decoration.ts`).

export const GIT_STATUS_LABELS: Record<string, string> = {
  modified: "M",
  added: "A",
  deleted: "D",
  renamed: "R",
  untracked: "U",
  copied: "C",
  conflicted: "!",
};

export const GIT_STATUS_COLORS: Record<string, string> = {
  modified: "var(--git-decoration-modified)",
  added: "var(--git-decoration-added)",
  deleted: "var(--git-decoration-deleted)",
  renamed: "var(--git-decoration-renamed)",
  untracked: "var(--git-decoration-untracked)",
  copied: "var(--git-decoration-copied)",
  conflicted: "var(--destructive)",
};

export function gitStatusLabel(status: string): string {
  return GIT_STATUS_LABELS[status] ?? (status.charAt(0).toUpperCase() || "M");
}

export function gitStatusColor(status: string): string {
  return GIT_STATUS_COLORS[status] ?? "var(--git-decoration-modified)";
}

/** Split a repo path into the file name and its parent directory hint. */
export function splitGitPath(path: string): { fileName: string; dir: string } {
  const slash = path.lastIndexOf("/");
  if (slash === -1) return { fileName: path, dir: "" };
  return { fileName: path.slice(slash + 1), dir: path.slice(0, slash) };
}

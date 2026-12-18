// Calls of the Git tab, one per gateway route under
// `/acp/workspaces/{id}/git`. The shapes mirror `acp::workspace::git_ops`.
import { gatewayRequest } from "@/gateway";

export type AcpGitChangedFile = {
  path: string;
  /** The side that changed last: `added`, `modified`, `deleted`, `renamed`,
   * `untracked` or `conflicted`. */
  status: string;
  /** Lines added and removed between `HEAD` and the working tree. */
  additions: number | null;
  deletions: number | null;
  /** What the index holds relative to `HEAD`; absent when nothing. */
  staged_status?: string | null;
  /** What the working tree holds relative to the index; absent when nothing. */
  unstaged_status?: string | null;
  staged_additions?: number | null;
  staged_deletions?: number | null;
  /** The path a renamed or copied file had before. */
  original_path?: string | null;
};

export type AcpGitStatus = {
  branch: string | null;
  head_short: string;
  dirty_count: number;
  files: AcpGitChangedFile[];
  /** A merge, rebase or cherry-pick that was started and not finished. */
  progress?: "merge" | "rebase" | "cherry-pick" | null;
  /** The upstream branch as `remote/branch`, when `HEAD` has one. */
  upstream?: string | null;
};

export type AcpGitBranch = {
  name: string;
  remote?: string | null;
  upstream?: string | null;
  current: boolean;
  /** Checked out in another worktree of the repository. */
  in_worktree: boolean;
  commit: string;
  timestamp: number;
  subject: string;
};

export type AcpGitTag = { name: string; commit: string; timestamp: number; subject: string };

export type AcpGitRemote = { name: string; fetch_url: string; push_url: string };

export type AcpGitRefs = {
  current: string | null;
  upstream: string | null;
  branches: AcpGitBranch[];
  tags: AcpGitTag[];
  remotes: AcpGitRemote[];
};

export type AcpGitStashEntry = { index: number; commit: string; message: string; timestamp: number };

export type AcpGitCommitFile = {
  path: string;
  status: string;
  additions: number | null;
  deletions: number | null;
  original_path: string | null;
};

export type AcpGitCommitDetail = {
  id: string;
  parents: string[];
  subject: string;
  body: string;
  author_name: string;
  author_email: string;
  timestamp: number;
  files: AcpGitCommitFile[];
};

export type AcpGitDiffSide = "staged" | "unstaged" | "all";

export type AcpGitCommitInput = {
  message: string;
  amend?: boolean;
  all?: boolean;
  signoff?: boolean;
  no_verify?: boolean;
  /** What to do once the commit exists. */
  after?: "none" | "push" | "sync" | "pull_rebase_push";
};

export type AcpGitPushInput = {
  remote?: string | null;
  branch?: string | null;
  force?: boolean;
  set_upstream?: boolean;
  tags?: "none" | "follow" | "all";
};

export type AcpGitPullInput = { remote?: string; branch?: string; rebase?: boolean };

export type AcpGitFetchInput = { remote?: string; prune?: boolean; all?: boolean };

export type AcpGitCreateBranchInput = { name: string; from?: string | null; checkout?: boolean };

export type AcpGitCreateTagInput = { name: string; from?: string | null; message?: string | null; checkout?: boolean };

export type AcpGitDeleteRefInput = { name: string; remote?: string | null; force?: boolean };

export type AcpGitStashInput = { include_untracked?: boolean; staged?: boolean; message?: string | null };

export type AcpGitChangeAction = "stage" | "unstage" | "discard";

const base = (id: string) => `/acp/workspaces/${encodeURIComponent(id)}/git`;
const query = (params: Record<string, string | number | boolean | undefined>) => {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== "") search.set(key, String(value));
  }
  const text = search.toString();
  return text ? `?${text}` : "";
};
const optional = <T,>(input: T | undefined) => (input === undefined ? undefined : input);

export function fetchAcpGitStatus(id: string): Promise<AcpGitStatus | null> {
  return gatewayRequest("GET", `${base(id)}/diff`);
}

export function fetchAcpGitFileDiff(
  id: string,
  path: string,
  side: AcpGitDiffSide,
): Promise<AcpGitStatus & { diff?: string | null } | null> {
  return gatewayRequest("GET", `${base(id)}/diff${query({ path, side })}`);
}

export function fetchAcpGitRefs(id: string): Promise<AcpGitRefs> {
  return gatewayRequest("GET", `${base(id)}/refs`);
}

export function fetchAcpGitStash(id: string): Promise<AcpGitStashEntry[]> {
  return gatewayRequest("GET", `${base(id)}/stash`);
}

export function fetchAcpGitCommit(id: string, reference: string): Promise<AcpGitCommitDetail> {
  return gatewayRequest("GET", `${base(id)}/commit${query({ reference })}`);
}

export function fetchAcpGitCommitDiff(
  id: string,
  reference: string,
  path: string,
): Promise<string | null> {
  return gatewayRequest("GET", `${base(id)}/commit/diff${query({ reference, path })}`);
}

/** Stage, unstage or discard paths; an empty list means every path. */
export function changeAcpGitFiles(
  id: string,
  action: AcpGitChangeAction,
  paths: string[],
): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/changes/${action}`, { paths });
}

export function ignoreAcpGitFiles(id: string, paths: string[]): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/ignore`, { paths });
}

export function commitAcpGit(id: string, input: AcpGitCommitInput): Promise<{ hash: string }> {
  return gatewayRequest("POST", `${base(id)}/commit`, input);
}

export function undoAcpGitCommit(id: string): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/undo-commit`);
}

export function pushAcpGit(id: string, input: AcpGitPushInput = {}): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/push`, optional(input));
}

export function publishAcpGit(id: string, remote?: string): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/publish`, remote ? { remote } : {});
}

export function pullAcpGit(id: string, input: AcpGitPullInput = {}): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/pull`, optional(input));
}

export function fetchAcpGit(id: string, input: AcpGitFetchInput = {}): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/fetch`, optional(input));
}

export function syncAcpGit(id: string, rebase = false): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/sync`, { rebase });
}

export function checkoutAcpGit(id: string, reference: string, detached = false): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/checkout`, { reference, detached });
}

export function createAcpGitBranch(id: string, input: AcpGitCreateBranchInput): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/branches`, input);
}

export function renameAcpGitBranch(id: string, name: string, newName: string): Promise<void> {
  return gatewayRequest("PATCH", `${base(id)}/branches`, {
    name,
    new_name: newName,
  });
}

export function deleteAcpGitBranch(id: string, input: AcpGitDeleteRefInput): Promise<void> {
  return gatewayRequest("DELETE", `${base(id)}/branches`, input);
}

export function createAcpGitTag(id: string, input: AcpGitCreateTagInput): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/tags`, input);
}

export function deleteAcpGitTag(id: string, input: AcpGitDeleteRefInput): Promise<void> {
  return gatewayRequest("DELETE", `${base(id)}/tags`, input);
}

export async function mergeAcpGit(id: string, reference: string): Promise<string> {
  const result = await gatewayRequest("POST", `${base(id)}/merge`, { reference });
  return result?.output ?? "";
}

export async function rebaseAcpGit(id: string, reference: string): Promise<string> {
  const result = await gatewayRequest("POST", `${base(id)}/rebase`, { reference });
  return result?.output ?? "";
}

export async function cherryPickAcpGit(id: string, reference: string): Promise<string> {
  const result = await gatewayRequest("POST", `${base(id)}/cherry-pick`, { reference });
  return result?.output ?? "";
}

export function continueAbortAcpGit(
  id: string,
  action: "continue" | "abort" | "skip",
): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/progress`, { action });
}

export function stashAcpGit(id: string, input: AcpGitStashInput = {}): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/stash`, optional(input));
}

export function applyAcpGitStash(id: string, index?: number, drop = false): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/stash/apply`, { index, drop });
}

export function dropAcpGitStash(id: string, index?: number): Promise<void> {
  return gatewayRequest("DELETE", `${base(id)}/stash${query({ index })}`);
}

export function initAcpGit(id: string, branch?: string): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/init`, { branch });
}

export function addAcpGitRemote(id: string, name: string, url: string): Promise<void> {
  return gatewayRequest("POST", `${base(id)}/remotes`, { name, url });
}

export function removeAcpGitRemote(id: string, name: string): Promise<void> {
  return gatewayRequest("DELETE", `${base(id)}/remotes/${encodeURIComponent(name)}`);
}

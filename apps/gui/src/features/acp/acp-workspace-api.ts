// REST client for ACP workspaces (`/api/v1/acp/workspaces*`): the directories
// harness sessions run in, their mounts, and the file panel inside one.
import { gatewayBinaryRequest, gatewayRequest } from "@/gateway";
import type { AcpWorkspace, AcpWorkspaceMount } from "./acp-types";

export type AcpWorkspaceView = AcpWorkspace & { session_count: number };

export type AcpCreateWorkspaceInput = {
  name: string;
  kind?: "managed" | "local";
  root_path?: string;
  mounts?: AcpWorkspaceMount[];
  default_harness_id?: string | null;
  permission_mode?: string;
  mcp_access?: string;
  standing_instructions?: string | null;
  tags?: string[];
  wiki_entry_id?: string | null;
  target_location_id?: string | null;
  remote_root_path?: string | null;
};

/** A field left out keeps its value; a field set to `null` clears it. */
export type AcpUpdateWorkspaceInput = {
  name?: string;
  mounts?: AcpWorkspaceMount[];
  default_harness_id?: string | null;
  permission_mode?: string;
  mcp_access?: string;
  standing_instructions?: string | null;
  wiki_entry_id?: string | null;
  target_location_id?: string | null;
  remote_root_path?: string | null;
  tags?: string[];
  pinned?: boolean;
  archived?: boolean;
};

export type AcpWorkspaceFile = {
  path: string;
  is_dir: boolean;
  len: number;
  /** How many entries a folder holds; absent for a file. */
  children?: number | null;
  modified_at: number | null;
  /** A protected path is listed but cannot be changed from the panel. */
  writable: boolean;
};

export type AcpProducedOutput = {
  rel_path: string;
  host_path: string;
  size: number;
  sha256: string | null;
  modified_at: number | null;
};

export type AcpWorkspaceOutput = {
  workspace_id: string;
  entries: AcpProducedOutput[];
  truncated: boolean;
};

export type AcpGitInfo = {
  repo_root: string;
  branch: string | null;
  head_short: string;
  dirty_count: number;
  ahead: number | null;
  behind: number | null;
  is_worktree: boolean;
};

export type AcpGitChangedFile = {
  path: string;
  status: "added" | "modified" | "deleted" | "renamed" | "untracked" | string;
  additions: number | null;
  deletions: number | null;
};

export type AcpGitDiff = {
  branch: string | null;
  head_short: string;
  dirty_count: number;
  files: AcpGitChangedFile[];
  diff?: string;
};

export type AcpGitHistoryRef = {
  id: string;
  name: string;
  revision: string;
  category: "branches" | "remote branches" | "tags" | string;
};

export type AcpGitCommitStats = {
  files: number;
  insertions: number;
  deletions: number;
};

export type AcpGitHistoryCommit = {
  id: string;
  short_id: string;
  parent_ids: string[];
  subject: string;
  author: string;
  author_email: string;
  /** Author time in milliseconds since the Unix epoch. */
  timestamp: number;
  stats: AcpGitCommitStats;
  references: AcpGitHistoryRef[];
};

export type AcpGitHistory = {
  branch: string | null;
  head_short: string;
  current_ref: AcpGitHistoryRef | null;
  remote_ref: AcpGitHistoryRef | null;
  commits: AcpGitHistoryCommit[];
  has_more: boolean;
};

const base = "/acp/workspaces";
const idPart = (id: string) => encodeURIComponent(id);
const fileQuery = (path: string) => `path=${encodeURIComponent(path)}`;

export function fetchAcpWorkspaces(includeArchived = false): Promise<AcpWorkspaceView[]> {
  return gatewayRequest("GET", `${base}${includeArchived ? "?include_archived=true" : ""}`);
}
export function createAcpWorkspace(input: AcpCreateWorkspaceInput): Promise<AcpWorkspace> {
  return gatewayRequest("POST", base, input);
}
export function updateAcpWorkspace(id: string, input: AcpUpdateWorkspaceInput): Promise<AcpWorkspace> {
  return gatewayRequest("PATCH", `${base}/${idPart(id)}`, input);
}
export function deleteAcpWorkspace(
  id: string,
  options: { delete_files?: boolean; force?: boolean; delete_branch?: boolean } = {},
): Promise<void> {
  const params = new URLSearchParams();
  if (options.delete_files) params.set("delete_files", "true");
  if (options.force) params.set("force", "true");
  if (options.delete_branch) params.set("delete_branch", "true");
  const query = params.toString();
  return gatewayRequest("DELETE", `${base}/${idPart(id)}${query ? `?${query}` : ""}`);
}
export function createAcpWorktree(
  id: string,
  input: { branch: string; base_branch?: string; reuse_branch?: boolean; name?: string },
): Promise<AcpWorkspace> {
  return gatewayRequest("POST", `${base}/${idPart(id)}/worktrees`, input);
}
export function cleanAcpWorkspace(id: string): Promise<void> {
  return gatewayRequest("POST", `${base}/${idPart(id)}/clean`);
}
export function fetchAcpWorkspaceOutputs(id: string): Promise<AcpWorkspaceOutput> {
  return gatewayRequest("GET", `${base}/${idPart(id)}/outputs`);
}
export function fetchAcpWorkspaceGit(id: string): Promise<AcpGitInfo | null> {
  return gatewayRequest("GET", `${base}/${idPart(id)}/git`);
}
export function fetchAcpWorkspaceDiff(id: string, path?: string): Promise<AcpGitDiff | null> {
  return gatewayRequest("GET", `${base}/${idPart(id)}/git/diff${path ? `?${fileQuery(path)}` : ""}`);
}
export function fetchAcpWorkspaceGitHistory(
  id: string,
  limit = 50,
): Promise<AcpGitHistory | null> {
  return gatewayRequest("GET", `${base}/${idPart(id)}/git/history?limit=${limit}`);
}

export function fetchAcpWorkspaceFiles(id: string, dir = ""): Promise<AcpWorkspaceFile[]> {
  return gatewayRequest("GET", `${base}/${idPart(id)}/files${dir ? `?${fileQuery(dir)}` : ""}`);
}
export async function searchAcpWorkspaceFiles(id: string, query: string, signal: AbortSignal): Promise<string[]> {
  const params = new URLSearchParams({ search: query });
  const entries: AcpWorkspaceFile[] = await gatewayRequest(
    "GET", `${base}/${idPart(id)}/files?${params}`, undefined, { signal },
  );
  return entries.map((entry) => entry.path);
}

export function uploadAcpWorkspaceFile(
  id: string, path: string, file: Blob, overwrite = false,
): Promise<AcpWorkspaceFile> {
  const query = `?${fileQuery(path)}&overwrite=${overwrite}`;
  return gatewayBinaryRequest("POST", `${base}/${idPart(id)}/files/upload${query}`, file)
    .then((response) => response.json());
}
export function renameAcpWorkspaceFile(
  id: string, from: string, to: string, overwrite = false,
): Promise<void> {
  return gatewayRequest("POST", `${base}/${idPart(id)}/files/rename`, { from, to, overwrite });
}
export function deleteAcpWorkspaceFile(id: string, path: string, recursive = false): Promise<void> {
  return gatewayRequest(
    "DELETE",
    `${base}/${idPart(id)}/files?${fileQuery(path)}&recursive=${recursive}`,
  );
}
export function createAcpWorkspaceDir(id: string, path: string): Promise<void> {
  return gatewayRequest("POST", `${base}/${idPart(id)}/dirs`, { path });
}

export async function saveAcpWorkspaceText(id: string, path: string, original: string, text: string): Promise<void> {
  const body = new Blob([JSON.stringify({ original, text })], { type: "application/json" });
  await gatewayBinaryRequest("PUT", `${base}/${idPart(id)}/file?${fileQuery(path)}`, body);
}

/** A file's bytes, for preview and download. The caller bounds what it reads. */
export async function fetchAcpWorkspaceFileBytes(
  id: string, path: string, maxBytes: number, signal?: AbortSignal,
): Promise<{ bytes: Uint8Array<ArrayBuffer>; contentType: string; tooLarge: boolean }> {
  const response = await gatewayBinaryRequest("GET", `${base}/${idPart(id)}/file?${fileQuery(path)}`, undefined, signal);
  const declared = response.headers.get("content-length");
  const contentType = response.headers.get("content-type") ?? "application/octet-stream";
  // The length is known before any byte is read, so a large file is never buffered.
  if (declared && Number(declared) > maxBytes) {
    await response.body?.cancel();
    return { bytes: new Uint8Array(new ArrayBuffer(0)), contentType, tooLarge: true };
  }
  if (response.body && Number.isFinite(maxBytes)) {
    const reader = response.body.getReader();
    const chunks: Uint8Array<ArrayBuffer>[] = [];
    let size = 0;
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      size += value.length;
      if (size > maxBytes) {
        await reader.cancel();
        return { bytes: new Uint8Array(0), contentType, tooLarge: true };
      }
      chunks.push(value);
    }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) {
      bytes.set(chunk, offset);
      offset += chunk.length;
    }
    return { bytes, contentType, tooLarge: false };
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  return { bytes, contentType, tooLarge: bytes.byteLength > maxBytes };
}

/** The largest preview the panel reads into memory. */
export const ACP_PREVIEW_TEXT_LIMIT = 1024 * 1024;
export async function downloadAcpWorkspaceFile(workspaceId: string, path: string): Promise<void> {
  const { bytes, contentType } = await fetchAcpWorkspaceFileBytes(workspaceId, path, Number.POSITIVE_INFINITY);
  const url = URL.createObjectURL(new Blob([bytes], { type: contentType }));
  const link = document.createElement("a");
  link.href = url;
  link.download = path.split("/").pop() ?? path;
  link.click();
  URL.revokeObjectURL(url);
}

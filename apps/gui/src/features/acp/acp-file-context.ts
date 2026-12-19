import type { ContextLocation } from "@/features/context";
import { getAcpWorkspaceState } from "./acp-workspace-store";

export function acpFileLocation(workspaceId: string, path: string): ContextLocation {
  const workspace = getAcpWorkspaceState().workspaces?.find(item => item.id === workspaceId);
  const join = (root?: string | null) => root ? `${root.replace(/\/$/, "")}/${path}` : undefined;
  return {
    uri: `acp:${workspaceId}/${path}`,
    workspaceId,
    path,
    workspacePath: join(workspace?.root_path),
    remotePath: join(workspace?.remote_root_path),
    targetLocationId: workspace?.target_location_id,
  };
}

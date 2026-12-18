// REST client for browsing host filesystem entries via the gateway. Shared by
// ACP workspace/folder pickers and Data Lake path pickers.
import { gatewayRequest } from "@/gateway";

export type HostDirectoryEntry = {
  path: string;
  name: string;
  /** `undefined` for older responses that only listed folders. */
  is_dir?: boolean;
  readable: boolean;
};

/** One host directory as a picker lists it. */
export type HostDirectory = {
  path: string;
  parent: string | null;
  entries: HostDirectoryEntry[];
  home: string;
  truncated: boolean;
};

/**
 * List a host directory; the home directory when `path` is left out.
 * `files` also includes non-folder entries.
 */
export function fetchHostDirectory(
  path?: string,
  hidden = false,
  files = false,
): Promise<HostDirectory> {
  const params = new URLSearchParams();
  if (path) params.set("path", path);
  if (hidden) params.set("hidden", "true");
  if (files) params.set("files", "true");
  const query = params.toString();
  return gatewayRequest("GET", `/acp/host-directories${query ? `?${query}` : ""}`);
}

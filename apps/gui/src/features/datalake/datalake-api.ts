// REST client for the cross-machine data lake (`/api/v1/datalake/*`).
import { gatewayRequest } from "@/gateway";

export type DatalakeLocation = {
  id: string;
  name: string;
  kind: "local" | "ssh_server" | "hpc_cluster";
  ssh_host?: string | null;
  network_zone?: string | null;
  scheduler?: string | null;
  default_scratch_root?: string | null;
  notes: string;
  last_reachable_at?: number | null;
  created_at: number;
  updated_at: number;
};

export type DatalakeWarehouse = {
  id: string;
  location_id: string;
  name: string;
  slug: string;
  storage_mode: "managed" | "linked";
  root_path: string;
  retention_secs: number;
};

export type DatalakeNamespace = {
  id: string;
  warehouse_id: string;
  full_name: string;
  description: string;
};

export type DatalakeAssetSummary = {
  id: string;
  warehouse_id: string;
  namespace_id: string;
  namespace: string;
  slug: string;
  title: string;
  kind: string;
  format: string;
  description: string;
  tags: string[];
  bib_citekeys: string[];
  wiki_entry_ids: string[];
  latest_version: number;
  deleted_at: number | null;
  logical_uri: string;
  created_at: number;
  updated_at: number;
  locations: string[];
  network_zones: string[];
  score: number;
};

export type DatalakeVersion = {
  id: string;
  asset_id: string;
  version: number;
  entry_kind: string;
  file_count: number;
  total_bytes: number;
  sha256?: string | null;
  profile: Record<string, unknown>;
  provenance: Record<string, unknown>;
  notes?: string | null;
  created_at: number;
};

export type DatalakeReplica = {
  id: string;
  version_id: string;
  location_id: string;
  path: string;
  storage_mode: "managed" | "linked";
  status: "available" | "syncing" | "stale" | "missing";
  is_primary: boolean;
  verified_at?: number | null;
  created_at: number;
  location_name?: string;
  location_kind?: string;
  ssh_host?: string | null;
  network_zone?: string | null;
  scheduler?: string | null;
  reachable?: boolean;
};

export type DatalakeTag = {
  asset_id: string;
  tag_name: string;
  version_id: string;
  updated_at: number;
};

export type DatalakeAssetDetail = {
  asset: DatalakeAssetSummary;
  namespace: DatalakeNamespace;
  warehouse: DatalakeWarehouse;
  logical_uri: string;
  versions: DatalakeVersion[];
  tags: DatalakeTag[];
  replicas: DatalakeReplica[];
  lineage_parents: string[];
  lineage_children: string[];
  wiki_entries?: Array<{ id: string; title: string | null }>;
};

export type DatalakeSearchParams = {
  query?: string;
  location_id?: string;
  network_zone?: string;
  namespace?: string;
  kind?: string;
  format?: string;
  tag?: string;
  wiki_entry_id?: string;
  include_deleted?: boolean;
  limit?: number;
};

export type DatalakeRegisterRequest = {
  warehouse_id?: string;
  warehouse?: string;
  namespace?: string;
  namespace_description?: string;
  slug?: string;
  title?: string;
  kind?: string;
  format?: string;
  description?: string;
  tags?: string[];
  bib_citekeys?: string[];
  wiki_entry_ids?: string[];
  asset_ref?: string;
  location_id?: string;
  path: string;
  storage_mode?: "managed" | "linked";
  notes?: string;
  provenance?: unknown;
  parent_version_ids?: string[];
  parent_refs?: string[];
};

export type DatalakeRegisterResult = {
  asset: DatalakeAssetSummary;
  version: DatalakeVersion;
  replica: DatalakeReplica;
  namespace: DatalakeNamespace;
  warehouse: DatalakeWarehouse;
  logical_uri: string;
  created_asset: boolean;
};

const base = "/datalake";
const enc = (value: string) => encodeURIComponent(value);

export async function fetchDatalakeLocations(): Promise<DatalakeLocation[]> {
  const res = await gatewayRequest("GET", `${base}/locations`);
  return res?.locations ?? [];
}
export async function createDatalakeLocation(input: Partial<DatalakeLocation>): Promise<DatalakeLocation> {
  return (await gatewayRequest("POST", `${base}/locations`, input))?.location;
}
export async function probeDatalakeLocation(id: string): Promise<{ location: DatalakeLocation; probe: { reachable: boolean; error?: string | null } }> {
  return gatewayRequest("POST", `${base}/locations/${enc(id)}/probe`);
}
export async function deleteDatalakeLocation(id: string): Promise<void> {
  await gatewayRequest("DELETE", `${base}/locations/${enc(id)}`);
}

export async function fetchDatalakeWarehouses(): Promise<DatalakeWarehouse[]> {
  const res = await gatewayRequest("GET", `${base}/warehouses`);
  return res?.warehouses ?? [];
}
export async function createDatalakeWarehouse(input: Partial<DatalakeWarehouse>): Promise<DatalakeWarehouse> {
  return (await gatewayRequest("POST", `${base}/warehouses`, input))?.warehouse;
}
export async function fetchDatalakeNamespaces(warehouseId: string): Promise<DatalakeNamespace[]> {
  const res = await gatewayRequest("GET", `${base}/warehouses/${enc(warehouseId)}/namespaces`);
  return res?.namespaces ?? [];
}
export async function createDatalakeNamespace(warehouseId: string, input: { full_name: string; description?: string }): Promise<DatalakeNamespace> {
  return (await gatewayRequest("POST", `${base}/warehouses/${enc(warehouseId)}/namespaces`, input))?.namespace;
}
export async function deleteDatalakeNamespace(warehouseId: string, namespaceId: string): Promise<void> {
  await gatewayRequest("DELETE", `${base}/warehouses/${enc(warehouseId)}/namespaces/${enc(namespaceId)}`);
}

export async function searchDatalakeAssets(params: DatalakeSearchParams = {}): Promise<DatalakeAssetSummary[]> {
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== "" && value !== false) {
      query.set(key, String(value));
    }
  }
  const suffix = query.toString() ? `?${query.toString()}` : "";
  const res = await gatewayRequest("GET", `${base}/assets${suffix}`);
  return res?.assets ?? [];
}
export async function inspectDatalakeAsset(id: string, version?: string): Promise<DatalakeAssetDetail> {
  return gatewayRequest("GET", `${base}/assets/${enc(id)}${version ? `?version=${enc(version)}` : ""}`);
}
export async function registerDatalakeAsset(input: DatalakeRegisterRequest): Promise<DatalakeRegisterResult> {
  return gatewayRequest("POST", `${base}/assets`, input);
}
export async function patchDatalakeAsset(id: string, patch: Record<string, unknown>): Promise<DatalakeAssetSummary> {
  return (await gatewayRequest("PATCH", `${base}/assets/${enc(id)}`, patch))?.asset;
}
export async function deleteDatalakeAsset(id: string): Promise<DatalakeAssetSummary> {
  return (await gatewayRequest("DELETE", `${base}/assets/${enc(id)}`))?.asset;
}
export async function undropDatalakeAsset(id: string): Promise<DatalakeAssetSummary> {
  return (await gatewayRequest("POST", `${base}/assets/${enc(id)}/undrop`))?.asset;
}
export async function syncDatalakeReplica(id: string, input: {
  version?: string;
  source_replica_id?: string;
  target_location_id: string;
  target_path: string;
  storage_mode?: "managed" | "linked";
}): Promise<DatalakeReplica> {
  return (await gatewayRequest("POST", `${base}/assets/${enc(id)}/replicas/sync`, input))?.replica;
}
export async function verifyDatalakeReplica(id: string): Promise<DatalakeReplica> {
  return (await gatewayRequest("POST", `${base}/replicas/${enc(id)}/verify`))?.replica;
}
export async function setPrimaryDatalakeReplica(id: string): Promise<DatalakeReplica> {
  return (await gatewayRequest("POST", `${base}/replicas/${enc(id)}/primary`))?.replica;
}
export async function setDatalakeTag(id: string, tagName: string, version?: string): Promise<DatalakeTag> {
  return (await gatewayRequest("POST", `${base}/assets/${enc(id)}/tags`, { tag_name: tagName, version }))?.tag;
}
export async function removeDatalakeTag(id: string, tagName: string): Promise<boolean> {
  return (await gatewayRequest("DELETE", `${base}/assets/${enc(id)}/tags/${enc(tagName)}`))?.removed ?? false;
}
export async function fetchDatalakeLineage(id: string, version?: string): Promise<unknown> {
  return gatewayRequest("GET", `${base}/assets/${enc(id)}/lineage${version ? `?version=${enc(version)}` : ""}`);
}
export async function fetchDatalakeFiles(id: string, version?: string): Promise<Record<string, unknown>> {
  return gatewayRequest("GET", `${base}/assets/${enc(id)}/files${version ? `?version=${enc(version)}` : ""}`);
}
export async function fetchDatalakeFilePreview(id: string, path: string, version?: string): Promise<{
  path: string; size: number; content: string; truncated: boolean; location_id: string;
}> {
  const query = new URLSearchParams({ path });
  if (version) query.set("version", version);
  return gatewayRequest("GET", `${base}/assets/${enc(id)}/file?${query.toString()}`);
}
export async function promoteToDatalake(input: Record<string, unknown>): Promise<DatalakeRegisterResult> {
  return gatewayRequest("POST", `${base}/promote`, input);
}
export async function fetchWikiDatalakeAssets(entryId: string): Promise<DatalakeAssetSummary[]> {
  const res = await gatewayRequest("GET", `${base}/wiki/${enc(entryId)}/assets`);
  return res?.assets ?? [];
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 || unit === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`;
}

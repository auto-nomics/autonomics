/** Wiki REST client over gatewayRequest — mirrors `/api/v1/wiki`. */
import { gatewayRequest, gatewayRequestOptional } from "@/gateway";
import i18n from "@/i18n";

import type {
  AttachmentMeta,
  DemoAttachmentResponse,
  DemoSourceResponse,
  EntrySummary,
  ExcalidrawAttachmentResponse,
  ExcalidrawSourceResponse,
  RecycleItem,
  SearchHit,
  LinkGraph,
  UpdateWikiMetaBody,
  UpdateWikiMetaResponse,
  VersionSummary,
  WikiEntry,
  WikiLinkRef,
} from "./wiki-types";

export type {
  AttachmentMeta,
  EntrySummary,
  RecycleItem,
  SearchHit,
  LinkGraph,
  UpdateWikiMetaBody,
  UpdateWikiMetaResponse,
  VersionSummary,
  WikiEntry,
  WikiLinkRef,
} from "./wiki-types";

/** gatewayRequest returns untyped payloads; narrow here. */
async function get<T>(path: string): Promise<T> {
  return (await gatewayRequest("GET", path)) as T;
}

function tagsQuery(tags: string[]): string {
  return tags.length ? `&tags=${encodeURIComponent(tags.join(","))}` : "";
}

export async function listEntries(options: {
  tags?: string[];
  since?: number;
  until?: number;
  limit?: number;
  offset?: number;
} = {}): Promise<EntrySummary[]> {
  const params = new URLSearchParams();
  if (options.limit !== undefined) params.set("limit", String(options.limit));
  if (options.offset !== undefined) params.set("offset", String(options.offset));
  if (options.since !== undefined) params.set("since", String(options.since));
  if (options.until !== undefined) params.set("until", String(options.until));
  const data = await get<{ entries: EntrySummary[] }>(
    `/wiki/entries?${params.toString()}${tagsQuery(options.tags ?? [])}`,
  );
  return data.entries;
}

export async function findEntryByTitle(title: string): Promise<WikiEntry | null> {
  const data = await gatewayRequestOptional<{ entries: WikiEntry[] }>(
    `/wiki/entries?title=${encodeURIComponent(title)}`,
  );
  return data?.entries[0] ?? null;
}

export async function getEntry(id: string): Promise<WikiEntry> {
  return get<WikiEntry>(`/wiki/entries/${encodeURIComponent(id)}`);
}

const UUID = /^(?:[0-9a-f]{32}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/i;

export async function findEntryByReference(reference: string): Promise<WikiEntry | null> {
  const target = reference.trim();
  const entry = await findEntryByTitle(target);
  if (entry || !UUID.test(target)) return entry;
  return gatewayRequestOptional<WikiEntry>(`/wiki/entries/${encodeURIComponent(target)}`);
}

export async function createEntry(body: {
  title: string;
  content: string;
  alias?: string[];
  tags?: string[];
}): Promise<{ id: string; title: string }> {
  return gatewayRequest("POST", "/wiki/entries", body);
}

/** 2D canvas geometry and visual styling persisted per cell. */
export type CellLayout = {
  x?: number | null;
  y?: number | null;
  width?: number | null;
  height?: number | null;
  color?: string;
  z_index?: number;
  collapsed?: boolean;
};

export type EdgeSide = "auto" | "top" | "right" | "bottom" | "left";
export type EdgeEnd = "none" | "arrow";
export type EdgeStyle = "bezier" | "straight" | "step";

export type CanvasEdge = {
  id: string;
  from_cell_id: string;
  from_side: EdgeSide;
  from_end: EdgeEnd;
  to_cell_id: string;
  to_side: EdgeSide;
  to_end: EdgeEnd;
  label: string;
  color: string;
  style: EdgeStyle;
};

export type CanvasEdgeInput = Omit<CanvasEdge, "id"> & { id?: string };

export type CellLayoutPatch = {
  id: string;
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  clear_height?: boolean;
  color?: string;
  z_index?: number;
  collapsed?: boolean;
};

export type CanvasPatch = {
  cell_layouts?: CellLayoutPatch[];
  edges_upsert?: CanvasEdgeInput[];
  edge_ids_delete?: string[];
};

/** One cell of an entry. `body` is the cell's structured body for its kind. */
export type WikiCell = {
  title?: string;
  id: string;
  position: number;
  kind: string;
  body: unknown;
  /** A stored cell belongs to the entry without being shown in its flow. */
  stored?: boolean;
  /** Optional 2D canvas layout metadata. */
  layout?: CellLayout;
};
export type WikiCells = { id: string; mtime: number; cells: WikiCell[]; edges?: CanvasEdge[] };

/** The cells and canvas edges of an entry. An entry without cells reports one Markdown cell. */
export async function getCells(entryId: string): Promise<WikiCells> {
  return gatewayRequest("GET", `/wiki/entries/${entryId}/cells`);
}

export type WikiCellReference = { entry_id: string; title: string; stored: boolean; recycled: boolean };
export type StandaloneWikiCell = WikiCell & { markdown: string; references: WikiCellReference[] };
export type WikiCellHit = { id: string; title: string; kind: string; preview: string };

export function searchWikiCells(query: string, limit = 20, offset = 0): Promise<WikiCellHit[]> {
  return get(`/wiki/cells?q=${encodeURIComponent(query)}&limit=${limit}&offset=${offset}`);
}

export function getWikiCell(id: string): Promise<StandaloneWikiCell> {
  return get(`/wiki/cells/${encodeURIComponent(id)}`);
}

export function renameWikiCell(id: string, title: string): Promise<StandaloneWikiCell> {
  return gatewayRequest("PATCH", `/wiki/cells/${encodeURIComponent(id)}`, { title });
}

export function editWikiCellBody(
  id: string, kind: string, expectedBody: unknown, body: unknown,
): Promise<StandaloneWikiCell> {
  return gatewayRequest("PUT", `/wiki/cells/${encodeURIComponent(id)}`, { kind, expected_body: expectedBody, body });
}

export async function referenceWikiCell(entry: string, cell: string): Promise<void> {
  await gatewayRequest("PUT", `/wiki/entries/${encodeURIComponent(entry)}/cell-references/${encodeURIComponent(cell)}`);
}

export type PutCellInput = {
  id?: string;
  kind: string;
  body: unknown;
  stored?: boolean;
  layout?: CellLayout;
};

/**
 * Replace every cell (and optionally edges) of an entry. A cell without an `id`
 * is created; the others keep theirs. `mtime` is the value last read; a stale one answers 409.
 */
export async function putCells(
  entryId: string,
  mtime: number,
  cells: PutCellInput[],
  edges?: CanvasEdgeInput[],
): Promise<WikiCells> {
  return gatewayRequest("PUT", `/wiki/entries/${entryId}/cells`, {
    mtime,
    cells,
    ...(edges !== undefined ? { edges } : {}),
  });
}

/**
 * Lightweight incremental patch for 2D cell coordinates/sizes/colors and
 * canvas edges/annotations. Does not rebuild BM25 or append content versions.
 */
export async function patchCanvas(
  entryId: string,
  expectedMtime: number | undefined,
  patch: CanvasPatch,
): Promise<{ id: string; mtime: number; edges: CanvasEdge[] }> {
  return gatewayRequest("PATCH", `/wiki/entries/${entryId}/canvas`, {
    expected_mtime: expectedMtime,
    ...patch,
  });
}

export async function updateEntryMeta(
  id: string,
  body: UpdateWikiMetaBody,
): Promise<UpdateWikiMetaResponse> {
  return gatewayRequest("PUT", `/wiki/entries/${encodeURIComponent(id)}`, body);
}

export async function deleteEntry(id: string): Promise<void> {
  await gatewayRequest("DELETE", `/wiki/entries/${encodeURIComponent(id)}`);
}

export async function restoreEntry(id: string): Promise<void> {
  await gatewayRequest("POST", `/wiki/entries/${encodeURIComponent(id)}/restore`);
}

export async function purgeEntry(id: string): Promise<void> {
  await gatewayRequest("DELETE", `/wiki/entries/${encodeURIComponent(id)}/purge`);
}

export async function listRecycle(): Promise<RecycleItem[]> {
  const data = await get<{ items: RecycleItem[] }>("/wiki/recycle");
  return data.items;
}

export async function listVersions(id: string): Promise<VersionSummary[]> {
  const data = await get<{ versions: VersionSummary[] }>(
    `/wiki/entries/${encodeURIComponent(id)}/versions`,
  );
  return data.versions;
}

export async function restoreVersion(id: string, version: number): Promise<void> {
  await gatewayRequest(
    "POST",
    `/wiki/entries/${encodeURIComponent(id)}/versions/${version}/restore`,
  );
}

export async function searchEntries(
  query: string,
  options: { limit?: number; tags?: string[] } = {},
): Promise<SearchHit[]> {
  const params = new URLSearchParams({ q: query });
  if (options.limit !== undefined) params.set("limit", String(options.limit));
  const data = await get<{ results: SearchHit[] }>(
    `/wiki/search?${params.toString()}${tagsQuery(options.tags ?? [])}`,
  );
  return data.results;
}

export async function getLinks(id: string): Promise<LinkGraph> {
  return get<LinkGraph>(`/wiki/entries/${encodeURIComponent(id)}/links`);
}

export async function getMentions(id: string): Promise<WikiLinkRef[]> {
  const data = await get<{ unlinked_mentions: WikiLinkRef[] }>(
    `/wiki/entries/${encodeURIComponent(id)}/mentions`,
  );
  return data.unlinked_mentions;
}

export async function listAttachments(id: string): Promise<AttachmentMeta[]> {
  const data = await get<{ attachments: AttachmentMeta[] }>(
    `/wiki/entries/${encodeURIComponent(id)}/attachments`,
  );
  return data.attachments;
}

/** Browser and desktop share the same multipart endpoint and validation. */
export async function uploadAttachment(id: string, file: File): Promise<AttachmentMeta> {
  if (file.size > 50 * 1024 * 1024) throw new Error(i18n.t("wiki:api.imageTooLarge"));
  const form = new FormData();
  form.append("file", file, file.name);
  const response = await fetch(`/api/v1/wiki/entries/${encodeURIComponent(id)}/attachments`,
    { method: "POST", credentials: "same-origin", body: form });
  const text = await response.text();
  let payload;
  try { payload = text ? JSON.parse(text) : null; } catch { throw new Error(`Upload ${response.status}`); }
  if (!response.ok) throw new Error(payload?.error ?? `Upload ${response.status}`);
  return payload as AttachmentMeta;
}

export function attachmentRawUrl(entryId: string, attachmentId: string): string {
  return `/api/v1/wiki/entries/${encodeURIComponent(entryId)}/attachments/${encodeURIComponent(attachmentId)}/raw`;
}

export async function detachAttachment(entryId: string, attachmentId: string): Promise<void> {
  await gatewayRequest(
    "DELETE",
    `/wiki/entries/${encodeURIComponent(entryId)}/attachments/${encodeURIComponent(attachmentId)}`,
  );
}

export function getWikiDemo(entryId: string, attachmentId: string): Promise<DemoSourceResponse> {
  return get(`/wiki/entries/${encodeURIComponent(entryId)}/attachments/${encodeURIComponent(attachmentId)}/demo`);
}

export async function saveWikiDemo(
  entryId: string,
  filename: string,
  source: string,
  previousAttachmentId?: string,
): Promise<DemoAttachmentResponse> {
  return await gatewayRequest("POST", `/wiki/entries/${encodeURIComponent(entryId)}/demos`, {
    filename, source, previous_attachment_id: previousAttachmentId,
  }) as DemoAttachmentResponse;
}

export function getWikiExcalidraw(entryId: string, attachmentId: string): Promise<ExcalidrawSourceResponse> {
  return get(`/wiki/entries/${encodeURIComponent(entryId)}/attachments/${encodeURIComponent(attachmentId)}/excalidraw`);
}

export async function saveWikiExcalidraw(
  entryId: string,
  filename: string,
  source: string,
  previousAttachmentId?: string,
): Promise<ExcalidrawAttachmentResponse> {
  return await gatewayRequest("POST", `/wiki/entries/${encodeURIComponent(entryId)}/excalidraw`, {
    filename, source, previous_attachment_id: previousAttachmentId,
  }) as ExcalidrawAttachmentResponse;
}

export function formatTime(unix?: number | null): string {
  if (!unix) return "—";
  return new Date(unix * 1000).toLocaleString();
}

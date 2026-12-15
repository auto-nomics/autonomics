/** REST payload shapes for `/api/v1/wiki` — data only, no transport. */

/** `PUT /wiki/entries/{id}` — metadata (title/alias/tags) update. */
export interface UpdateWikiMetaBody {
  new_title?: string;
  alias?: string[];
  tags?: string[];
  /** The `mtime` the caller last read; a mismatch answers 409 and writes nothing. */
  expected_mtime?: number;
}

/** Response of the metadata update. `entry` has the same shape as `GET /wiki/entries/{id}`. */
export interface UpdateWikiMetaResponse {
  entry: WikiEntry;
  /** Entries whose `[[old title]]` links were rewritten to the new title. */
  renamed_count: number;
}

/** Response of `PUT /wiki/entries/{id}/content`. */
export interface PutWikiContentResponse {
  id: string;
  title: string;
  size: number;
  /** Freshly stored `mtime` — pass it as the next `expected_mtime`. */
  mtime: number;
}

export interface WikiEntry {
  id: string;
  title: string;
  alias: string[];
  tags: string[];
  content: string;
  ctime: number;
  mtime: number;
}

/** Browse/list payload: entry summary without `content`. */
export interface EntrySummary {
  id: string;
  title: string;
  alias: string[];
  tags: string[];
  ctime: number;
  mtime: number;
}

export interface SearchHit {
  entry_id: string;
  score: number;
}

export interface RecycleItem {
  entry: WikiEntry;
  deleted_at: number;
}

export interface VersionSummary {
  version: number;
  created_at: number;
}

export interface AttachmentMeta {
  attachment_id?: string;
  id?: string;
  entry_id?: string;
  filename: string;
  mime: string;
  size: number;
  sha256: string;
  created_at?: number;
}

export interface DemoAttachmentResponse {
  attachment: AttachmentMeta;
  markdown: string;
}

export interface DemoSourceResponse extends DemoAttachmentResponse {
  source: string;
}

export interface ExcalidrawAttachmentResponse {
  attachment: AttachmentMeta;
  markdown: string;
}

export interface ExcalidrawSourceResponse extends ExcalidrawAttachmentResponse {
  source: string;
}

/** 链接目标:REST 已把 id 批量解析成词条名(查不到时 title 回退为 id)。 */
export interface WikiLinkRef {
  id: string;
  title: string;
}

export interface LinkGraph {
  entry: { id: string; title: string };
  out_links: WikiLinkRef[];
  in_links: WikiLinkRef[];
}

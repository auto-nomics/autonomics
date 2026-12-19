// File tree model: directory cache shaping,
// lazy expansion flattening, search projection, and natural sorting.
import type { FileManagerEntry } from "./types";

export type DirCacheEntry = {
  entries: FileManagerEntry[];
  loaded: boolean;
  loading: boolean;
  error: string | null;
};

export type FlatNode = {
  path: string;
  parentPath: string;
  depth: number;
  entry: FileManagerEntry;
  /** Present for flat search results so the row can show the containing folder. */
  searchResult?: boolean;
};

const fileNameCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

export const EMPTY_DIR_CACHE: DirCacheEntry = {
  entries: [],
  loaded: false,
  loading: false,
  error: null,
};

export function normalizeRel(raw: string | null | undefined): string {
  return String(raw ?? "")
    .replace(/\\/g, "/")
    .replace(/^\/+/, "")
    .replace(/\/+$/, "")
    .replace(/\/+/g, "/");
}

export function joinRel(dir: string, name: string): string {
  const base = normalizeRel(dir);
  const leaf = normalizeRel(name);
  if (!base) return leaf;
  if (!leaf) return base;
  return `${base}/${leaf}`;
}

export function leafName(path: string): string {
  const norm = normalizeRel(path);
  const idx = norm.lastIndexOf("/");
  return idx === -1 ? norm : norm.slice(idx + 1);
}

export function parentPathOf(path: string): string {
  const norm = normalizeRel(path);
  const idx = norm.lastIndexOf("/");
  return idx <= 0 ? "" : norm.slice(0, idx);
}

export function normalizeEntry(entry: FileManagerEntry): FileManagerEntry {
  return { ...entry, path: normalizeRel(entry.path) };
}

export function compareEntries(a: FileManagerEntry, b: FileManagerEntry): number {
  if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
  const byName = fileNameCollator.compare(leafName(a.path), leafName(b.path));
  if (byName !== 0) return byName;
  return a.path < b.path ? -1 : a.path > b.path ? 1 : 0;
}

export function sortEntries(entries: FileManagerEntry[]): FileManagerEntry[] {
  return [...entries].sort(compareEntries);
}

const entryIndexes = new WeakMap<FileManagerEntry[], Map<string, FileManagerEntry>>();

export function findCachedEntry(
  cache: Readonly<Record<string, DirCacheEntry>>,
  path: string,
): FileManagerEntry | undefined {
  const entries = cache[parentPathOf(path)]?.entries;
  if (!entries) return undefined;
  let index = entryIndexes.get(entries);
  if (!index) {
    index = new Map();
    for (const entry of entries) {
      if (!index.has(entry.path)) index.set(entry.path, entry);
    }
    entryIndexes.set(entries, index);
  }
  return index.get(path);
}

/** Flattens loaded tree cache under the current expansion set. */
function flattenTree(
  dirCache: Readonly<Record<string, DirCacheEntry>>,
  expanded: ReadonlySet<string>,
): FlatNode[] {
  const rows: FlatNode[] = [];
  const visit = (dirPath: string, depth: number, seen: Set<string>): void => {
    const dir = dirCache[dirPath];
    if (!dir) return;
    for (const entry of dir.entries) {
      const path = entry.path;
      if (!path || seen.has(path)) continue;
      seen.add(path);
      rows.push({
        path,
        parentPath: dirPath,
        depth,
        entry,
      });
      if (entry.isDir && expanded.has(path)) {
        if (dirCache[path]?.loaded || (dirCache[path]?.entries.length ?? 0) > 0) {
          visit(path, depth + 1, seen);
        }
      }
    }
  };
  visit("", 0, new Set());
  return rows;
}

function tokenize(query: string): string[] {
  return query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
}

/** Name search across every already loaded directory, ranked by filename hits then path length. */
function searchTree(
  dirCache: Readonly<Record<string, DirCacheEntry>>,
  query: string,
  limit = 500,
): FlatNode[] {
  const tokens = tokenize(query);
  if (tokens.length === 0) return [];
  const byPath = new Map<string, FlatNode>();
  for (const dir of Object.values(dirCache)) {
    if (!dir.loaded) continue;
    for (const entry of dir.entries) {
      const path = entry.path;
      if (!path || byPath.has(path)) continue;
      const lower = path.toLowerCase();
      if (!tokens.every((token) => lower.includes(token))) continue;
      byPath.set(path, {
        path,
        parentPath: parentPathOf(path),
        depth: 0,
        entry,
        searchResult: true,
      });
    }
  }
  const rows = [...byPath.values()];
  const ranked = rows.sort((a, b) => {
    const aName = leafName(a.path).toLowerCase();
    const bName = leafName(b.path).toLowerCase();
    const aHit = tokens.every((token) => aName.includes(token));
    const bHit = tokens.every((token) => bName.includes(token));
    if (aHit !== bHit) return aHit ? -1 : 1;
    if (a.path.length !== b.path.length) return a.path.length - b.path.length;
    return compareEntries(a.entry, b.entry);
  });
  return ranked.slice(0, limit);
}

export type FileTreeNode = FlatNode & {
  position: number;
  siblingCount: number;
};

/** Project the current tree into the list's index space, independent of mounted rows. */
export function buildFileTree(
  cache: Readonly<Record<string, DirCacheEntry>>,
  expanded: ReadonlySet<string>,
  query: string,
) {
  const searching = Boolean(query.trim());
  const rows = searching ? searchTree(cache, query) : flattenTree(cache, expanded);
  const siblings = new Map<string, FileTreeNode[]>();
  const indexByPath = new Map<string, number>();
  const nodes = rows.map((row, index): FileTreeNode => {
    const parent = searching ? "" : row.parentPath;
    let group = siblings.get(parent);
    if (!group) {
      group = [];
      siblings.set(parent, group);
    }
    const node = { ...row, position: group.length + 1, siblingCount: 0 };
    group.push(node);
    indexByPath.set(node.path, index);
    return node;
  });
  for (const group of siblings.values()) {
    for (const node of group) node.siblingCount = group.length;
  }
  return { nodes, indexByPath };
}

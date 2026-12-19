// Public types for the reusable, adapter-driven file manager component.

/** One folder row returned by a {@link FileManagerSource}. */
export interface FileManagerEntry {
  /** Path relative to the source root; no leading slash (`""` is the root). */
  path: string;
  isDir: boolean;
  /** Size in bytes for files. */
  size?: number;
  /** Unix modification time in seconds. */
  modifiedAt?: number | null;
  /** `false` marks a protected entry: listed and previewable, never writable. */
  writable?: boolean;
  /** `false` marks an unreadable folder: listed with a lock icon and not enterable. */
  readable?: boolean;
  /** Number of direct children for folders, when the backend reports it. */
  children?: number | null;
}

/**
 * Backend adapter for {@link FileManager}. Paths are always root-relative
 * without a leading slash (`""` is the root), so the same component can browse
 * a workspace sandbox via HTTP, the host filesystem, an in-memory tree, etc.
 * Omit the mutation methods for a read-only browser.
 */
export interface FileManagerSource {
  list(path: string): Promise<FileManagerEntry[]>;
  createFolder?(parentPath: string, name: string): Promise<void>;
  uploadFile?(parentPath: string, name: string, file: File | Blob): Promise<void>;
  rename?(fromPath: string, toPath: string): Promise<void>;
  delete?(path: string, isDir: boolean): Promise<void>;
  download?(path: string): Promise<void>;
}

/** Imperative actions exposed through `onReady` (for host toolbars / keyboard shortcuts). */
export interface FileManagerActions {
  /** Reload the directory currently shown. */
  refresh(): Promise<void>;
  /** Navigate into a directory (loading it first if needed). */
  navigateTo(path: string, options?: { selected?: string[] }): Promise<void>;
  /** Create a folder inside the directory currently shown. */
  createFolder(name: string): Promise<void>;
  /** Upload files into the directory currently shown. */
  uploadFiles(files: File[]): Promise<void>;
}

export interface FileTreeDecoration {
  badge: string;
  label: string;
  color: string;
}

export interface FileManagerProps {
  source: FileManagerSource;
  /** File decorations keyed by root-relative path. */
  fileDecorations?: ReadonlyMap<string, FileTreeDecoration>;
  /** Show size and modification date columns. */
  showFileDetails?: boolean;
  /**
   * Changing this value performs a full reset: clears caches and bootstraps the
   * tree from the root down to `initialPath`. Use it when switching workspace
   * or reopening a picker at a new location.
   */
  resetKey?: string | number;
  /** Root-relative path to open on mount / reset (`""` = root). Read on reset. */
  initialPath?: string;
  /** Bump to refresh the active directory after external changes. */
  reloadKey?: unknown;
  /** Navigate to this file's parent folder, select it, and fire `onRequestedHandled`. */
  requestedPath?: string | null;
  onRequestedHandled?: () => void;
  onDirectoryChange?: (path: string) => void;
  /** Selection changed (`null` when cleared). */
  onSelect?: (entry: FileManagerEntry | null) => void;
  /** A file was double-clicked / opened. */
  onOpenFile?: (entry: FileManagerEntry) => void;
  /** Open files on the first pointer click. Folder interactions are unaffected. */
  openFilesOnClick?: boolean;
  /** Fired after deletion with root-relative paths of removed entries. */
  onDeleted?: (paths: string[]) => void;
  onBusyChange?: (busy: boolean) => void;
  onReady?: (actions: FileManagerActions | null) => void;
  /** Hide all write affordances and block mutations. */
  readOnly?: boolean;
  /** Compact layout for narrow sidebars (hides tree & detail panes via CSS). */
  compact?: boolean;
  /** Show the built-in details/preview pane (defaults to `!compact`). */
  preview?: boolean;
  /** Label of the root node in tree / breadcrumbs. */
  rootLabel?: string;
  /** Keep popups/modals inside the shell (accepted for API compatibility). */
  portalRoot?: boolean;
  className?: string;
}

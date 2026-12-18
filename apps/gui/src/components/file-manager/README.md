# File Manager

Adapter-driven, Orca-style file manager. It has no dependency on ACP, SVAR, or
any gateway endpoint: supply a `FileManagerSource` and it renders a lazy
directory cache as a single flattened, virtualized tree with inline folders,
natural sorting, keyboard navigation, search, drag-and-drop upload, context
menus, protected-path checks, and Chinese/English labels.

```tsx
import { useMemo } from "react";
import { FileManager, type FileManagerSource } from "@/components/file-manager";

export function MyFiles() {
  const source = useMemo<FileManagerSource>(
    () => ({
      list: (dir) => api.list(dir),
      createFolder: (parent, name) => api.mkdir(parent, name),
      uploadFile: (parent, name, file) => api.upload(parent, name, file),
      rename: (from, to) => api.rename(from, to),
      delete: (path, isDir) => api.remove(path, isDir),
      download: (path) => api.download(path),
    }),
    [],
  );

  return (
    <div className="h-[32rem]">
      <FileManager
        source={source}
        resetKey="my-files"
        initialPath=""
        rootLabel="Files"
        onDirectoryChange={(path) => console.log("open", path)}
        onSelect={(entry) => console.log("selected", entry?.path)}
        onOpenFile={(entry) => console.log("opened", entry.path)}
      />
    </div>
  );
}
```

## Adapter contract

Paths are root-relative with no leading slash (`""` is the root). Each entry is:

```ts
interface FileManagerEntry {
  path: string;        // root-relative, no leading slash
  isDir: boolean;
  size?: number;       // bytes
  modifiedAt?: number; // unix seconds
  writable?: boolean;  // false => protected (no rename/delete/upload inside)
  readable?: boolean;  // false => unreadable (cannot be selected or opened)
  children?: number;   // folder child count, when the backend reports it
}
```

Omit mutation methods from `FileManagerSource` for a read-only browser (you can
also pass `readOnly` to hide all write affordances). Changing `resetKey`
performs a full reload from the root down to `initialPath`; bump `reloadKey` to
refresh every loaded directory after external changes. `requestedPath` expands
the ancestors, selects the target, and calls `onRequestedHandled`.

## Imperative actions

```tsx
<FileManager
  source={source}
  resetKey="k"
  onReady={(actions) => {
    // actions.refresh()
    // actions.navigateTo("some/folder")
    // actions.createFolder("new-dir")
    // actions.uploadFiles(files)
  }}
/>
```

## Layout modes

- Default: toolbar (search, collapse, refresh, new folder, upload), breadcrumb
  bar, column header, and the virtualized tree.
- `compact`: hides the toolbar and breadcrumb for narrow inspector/sidebar
  hosts that provide their own header (context menus, selection, search and
  mutations still work).

# File Manager

Standalone, adapter-driven file manager built on SVAR React File Manager. It has
no dependency on ACP or any gateway endpoint: supply a `FileManagerSource` and
it renders the full browser (tree, table/cards/split views, search, context
menus, drag-and-drop upload, details pane, offline icons, light/dark themes and
zh/en locales).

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
  writable?: boolean;  // false => protected (locked icon, no rename/delete/upload)
  readable?: boolean;  // false => unreadable folder (locked, cannot be entered)
  children?: number;   // folder child count shown in the details pane
}
```

Omit mutation methods from `FileManagerSource` for a read-only browser (you can
still pass `readOnly` to hide all write affordances). Changing `resetKey`
performs a full reload from the root to `initialPath`; bump `reloadKey` to
refresh the current directory after external changes.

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

## Extras

- `compact` renders the narrow-sidebar variant (hides tree/details/toolbar extras).
- `portalRoot` mounts SVAR popups inside the shell; defaults to `!compact` and is
  needed when the manager lives inside a focus-trapped dialog.
- `FileManagerShell` / `fileManagerIcon` / `useIsDarkTheme` are exported for
  custom layouts that need the same theme, locale and offline icons.
- `onDeleted(paths)` reports root-relative paths removed by a delete.

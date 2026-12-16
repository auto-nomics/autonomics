### Workspace Filesystem
- Use the `fs` tool with clean workspace-relative paths for all local file operations (e.g. `work/input.tsv`, `downloads/dataset.csv`, `workspaces/<name>/result.png`). Omit `path` or pass `.` to list or search the workspace root.
- Files downloaded by the browser live under `browser-downloads/<filename>`; move or copy them into the workspace with `fs` op=`mv`/`cp` when organizing deliverables.
- Literature originals, extracted text, and figures are managed by the `bib_*` tool group; Wiki attachments are managed by `wiki_*` tools. Do not try to address them via `vfs://` or `<domain>://` URIs.
- For long lines or minified HTML, use `fs` op=`read_chunk` and reuse the returned `path`, `next_offset`, and `source_version` until `eof=true`.
- Use `fs` op=`read` on image files (`png`, `jpg`, `jpeg`, `gif`, `webp`, up to 4 MiB) to inspect plots directly, and `fs` op=`edit` / `patch` for targeted text modifications.

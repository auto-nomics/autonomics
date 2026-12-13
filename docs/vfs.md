# Virtual File System

Autonomics addresses files by filesystem domain. Canonical public addresses use
`<domain>://path`, for example `local://work/input.tsv` or
`ht://share/input.tsv`. A domain identifies a filesystem partition declared by
a mount.

`local` names the mounted local namespace. It does not mean the current
process's host filesystem. Bare host paths and `file://` retain their existing
host-path meaning. `vfs:///...` remains a legacy address for the composite
mount namespace; new published references use domain URIs. The examples below
using `vfs://` also document this compatibility form. Existing three-slash
domain addresses remain readable and canonicalize to the two-slash form.
`ht://share/input.tsv` means path `/share/input.tsv` in domain `ht`; `share` is
a path component, not a hostname. The domain root is `ht://`. At DataFusion's
URL boundary, use `vfs::uri::datafusion_uri(address)` so standard URL parsing
preserves the first path component and existing percent escapes.

Historical source identifiers may contain capitals or underscores.
Their filesystem addresses use lowercase with underscores replaced by dashes
(for example source `Csu` at `/data/Csu` publishes `csu://...`). A leading digit
or reserved scheme gets a `source-` prefix. Saved target revisions and mount
paths retain their original spelling; conflicting domain names are rejected.

## Agent address contract

The `vfs` tool accepts canonical domain addresses for `path`, `src`, `dst`,
and patch headers. Its schema and every agent kind's system prompt explain
domain discovery, escaping, local namespace identity, and cross-domain copies.
Successful file results publish canonical `path` / `uri` fields; listing names
are display basenames, while `virtual_path` records the compatibility mount
projection. Grep/glob matches and tree roots also use domain URIs. File contents,
image blocks, byte offsets, and consistency tokens are never URI-rewritten.

`vfs` op=`mount_list` returns each mount's canonical URI, effective domain,
domain root, virtual projection and read-only flag, including permission
submounts. Backend/source paths are metadata, not addresses to pass to file
tools. Old unnamed remote mounts can only publish legacy `vfs://` references;
runtime manifest migration assigns domains before normal operation.

The agent's dynamic context publishes actual filesystem-domain roots and
refreshes when that mapping changes. Workspaces and browser download results
publish `local://` addresses as well. Legacy inputs remain readable, and native
host paths keep their separate semantics.

## Domain addresses

Declare a domain on its primary mount:

```toml
[[backend]]
id = "cluster-storage"
type = "ssh"
alias = "cluster-login"
root = "/shared"

[[mount]]
path = "/data/cluster"
backend = "cluster-storage"
source = "/"
read_only = true
domain = "ht"
```

`ht://share/input.tsv` resolves to `/data/cluster/share/input.tsv` in the
virtual namespace and `/shared/share/input.tsv` on that SSH backend. The same
address is supported by file operations and DataFusion. Domain stores
enforce the same principal, permissions, read-only policy, and replacement
locks as the composite VFS store. Domain addresses are also accepted for Wiki
blob prefixes. Blob keys remain relative to their configured area.

Names must be lowercase URI schemes beginning with a letter, followed by
letters, digits, `+`, `.`, or `-`. `vfs`, `file`, `http`, and `https` are reserved;
remote domains also cannot claim `local`. Each primary domain is unique. A permission
submount may inherit its parent's domain only when it preserves the backend
and object key.

Canonical paths percent-encode non-unreserved UTF-8 bytes, including literal
percent signs. For example the object key `space name/doi%3Ax.txt` becomes
`local://space%20name/doi%253Ax.txt`. Domain paths are decoded once before
traversal and mount checks. Unknown domains, root escapes, encoded separators,
and unencoded query/fragment syntax are refused. Legacy `vfs://` paths retain
their historical spelling semantics.

## Compatibility and migration

At runtime startup, old manifests gain explicit domains without moving files.
Existing domain declarations remain unchanged. The local root uses `local`;
unnamed remote partitions use their unique backend name when it is a valid
scheme, otherwise a deterministic mount-derived name. Existing named-domain
permission submounts retain their inherited identity. The first original
manifest is saved as `vfs.toml.pre-domain.bak`; migration preserves operator
extension fields and replaces the manifest atomically. Repeated loading does
not reassign names or overwrite that backup.

`FileRef` readers infer placement from a domain URI and reject a conflicting
explicit `domain` field. Old records without a domain retain compatibility;
mounted legacy references restored from the file cache are upgraded using the
current mount table.
The VFS listing/stat API exposes `uri` alongside the legacy virtual `path`, and
mount metadata exposes `domain`.

With a mounted storage context, path selectors compare resolved virtual
paths, so existing `vfs://` selectors can match canonical domain references
while preserving the selected reference and its metadata. Domain addresses are
never treated as host filesystem paths.

## Live SSH acceptance

The isolated SSH acceptance test creates and removes its own remote temporary
directory. It verifies distinct local/remote bytes, transfers in both directions,
read-only refusal, canonical metadata, and DataFusion CSV reads plus Parquet
writes/readback with escaped names.
Run it against an available SSH alias (normal test runs leave it ignored):

```bash
AUTONOMICS_VFS_TEST_SSH_ALIAS=ht cargo test -p vfs --test domain_ssh -- --ignored
```

Set `AUTONOMICS_VFS_TEST_PYTHON` when the remote Python 3 executable has a
nondefault name. The test does not change the deployed VFS manifest.

## Concurrent writes

Object writes made through the DataFusion Object Store adapter are staged to a
unique sibling object and renamed into place only after the complete payload is
written. The adapter also coordinates readers and replacement writers per final
path. A reader therefore sees either the complete previous object or the
complete replacement, never the intermediate multipart write. Concurrent
writers to one path serialize at the final replacement; the last successful
complete writer wins.

This guarantee covers DataFusion reads and writes routed through the VFS Object
Store adapter. Direct OpenDAL operations that bypass that adapter do not
acquire its reader/writer coordination.

## Mount manifest

The runtime loads `state_dir/vfs.toml`. On first launch it creates that file with a root local mount plus any environment-configured `/data/s3` and `/data/oss` mounts, then loads it.

```toml
[[backend]]
id = "default"
type = "local"
root = "/"

[[backend]]
id = "oss-prod"
type = "oss"
bucket = "autonomics-data"
endpoint = "https://oss-cn-hangzhou.aliyuncs.com"
access_key_id = "..."
secret_access_key = "..."

[[mount]]
path = "/"
backend = "default"
source = "/mnt/disk3/test"

[[mount]]
path = "/data/oss"
backend = "oss-prod"
source = "/"
read_only = true
```

`source` explicitly names the file, directory, or object prefix being mounted, analogous to a Linux bind mount. For local backends it can be an absolute host path; it must lie inside the backend root. For S3/OSS it is the prefix inside the configured bucket, with `/` meaning the bucket root.

Paths are routed by the longest matching mount and rewritten from `source` to the virtual `path`. For example:

```text
local://data/oss/ld_score/1000g_eur/part.parquet
```

is read from:

```text
oss://autonomics-data/ld_score/1000g_eur/part.parquet
```

A local parquet can be exposed the same way by mounting its containing directory:

```toml
[[backend]]
id = "gwas-local"
type = "local"
root = "/"

[[mount]]
path = "/data/local/gwas"
backend = "gwas-local"
source = "/mnt/disk2/gwas"
read_only = true
```

DataFusion can then use:

```text
local://data/local/gwas/foo.parquet
```

Credentials remain runtime configuration in `vfs.toml`.

## Central resource downloader

Resource downloads are configured separately in `state_dir/resource-downloader.toml`. Missing manifests resolve to a deny-by-default policy. HTTP(S) allow rules can be added under `[[policy.allow]]`; S3/OSS profiles can be declared under `[[object_store_profiles]]`. Downloaded files are installed atomically in the agent VFS, by default under `/downloads`.

## Browsing the VFS (humans)

The daemon exposes the whole namespace over HTTP at `/api/v1/vfs`, and both
frontends build their file browsers on it:

- **GUI (workbench)** — the `VFS 文件` rail button opens the sidebar container:
  a lazy directory tree with a lock badge on read-only mounts. Text files open
  as `vfs-file` editor tabs (editable with Ctrl+S save and a stale-copy
  conflict check), images preview inline, everything else downloads. The
  toolbar creates folders/files and uploads into the active directory; row
  actions cover rename and delete.
- **TUI** — the command palette's `VFS browser` opens a two-pane overlay
  (directory list + text preview). `Enter` descends/previews, `h`/`Backspace`
  ascends, `m`/`n`/`R`/`d` run mkdir/new-file/rename/delete with inline input
  and y/N confirmation; read-only mounts block creation shortcuts.

### HTTP endpoints

All endpoints enforce the mount table server-side: read-only mounts reject
every mutation regardless of what the client allows. Errors answer
`{"error": message}` with the status suggested by the error class
(404/403/409/400/500).

| Endpoint | Purpose |
| --- | --- |
| `GET /vfs/list?path=&recursive=&limit=&offset=` | Paginated, mount-aware directory listing (synthetic mount-point entries first) |
| `GET /vfs/stat?path=` | Entry metadata plus the covering mount's `read_only` flag |
| `GET /vfs/mounts` | The declarative mount table |
| `GET /vfs/file?path=&download=` | Chunked byte stream; single-part `Range` supported (206/416) |
| `GET /vfs/text?path=&max_bytes=` | Bounded UTF-8 read for editors (default 1 MiB, cap 10 MiB) |
| `PUT /vfs/file?path=` | Raw byte upload (staging+rename atomic); group body limit 50 MiB |
| `PUT /vfs/text` | `{path, contents, original}` editor save; stale `original` → 409 |
| `POST /vfs/mkdir` | `{path}` |
| `DELETE /vfs/entry?path=&recursive=` | Refuses `/`; non-empty dirs need `recursive` (else 409) |
| `POST /vfs/move` | `{src, dst}` — writable on both ends |
| `POST /vfs/copy` | `{src, dst}` — readable source, writable destination |

The listing, mutation and safety semantics live in `vfs::browse`
(`crates/vfs/src/browse.rs`), shared with the agent-facing `vfs` tool so the
two surfaces cannot drift: what an agent sees through `vfs ls` is exactly what
the browsers show.

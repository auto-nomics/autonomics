# autonomics / agentik

[English](README.md) | [中文](README_zh.md)

Autonomics is a research assistant for biomedical science built around LLM agents. It focuses on information integration: finding and reading literature, keeping a bibliography library, writing and maintaining a wiki, collecting knowledge in manuscripts, and managing files through a virtual file system. Agents work in a resident daemon that is shared by a terminal UI, a desktop/web GUI, and a headless CLI. Statistical analysis and other compute-heavy work is delegated to external tools; this repository does not ship its own analysis engine.

The root Cargo workspace is an active research codebase: APIs and configuration paths may still change.

## TUI Demo

An agent reads 100 simulated predictions in the TUI. Model A has higher accuracy, while model B ranks first on balanced accuracy. When a false negative costs five times as much as a false positive, the total cost is 41 for A and 19 for B.

![Autonomics TUI comparing two classifiers by accuracy, balanced accuracy, and error cost](docs/demos/model-benchmark.gif)

[Asciinema recording](docs/demos/model-benchmark.cast) · [Example data](docs/demos/model-benchmark.csv)

## System Contract

The system spans four planes:

- **Model cockpit**: a resident gateway daemon, streaming conversations, persistent memory, and a constrained multi-agent tree.
- **Evidence plane**: biomedical and literature APIs, a unified literature gateway, full-text storage, bibliography records, and the wiki in one runtime.
- **File plane**: a virtual file system over local and optional S3/OSS mounts, an allowlisted resource downloader, and manuscripts stored as VFS files.
- **Interfaces**: a terminal UI, a desktop/web GUI, a headless CLI, and a versioned HTTP API, all talking to the same daemon.

Autonomics is not a general-purpose chat application or a monolithic pipeline. Agents do not hold host credentials: they act through the tools the runtime exposes.

## System Architecture

![System architecture](docs/diagrams/architecture.png)

Thin frontends talk to one resident daemon. `autonomics serve` owns the `RuntimeHost` as the single writer of all state: it restores the persisted agent layout at boot, serves REST + SSE on `127.0.0.1:8765` (bearer-token guarded, with `Last-Event-ID` replay), and keeps agents running when frontends exit. The daemon is started explicitly (`autonomics serve`, after `autonomics prepare` provisions the daemon's local prerequisites); the TUI and `autonomics run` connect to it and never spawn it — bare `autonomics` prints a getting-started guide.

```text
Ratatui TUI (thin client)     ──REST/SSE──▶  gateway daemon (`autonomics serve`)
Desktop / web GUI                                127.0.0.1:8765 · bearer token
Headless CLI (`autonomics run`)                  EventHub replay · agents survive frontends
        |                                              |
        └──────────── events ────────────── RuntimeHost (single writer)
  agent tree rooted at /root … restored at daemon boot
        |
        ├── agents, one kind each
        |     literature, bibliography, wiki, manuscripts, memory
        |     spawn_agent + delegate_to  (delegation is the only
        |     inter-agent channel: parent → direct child)
        |
        v
  ToolFunction calls
        ├── bibliography, discovery, literature APIs
        ├── wiki and manuscript tools
        ├── vfs tool (local and remote domains)
        └── resource downloads (allowlisted)

Shared data plane:
  VFS (OpenDAL) -> local and optional S3/OSS mounts
  local embedding models -> bibliography semantic search
```

## Agents

Agents form a tree rooted at `/root`. Every agent has exactly one kind, which fixes its system prompt and toolset. Orchestration is deliberately constrained: communication is delegation-only and strictly parent → direct child; an agent sees only itself, its parent, and its children. Delegations are first-class records with statuses (pending/running/completed/interrupted/failed) persisted across daemon restarts. The six host tools are `spawn_agent`, `delegate_to`, `get_agent_info`, `list_agents`, `get_agent_history`, and `interrupt_agent`.

## Self-Improvement

### Skills in the wiki

Skills are reusable procedures in ordinary wiki entries. Agents discover them with `wiki_search` / `wiki_get`, check applicability, and execute with existing tools; the curator maintains them through ordinary wiki edits and version history. There is no separate skill module, installation directory, skill toolset, publication workflow, or dashboard. Existing SKILL.md content can be handed to the curator for incorporation into entries; legacy directories are neither automatically imported nor deleted.

## Capability Map

| Area | Main crates | What it provides |
| --- | --- | --- |
| Model orchestration | `agentik-sdk`, `agentik-types`, `agentik-proc`, `agentik-core`, `agentik-network`, `runtime` | Streaming LLM clients, tool schemas and calls, persistent memory, agent kinds and profiles, delegation-only multi-agent topology, and a sync-to-async host. |
| Knowledge | `wiki`, `manuscript-core`, `manuscript-engine`, `writing-types` | Cell-based wiki with search, attachments, and agent tools; LaTeX manuscripts with citations resolved from the literature library. |
| Literature | `arxiv`, `biorxiv`, `openalex`, `crossref`, `embase`, `europepmc`, `semantic-scholar`, `bib-types`, `bib-base` | Unified literature search and discovery, a bibliography library, full-text storage and extraction, and BibTeX/RIS/Markdown/CSL export. |
| Data infrastructure | `vfs`, `resource-downloader`, `text-embedding` | OpenDAL-backed VFS, allowlisted downloads, and local text embeddings. |
| Scientific data clients | `eutils`, `allen-brain`, `cellxgene`, `hca`, `hcl`, `scea`, `scp`, `hubmap`, `tabula-sapiens`, `tisch`, `htan`, `kpmp`, `nemo`, `opengwas`, `gwascatalog-sdk`, `opentargets`, `chembl`, `uniprot`, `string-sdk`, `enrichr-sdk`, `kegg`, `reactome`, `ensembl`, `rcsb`, `alphafold`, `interpro`, `pubchem`, `protocolio`, `clinicaltrials` | SDKs and agent tools for PubMed/Entrez/GEO, Allen Brain Cell Types, NeMO Analytics, CZ CELLxGENE Discover, Human Cell Atlas, Human Cell Landscape, Single Cell Expression Atlas, Broad Single Cell Portal, HuBMap, Tabula Sapiens, TISCH2, Human Tumor Atlas Network, Kidney Precision Medicine Project, OpenGWAS, GWAS Catalog, Open Targets, ChEMBL, UniProt, STRING, Enrichr, KEGG, Reactome, Ensembl, RCSB, AlphaFold, InterPro, PubChem, protocols.io, and ClinicalTrials.gov. |
| Interfaces | `apps/autonomics`, `gateway`, `api-server`, `headless`, `apps/gui`, `acp` | Resident gateway daemon, streaming terminal chat, headless CLI execution, the `/api/v1` HTTP API, the desktop/web GUI, and an ACP endpoint for external editors. |

## Workspace Layout

```text
autonomics/
├── apps/
│   ├── autonomics/               Terminal application and CLI subcommands
│   ├── gui/                      Desktop shell and web interface
│   ├── bib-connector/            Browser connector for the bibliography
│   └── vscode-bridge/            Editor bridge for ACP clients
├── crates/
│   ├── agentik-*/                LLM SDK, types, proc macros, runtime, networking
│   ├── gateway/, headless/       Resident daemon and headless CLI execution
│   ├── api-server/               Versioned HTTP API
│   ├── runtime/                  RuntimeHost and shared agent infrastructure
│   ├── vfs/                      OpenDAL-backed virtual file system and vbash tools
│   ├── bib-*, wiki/              Literature library and wiki
│   ├── manuscript-*, writing-types, research-protocol
│   ├── text-embedding/           Local embedding providers
│   └── ...                       Scientific API SDKs and supporting crates
├── tools/                        Zotero full-text extractor and its test fixtures
├── docs/                         Design documents and topic guides
├── infra/                        Local object-storage test environment (Garage)
└── scripts/                      Install and bibliography benchmark scripts
```

Per-user state lives under `~/.autonomics`: the SQLite/Turso databases for agents, bibliography, and wiki, the gateway token, and `vfs.toml`.

## Getting Started

### Install a prebuilt binary

Install the platform binary without rebuilding:

```bash
curl --fail --location https://raw.githubusercontent.com/auto-nomics/autonomics/main/scripts/install.sh | bash
```

The script downloads the matching Linux or macOS binary, verifies `SHA256SUMS`, and installs it to `~/.local/bin`. Override the destination with `AUTONOMICS_INSTALL_DIR`, pin a release with `AUTONOMICS_VERSION=v0.1.0`, or use `AUTONOMICS_REPO=owner/repo` for a fork.

### Build and run

Requirements:

- Rust 1.96, as pinned by `rust-toolchain.toml`; the checked-in `Cargo.lock` is used for reproducible builds.
- A C/C++ compiler for native dependencies.
- Optional: XeLaTeX for manuscript compilation.
- For the desktop/web GUI: Node.js 24 (see `apps/gui`).

```bash
git clone --recurse-submodules <repository-url>
cd autonomics
cargo run -p autonomics
```

The first full workspace build is large. If the default target directory is unsuitable, set `CARGO_TARGET_DIR=/path/to/target`.

The binary is `autonomics`; with no subcommand it prints a getting-started guide:

```bash
autonomics                         # probe + readiness guide (no side effects)
autonomics prepare [--check]       # provision the daemon's prerequisites (verify only)
autonomics tui                     # interactive terminal frontend (needs the daemon)
autonomics serve --daemon          # start the detached gateway daemon
autonomics serve status | stop | restart  # inspect / stop / restart the daemon
autonomics run "..." --json        # one headless prompt through the daemon
autonomics cache refresh-opengwas
autonomics bib list
```

With Cargo, pass the subcommand after `--`; for example:

```bash
cargo run -p autonomics -- run "Summarize recent GWAS meta-analyses of BMI." --json
```

### Configure the runtime

Model providers are configured in the TUI (Select model) or through the gateway's model-config API and stored in the application database. Built-in provider presets include Aliyun Bailian, DeepSeek, MiMo, MiniMax, Moonshot, OpenAI/ChatGPT, OpenRouter, SenseNova, StepFun, and Z.ai, and custom Anthropic-compatible endpoints are supported. Models are selected per agent as `provider:model`, or as a named strategy group (`group:<id>`) that routes several models by ordered fallback or weighted split — see [the design note](docs/design/model-strategy-groups.md).

Scientific API credentials must be present in the process environment. Export the variables in your shell or service definition. Use [`.env.example`](.env.example) as the template, and provide only the credentials for services you use. Common examples include:

- `OPENGWAS_TOKEN`
- `OPENALEX_API_KEY`
- `EUTILS_API_KEY`
- `PROTOCOLS_IO_ACCESS_TOKEN`
- `EMBASE_API_KEY`, `EMBASE_INSTTOKEN`, and related Embase tokens
- `UMLS_API_KEY`
- `MINERU_API_KEY` for PDF full-text extraction

By default, state is stored under `~/.autonomics`, downloaded files under `~/.autonomics/data`, and VFS mounts are read from `$AUTONOMICS_STATE_DIR/vfs.toml`. Use `AUTONOMICS_STATE_DIR`, `AUTONOMICS_DATA_DIR`, and `AUTONOMICS_BIB_DB` to relocate state.

### Use the local HTTP API

The gateway daemon serves the GUI, a Swagger UI, and the `/api/v1` API on `127.0.0.1:8765` by default. Override the address with `AUTONOMICS_HTTP_API_ADDR`. The `/api/v1` routes require a credential: either the bearer token (read from `~/.autonomics/gateway.token`, or `AUTONOMICS_HTTP_API_TOKEN` when set) or a browser session cookie. A browser gets the cookie by posting the token once to `/api/session` — the token itself is never embedded in the page, in a JS global, or in the console. If the server is exposed beyond loopback, set `AUTONOMICS_HTTP_API_TOKEN` to a fixed value so the token survives daemon restarts.

```bash
curl http://127.0.0.1:8765/api/health
curl 'http://127.0.0.1:8765/api/v1/bib/articles?query=gwas&limit=10'
```

The API also exposes live agent control (`/api/v1/agents…`), the SSE event stream (`/api/v1/events`), the wiki (`/api/v1/wiki…`), and the VFS (`/api/v1/vfs…`). The frontend development workflow is documented in [docs/api-server_zh.md](docs/api-server_zh.md).

## Development

```bash
# Compile all test targets without running tests.
cargo test --workspace --no-run

# Focused test loops.
cargo test -p agentik-core
cargo test -p runtime
cargo test -p gateway
cargo test -p api-server
cargo test -p bib-base
cargo test -p wiki
cargo test -p vfs

# Formatting and lint.
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```

Some tests call live public APIs or require credentials. External-resource tests are marked `#[ignore]`; run them explicitly with `cargo test -- --ignored` only when the dependency is available.

## Documentation

Many topic guides have Chinese editions (`*_zh.md`) alongside the English originals.

### Platform and infrastructure

- [SDK guide](docs/sdk.md): messages, streaming, provider adapters, tools, files, batches, and usage.
- [Agent runtime](docs/agent-runtime.md): agent loop, context, memory, lifecycle, and orchestration.
- [Tool authoring](docs/tool-authoring.md): typed `ToolFunction` inputs and generated schemas.
- [Gateway architecture](docs/design/gateway-architecture.md): the resident daemon, wire protocol, and multi-frontend design (Chinese).
- [Headless run design](docs/headless-run-design.md): `autonomics run`, the `RunEvent` contract, and exit codes (Chinese).
- [VFS design](docs/vfs.md): domain addresses, mounts, and concurrent writes.
- [Model strategy groups](docs/design/model-strategy-groups.md): ordered and weighted model selection (Chinese).
- [Knowledge-centric entries](docs/design/knowledge-centric-entries_zh.md) and [wiki as information index](docs/design/wiki-information-index_zh.md) (Chinese).
- [Local infrastructure](infra/README.md): the Garage object-storage test stack.

### Literature, bibliography, and knowledge

- [Literature search roadmap](docs/literature-search-roadmap_zh.md) and the P1–P5 design notes `docs/literature-search-*` (Chinese).
- [Zotero alignment](docs/zotero-alignment.md), [annotations](docs/zotero-annotations.md), [collections](docs/zotero-collections.md), [reading mode](docs/zotero-reading-mode.md).
- [PMC full-text storage](docs/pmc-fulltext-storage.md).
- [Manuscript workspace](docs/engineering/manuscript-workspace.md) (Chinese) and the [writing-system design](docs/writing-system-design.md) (Chinese).

### Research workflow

- [TUI guide](docs/tui.md)
- [API Server (HTTP API)](docs/api-server_zh.md) (Chinese)

## Scope and Boundaries

- External API behavior, rate limits, credentials, dataset availability, and service terms remain the responsibility of the caller.
- Agents act through the tools the runtime exposes and never hold git, registry, or host-filesystem credentials.
- KEGG is available for academic use; nonacademic use requires an appropriate KEGG license.
- Dataset and model checkpoints carry their own terms; review them before use in production or commercial work.
- This system is research software and is not a certified clinical or regulatory decision system.

## License

The workspace metadata declares the MIT license for Autonomics packages that inherit it; no standalone top-level license file is currently checked in. Vendored third-party software retains its upstream license. Dataset and model checkpoints carry their own terms.

## Central resource downloads

Agents can download allowlisted HTTP(S) files with the `resource_download` tool. The shared downloader is configured by `state_dir/resource-downloader.toml`; when that file is absent it is deny-by-default. The policy supports host/subdomain and path-prefix rules, destination confinement, byte limits, redirect revalidation, SHA-256 verification, and background progress. Host-managed S3/OSS profiles can also be declared in the same manifest and referenced without exposing credentials to agents.

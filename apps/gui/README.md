# Autonomics GUI

Electron desktop app and gateway-hosted React client for the resident Autonomics
gateway. Agents continue running when the desktop window closes.

## Run

Start the resident gateway with `autonomics serve`. From this directory, run
`npm ci` with Node.js 24, then run `npm run desktop` to open the UI served by
the gateway. The desktop uses `AUTONOMICS_HTTP_API_ADDR` and
`AUTONOMICS_HTTP_API_TOKEN` when set. Otherwise it reads `gateway.addr` and
`gateway.token` from `AUTONOMICS_STATE_DIR` (default `~/.autonomics`),
with `127.0.0.1:8765` as the fallback address.

For frontend development, run `npm run dev` and `npm run electron:dev` in
separate terminals. If Vite is on another port, set
`AUTONOMICS_ELECTRON_DEV_PORT` before launching Electron.

## Use the browser with an agent

Select an agent in the workbench. Open **Open Browser** from the command palette,
load a page, and choose **Share with** that agent in the browser toolbar.
Return to the conversation and ask the agent to inspect or interact with the
current page. The `desktop_browser` tool can read visible text, click elements,
fill text inputs, and scroll. **Stop sharing** or closing the browser tab revokes access.
The desktop and gateway must run under the same user and share a state directory.

To share with an external ACP harness, open its ACP session with **Attach local ARE MCP**
enabled. From the browser toolbar, select that session and choose **Share with
ACP session**. The harness uses the `desktop_browser` tool from the
`autonomics` MCP server, with access tied to that ACP session.

## Package the desktop app

Run `npm run desktop:package` to build and sync the GUI bundle, compile the
release `autonomics` backend, embed it in the app resources, and create a bundle
for the host platform in `desktop-dist/`. On launch the packaged app starts the
bundled backend with `autonomics serve` (or reuses an already running gateway);
the daemon keeps running after the window closes.

Set `AUTONOMICS_BACKEND_BINARY=/path/to/autonomics` to package a prebuilt
backend without rebuilding the GUI and Rust binary.

## Gateway-hosted web client

`npm run build:gateway` builds the browser-compatible bundle and syncs it to
`crates/gateway/gui-dist` (gitignored; run it before building the gateway on a
clean checkout). The gateway embeds those files with `include_str!`
and serves them automatically when the daemon starts:

```text
http://127.0.0.1:8765/
```

The web client acquires an HTTP-only session cookie on login. The Electron
shell applies gateway authentication from its main process.

## Source layout

`src/` is organized by domain. Dependencies only point downward:
`app → features/* → gateway/types/lib/components`, and between features only
through each domain's `index.ts` barrel (`discovery → bibliography`,
`bibliography → reader`).

```text
src/
  main.tsx               entry: mounts <App/>
  app/                   shell + agent runtime store
    app-view.tsx         navigation, view switch, workspace hosting, login/boot screens
    use-agent-runtime.ts gateway connection, event reducer, agent/session actions
  gateway.ts             HTTP/SSE client, the only backend access point
  types.ts               shared wire types
  features/
    agent/               agent view, floating workspace, layout persistence
    bibliography/        library view, search model + panels, collection tree
    discovery/           federated discovery, subscriptions, snapshots, citation exploration
    reader/              PDF/TXT readers, annotations, reading mode (opened from bibliography)
    system/              config, DAG views
  components/ui/         shadcn-style primitives (no domain logic)
  lib/                   markdown rendering and misc utilities
  hooks/                 shared React hooks
  vendor/                generated third-party code (zotero-sdt)
```

Playwright tests in `tests/` import modules by path (`/src/features/...` or
`@/...`); the four reader tests spin up a bare Vite server and therefore pass
the `@` alias explicitly.

## Implemented alignment

- Gateway hydration with consistent snapshot/SSE sequence handling
- Live agent list, sessions, transcript history, and persisted plan
- Streaming text/thinking, tools, usage, errors, and cancel/compact controls
- Provider catalogue, API-key editing, and default model activation
- Agent creation and new-session creation through the gateway
- Bibliography collections, article search, metadata, paged full text, and notes
- Wiki browser and ordinary entry editing, search, and version history
- Per-agent runtime overrides for memory injection, memory generation, and reasoning
  effort
- Agent-scoped DAG snapshot browsing with status coloring, selection, and edge focus
- Persisted thinking/tool display collapse settings with transcript filtering
- Embedding endpoint/model configuration
- Custom model add/edit/delete, provider remote-catalog import, and ChatGPT
  login/refresh controls
- Session create/activate/rename/close with active-session tracking from gateway
  lifecycle events
- Persisted-agent resume picker with search, rename, and typed delete confirmation
- Filterable message-copy picker with keyboard navigation and per-message copy
- Message fork picker backed by raw message IDs, creating a branch at the selected
  backend message
- Ctrl+P command palette covering navigation, agent/session actions, view toggles,
  clipboard/fork, compact/cancel, and configuration reload
- Per-agent shutdown and destructive delete controls in the live agent sidebar
- Provider base URL editing alongside API keys, plus ChatGPT subscription status
- Native full-text upload for PDF/HTML/TXT, with daemon-side extraction
- Citation export to BibTeX/RIS/Markdown/CSL JSON for the current collection or
  entire library
- Pending full-text request review and DOI/PMID/arXiv/other identifier import
- Per-agent composer drafts and transcript scroll restoration
- Composer Up/Down prompt recall; queued sends stay enabled while an agent is
  running

Reusable procedures are ordinary wiki entries, managed through the same knowledge browser and wiki tools. The separate skill library and its fallback endpoints have been removed.

The remaining major TUI-only area is deep authoring/editing of DAG graphs; the GUI
currently provides the same read-only runtime snapshot view.


## Research workbench and conversation references

The activity rail opens Agent, Bibliography, Knowledge and Settings in the central
work area. Bibliography and Knowledge stay mounted after their first visit, so
selections, searches and scroll positions survive module navigation. On wide
screens the Agent assistant docks in a resizable auxiliary pane. Its width and
placement are remembered; the header also offers floating and hidden modes.
Below 1100px, a docked assistant uses the existing floating shell.

PDF/TXT readers opened from the workbench stay inside the literature editor,
leaving the Agent pane available. Standalone reader entry points retain their
full-window behavior.

Use **加入当前会话** on a paper, search hit, reader text selection, knowledge
node or evidence record to explicitly add a reference. The basket above
the composer shows the current Agent/session and supports preview, removal,
replacement and clear. Adding a reference reveals the assistant, including a
previously collapsed floating shell. Each Agent/session has an independent
basket, held in memory for this application lifetime (reloading clears it).

References are snapshots: papers include metadata/abstract, search hits include
matched snippets, and selections include only selected text and location.
Browsing does not change references. Re-adding an object updates its snapshot. Each message appends the
basket as labeled JSON reference data in the existing user-message text; no new
backend API is required. References stay selected after sending, including on
failure; clear or remove them to stop attaching them to subsequent messages.

Run `npm run test:workbench` for the complete mocked-gateway browser workflow,
including hosted reading, session isolation, request payloads, failed sends,
module continuity, pane resizing and responsive placement.

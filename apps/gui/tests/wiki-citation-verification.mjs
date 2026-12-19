// Run from apps/gui with node tests/wiki-citation-verification.mjs.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { chromium } from "playwright";

const port = "1486";
const origin = `http://127.0.0.1:${port}`;
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", port, "--strictPort", "--bypass-lock"],
  { stdio: ["ignore", "pipe", "pipe"] },
);
let output = "";
let browser;
server.stdout.on("data", (chunk) => { output += chunk; });
server.stderr.on("data", (chunk) => { output += chunk; });

try {
  const deadline = Date.now() + 30_000;
  while (!output.includes(origin)) {
    if (server.exitCode !== null || Date.now() > deadline) throw new Error(`Vite did not start: ${output}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined),
    args: ["--no-sandbox"],
  });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(15_000);
  page.setDefaultNavigationTimeout(60_000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.stack ?? error.message));
  await page.addInitScript(() => localStorage.setItem("autonomics.lang", "en"));

  const now = Math.floor(Date.now() / 1000);
  const title = "Evidence for cover crops";
  const content = "The field trial reported higher infiltration [@demo2025].";
  const entry = {
    id: "11111111-1111-4111-8111-111111111111",
    title,
    alias: [],
    tags: [],
    content,
    ctime: now,
    mtime: 1,
    cells: [{ id: "claim-cell", kind: "md", body: content, position: 0, stored: false, layout: { x: 0, y: 0, width: 768 } }],
    edges: [],
  };
  const workspaceDefaults = {
    kind: "managed",
    mounts: [],
    permission_mode: "ask",
    mcp_access: "read_only",
    tags: [],
    pinned: false,
    archived: false,
    created_at: now,
    updated_at: now,
    session_count: 0,
  };
  const workspace = {
    ...workspaceDefaults,
    id: "workspace-ready",
    slug: "evidence",
    name: "Evidence workspace",
    root_path: "/evidence",
    default_harness_id: "claude",
  };
  const workspaces = [
    { ...workspaceDefaults, id: "workspace-empty", slug: "empty", name: "Empty workspace", root_path: "/empty" },
    workspace,
    { ...workspaceDefaults, id: "workspace-archived", slug: "archived", name: "Archived workspace", root_path: "/archived", archived: true },
  ];
  const harnesses = [
    { id: "codex", preset: "codex", name: "Codex fixture", enabled: true },
    { id: "claude", preset: "claude-code", name: "Claude fixture", enabled: true },
    { id: "disabled", preset: "codex", name: "Disabled fixture", enabled: false },
    { id: "unbound", preset: "claude-code", name: "Unbound fixture", enabled: true },
  ];
  const skill = {
    skill_id: "autonomics-evidence",
    version: "1.1.0",
    previous_version: null,
    revision: "skill-revision",
    harness_ids: ["codex", "claude", "disabled"],
  };
  const session = {
    id: "citation-session",
    title: "Citation verification result",
    research_task: "verify_citations",
    workspace_id: workspace.id,
    wiki_entry_id: entry.id,
    harness_id: "claude",
    harness_name: "Claude fixture",
    cwd: workspace.root_path,
    additional_dirs: [],
    permission_mode: "ask",
    attach_mcp: true,
    mcp_access: "read_only",
    mcp_attached: true,
    status: "idle",
    live: true,
    pending_permissions_count: 0,
    created_at: now,
    updated_at: now,
    config_options: [],
    available_commands: [],
    plan: [],
    pending_permissions: [],
    queued_prompts: [],
    stderr: [],
    events: [],
  };
  const writes = [];
  let rejectCreation = true;
  let created = false;
  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace(/^\/api\/v1/, "");
    if (path === "/events") return new Promise(() => {});
    if (path === "/state") return route.fulfill({ json: { last_seq: 0, agents: [], contexts: {} } });
    if (path === "/model-config") {
      return route.fulfill({ json: { active_model: null, models: [], providers: [], groups: [] } });
    }
    if (path === "/embedding-config") {
      return route.fulfill({ json: { enabled: false, base_url: "", model: "", batch_size: 32, timeout_secs: 30 } });
    }
    if (path === "/gateway/status") return route.fulfill({ json: { running: true } });
    if (path === "/acp/usage") {
      return route.fulfill({ json: { preferences: { status_bar_mode: "compact", pinned_providers: [], enabled_providers: {} }, providers: {} } });
    }
    if (path.startsWith("/bib/")) return route.fulfill({ json: { articles: [], collections: [], sources: [], items: [], total: 0 } });
    if (path === "/acp/harnesses") return route.fulfill({ json: harnesses });
    if (path === "/acp/workspaces") return route.fulfill({ json: workspaces });
    if (path === `/acp/workspaces/${workspace.id}`) return route.fulfill({ json: workspace });
    if (path === "/acp/workspaces/workspace-empty/system-skills") return route.fulfill({ json: [] });
    if (path === `/acp/workspaces/${workspace.id}/system-skills`) return route.fulfill({ json: [skill] });
    if (path === "/acp/sessions") {
      if (request.method() === "GET") return route.fulfill({ json: created ? [session] : [] });
      writes.push({ path, body: request.postDataJSON() });
      if (rejectCreation) return route.fulfill({ status: 409, json: { error: "The installed evidence skill has changed." } });
      created = true;
      return route.fulfill({ status: 201, json: session });
    }
    if (path === `/acp/sessions/${session.id}`) return route.fulfill({ json: session });
    if (path === `/acp/sessions/${session.id}/prompt` && request.method() === "POST") {
      writes.push({ path, body: request.postDataJSON() });
      return route.fulfill({ status: 202, json: { turn_id: "citation-turn", queued: false } });
    }
    if (["/acp/presets", "/storage/agents", "/agents"].includes(path)) return route.fulfill({ json: [] });
    if (path.startsWith("/wiki/") && request.method() !== "GET") {
      writes.push({ path, body: request.postDataJSON() });
    }
    if (path === "/wiki/entries") return route.fulfill({ json: { entries: [entry], total: 1 } });
    if (path === `/wiki/entries/${entry.id}`) return route.fulfill({ json: entry });
    if (path === `/wiki/entries/${entry.id}/cells`) {
      return route.fulfill({ json: { id: entry.id, mtime: entry.mtime, cells: entry.cells, edges: entry.edges } });
    }
    if (path.endsWith("/links")) return route.fulfill({ json: { in_links: [], out_links: [] } });
    if (path.endsWith("/mentions")) return route.fulfill({ json: { count: 0, unlinked_mentions: [] } });
    if (path.endsWith("/attachments")) return route.fulfill({ json: { attachments: [] } });
    if (path.endsWith("/versions")) return route.fulfill({ json: { versions: [] } });
    if (path === "/wiki/artifacts") return route.fulfill({ json: { artifacts: [] } });
    if (path === "/wiki/recycle") return route.fulfill({ json: { items: [] } });
    return route.fulfill({ status: 404, json: { error: `not mocked: ${path}` } });
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.locator("main[data-workbench]").waitFor();
  await page.getByRole("navigation").getByRole("button", { name: /^(Wiki|Knowledge Base)$/i }).click();
  await page.getByRole("button", { name: new RegExp(title) }).first().click();
  await page.getByRole("heading", { name: title }).first().waitFor();

  await page.getByRole("button", { name: "Verify citations", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Verify citations", exact: true });
  await dialog.getByText("Enable the Autonomics evidence skill for a harness in this workspace.").waitFor();
  const start = dialog.getByRole("button", { name: "Start verification", exact: true });
  assert.equal(await start.isDisabled(), true);
  assert.deepEqual(writes, []);

  const workspaceChoice = dialog.getByLabel(/^Workspace/);
  assert.equal(await workspaceChoice.locator("option").filter({ hasText: "Archived workspace" }).count(), 0);
  await workspaceChoice.selectOption(workspace.id);
  const harnessChoice = dialog.getByLabel(/^Harness/);
  await harnessChoice.locator("option", { hasText: "Claude fixture" }).waitFor({ state: "attached" });
  assert.deepEqual(await harnessChoice.locator("option").allTextContents(), ["Codex fixture", "Claude fixture"]);
  assert.equal(await harnessChoice.inputValue(), "claude", "the bound default harness is selected");

  await start.click();
  await page.getByText("The installed evidence skill has changed.").first().waitFor();
  assert.equal(writes.length, 1, "a preflight failure must not send a prompt");
  assert.equal(await dialog.isVisible(), true, "creation failures stay in the task dialog");

  rejectCreation = false;
  const promptAccepted = page.waitForResponse((response) =>
    response.url().endsWith(`/acp/sessions/${session.id}/prompt`) && response.request().method() === "POST");
  await start.click();
  assert.equal((await promptAccepted).status(), 202);
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(errors, []);
  await page.getByRole("tab", { name: session.title, exact: true }).waitFor();
  assert.deepEqual(writes.map(({ path }) => path), ["/acp/sessions", "/acp/sessions", `/acp/sessions/${session.id}/prompt`]);
  const { workspace_id, harness_id, wiki_entry_id, research_task } = writes[1].body;
  assert.deepEqual(
    { workspace_id, harness_id, wiki_entry_id, research_task },
    { workspace_id: workspace.id, harness_id: "claude", wiki_entry_id: entry.id, research_task: "verify_citations" },
  );
  assert.ok(writes[2].body.text.includes(entry.id), "the task prompt names the exact Wiki entry");
  assert.ok(!writes[2].body.text.includes(content), "the prompt passes the entry reference");
  assert.deepEqual(errors, []);
  console.log("PASS: wiki-citation-verification.mjs");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}

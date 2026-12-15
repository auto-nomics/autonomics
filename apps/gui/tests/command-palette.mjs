import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

const origin = "http://127.0.0.1:1439";
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1439", "--strictPort", "--bypass-lock"],
  { stdio: ["ignore", "pipe", "pipe"] },
);

let output = "";
let browser;
server.stdout.on("data", (chunk) => {
  output += chunk;
});
server.stderr.on("data", (chunk) => {
  output += chunk;
});

const WIKI_ENTRIES = [
  {
    id: "wiki-1",
    title: "CRISPR Off-Target Kinetics",
    alias: ["Cas9 kinetics"],
    tags: ["crispr", "protocol"],
    mtime: Math.floor(Date.now() / 1000) - 300,
    content: "# CRISPR Off-Target Kinetics\n\nDetailed kinetic assay notes for Cas9 cleavage.",
  },
  {
    id: "wiki-2",
    title: "DESeq2 Dispersion Shrinkage Notes",
    alias: [],
    tags: ["rnaseq", "statistics"],
    mtime: Math.floor(Date.now() / 1000) - 7200,
    content: "# DESeq2 Dispersion Shrinkage Notes\n\nNegative binomial GLM and apeglm shrinkage.",
  },
  {
    id: "wiki-3",
    title: "Single-Cell Perturbation Assay",
    alias: [],
    tags: ["crispr", "rnaseq"],
    mtime: Math.floor(Date.now() / 1000) - 86400,
    content: "# Single-Cell Perturbation Assay\n\nPerturb-seq protocol with CRISPR guides.",
  },
];

try {
  for (let n = 0; !output.includes(origin); n++) {
    if (server.exitCode !== null || n > 1200) throw new Error(output);
    await new Promise((r) => setTimeout(r, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined),
    args: ["--no-sandbox"],
  });

  const page = await browser.newPage({
    locale: "zh-CN",
    viewport: { width: 1440, height: 960 },
  });
  page.setDefaultTimeout(10000);
  page.setDefaultNavigationTimeout(60000);

  await page.addInitScript(() => {
    localStorage.setItem("autonomics.openTabs", JSON.stringify(["/root/alpha", "/root/beta"]));
  });

  const errors = [];
  page.on("pageerror", (error) => {
    errors.push(error.message);
    console.error("PAGE ERROR", error.stack);
  });

  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/**", async (route) => {
    const url = new URL(route.request().url());
    const path = url.pathname.replace("/api/v1", "");
    if (path === "/events") return;
    if (path === "/state") {
      return route.fulfill({
        json: {
          last_seq: 0,
          agents: [
            { path: "/root/alpha", agent_id: "a1", status: "Idle" },
            { path: "/root/beta", agent_id: "a2", status: "Idle" },
          ],
          contexts: {
            "/root/alpha": { id: "s1", title: "Alpha main", created_at: 2, last_active: 3 },
            "/root/beta": { id: "s2", title: "Beta main", created_at: 1, last_active: 1 },
          },
          display_settings: {
            collapse_thinking: true,
            collapse_tool_calls: true,
            collapse_tool_results: true,
          },
        },
      });
    }
    if (path.endsWith("/history")) {
      return route.fulfill({
        json: { messages: [{ id: "m1", role: "assistant", content: [{ type: "text", text: "Ready" }] }] },
      });
    }
    if (path === "/wiki/entries") {
      const tagsParam = url.searchParams.get("tags") ?? "";
      const tags = tagsParam
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      const filtered = WIKI_ENTRIES.filter((entry) =>
        tags.every((tag) => entry.tags.map((t) => t.toLowerCase()).includes(tag)),
      ).map(({ content: _content, ...summary }) => summary);
      return route.fulfill({ json: { entries: filtered } });
    }
    if (path === "/wiki/search") {
      const q = (url.searchParams.get("q") ?? "").toLowerCase();
      const tagsParam = url.searchParams.get("tags") ?? "";
      const tags = tagsParam
        .split(",")
        .map((s) => s.trim().toLowerCase())
        .filter(Boolean);
      const hits = WIKI_ENTRIES.filter((entry) => {
        const matchesText =
          !q ||
          entry.title.toLowerCase().includes(q) ||
          entry.content.toLowerCase().includes(q);
        const matchesTags = tags.every((tag) =>
          entry.tags.map((t) => t.toLowerCase()).includes(tag),
        );
        return matchesText && matchesTags;
      }).map((entry) => ({ entry_id: entry.id, score: 1.0 }));
      return route.fulfill({ json: { results: hits } });
    }
    if (path.startsWith("/wiki/entries/") && path.endsWith("/cells")) {
      const id = path.split("/")[3];
      const entry = WIKI_ENTRIES.find((e) => e.id === id);
      return route.fulfill({
        json: {
          id,
          mtime: entry?.mtime ?? 1,
          cells: [{ id: "c1", position: 0, kind: "markdown", body: { text: entry?.content ?? "" } }],
        },
      });
    }
    if (path.startsWith("/wiki/entries/") && path.endsWith("/links")) {
      return route.fulfill({ json: { incoming: [], outgoing: [] } });
    }
    if (path.startsWith("/wiki/entries/") && path.endsWith("/mentions")) {
      return route.fulfill({ json: { unlinked_mentions: [] } });
    }
    if (path.startsWith("/wiki/entries/") && path.endsWith("/attachments")) {
      return route.fulfill({ json: { attachments: [] } });
    }
    if (path.startsWith("/wiki/entries/")) {
      const id = path.split("/")[3];
      const entry = WIKI_ENTRIES.find((e) => e.id === id);
      if (entry) return route.fulfill({ json: entry });
    }
    const defaults = {
      "/bib/collections": { collections: [] },
      "/bib/articles": { articles: [], total: 0 },
      "/bib/health": { article_count: 0 },
      "/bib/search/status": { engine: "legacy" },
      "/acp/sessions": [],
      "/acp/harnesses": [],
    };
    if (path in defaults) return route.fulfill({ json: defaults[path] });
    return route.fulfill({ json: {} });
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.locator('[data-agent-workspace="/root/alpha"]').waitFor();

  // 1. Ctrl+P must NOT open a separate palette (merged into Ctrl+K).
  await page.keyboard.press("Control+p");
  await page.waitForTimeout(120);
  assert.equal(await page.locator('[data-slot="palette-footer"]').count(), 0, "Ctrl+P should not open palette");

  // 2. Ctrl+K opens unified Orca-style palette with Tabs, Commands, and Recent Wiki sections.
  await page.keyboard.press("Control+k");
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  await dialog.locator('[data-slot="palette-footer"]').waitFor();
  await dialog.getByText("CRISPR Off-Target Kinetics").first().waitFor();

  const headers = await dialog.locator('[data-slot="palette-section-header"]').allInnerTexts();
  assert.ok(headers.some((h) => h.includes("打开的标签页")), `expected tabs header, got ${headers}`);
  assert.ok(headers.some((h) => h.includes("命令")), `expected commands header, got ${headers}`);
  assert.ok(headers.some((h) => h.includes("知识库")), `expected wiki header, got ${headers}`);

  // Capture screenshot of unified palette (default dark mode)
  await page.waitForTimeout(200);
  await page.screenshot({ path: "/tmp/autonomics-unified-palette-dark.png" });

  // 3. Typing '>' switches to Commands scope chip; Backspace restores All.
  const input = dialog.locator('[data-slot="command-input"]');
  await input.fill(">");
  await dialog.getByRole("button", { name: /命令.*显示全部/ }).waitFor();
  assert.equal(
    await dialog.locator('[data-slot="palette-section-header"]').filter({ hasText: "知识库" }).count(),
    0,
    "commands scope should hide wiki section",
  );
  await page.keyboard.press("Backspace");
  await dialog.getByText("CRISPR Off-Target Kinetics").first().waitFor();

  // 4. Unified search matches BM25 wiki body content ("apeglm") as well as commands.
  await input.fill("apeglm");
  await dialog.getByText("DESeq2 Dispersion Shrinkage Notes").waitFor();
  assert.equal(
    await dialog.getByText("CRISPR Off-Target Kinetics").count(),
    0,
    "non-matching wiki entry should be filtered out",
  );

  // 4b. The same keystrokes also search persisted agent identities
  // (`GET /storage/agents?q=…`): the Agents section appears alongside wiki,
  // and selecting a row resumes that identity and opens its chat tab.
  const STORED_AGENTS = [
    { id: "st-1", name: "/root/apeglm-reviewer", config_json: { preferred_model: "sonnet" }, created_at: 1, last_active: 2 },
    { id: "st-2", name: "/root/unrelated-writer", config_json: {}, created_at: 1, last_active: 1 },
  ];
  await page.route(`${origin}/api/v1/storage/agents?*`, (route) => {
    const q = (new URL(route.request().url()).searchParams.get("q") ?? "").toLowerCase();
    return route.fulfill({ json: STORED_AGENTS.filter((agent) => agent.name.includes(q)) });
  });
  // The query was typed before the route existed, so retype to trigger a search.
  await input.fill("apegl");
  await input.fill("apeglm");
  const agentRow = dialog.getByRole("option", { name: /apeglm-reviewer/ });
  await agentRow.waitFor();
  assert.ok(
    (await dialog.locator('[data-slot="palette-section-header"]').allInnerTexts()).some((h) => /agent/i.test(h)),
    "expected agents header",
  );
  assert.equal(await dialog.getByText("unrelated-writer").count(), 0, "non-matching agent should be filtered out");
  await agentRow.click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /apeglm-reviewer/ }).waitFor();
  await page.unroute(`${origin}/api/v1/storage/agents?*`);
  // The selection closed the palette; reopen it for the filter steps.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();

  // 5. Clear query, press Tab to open Filter popover, toggle 'crispr' tag -> shows filter chip + filtered wiki.
  await input.fill("");
  await page.keyboard.press("Tab");
  const crisprTagBtn = page.getByRole("button", { name: "crispr", exact: true });
  await crisprTagBtn.waitFor();
  await crisprTagBtn.click();
  await page.waitForTimeout(200);
  // Capture screenshot with Filter popover open and active tag chip
  await page.screenshot({ path: "/tmp/autonomics-unified-palette-filtered.png" });
  await page.keyboard.press("Escape"); // closes popover, returns focus to palette input
  await dialog.locator('[data-slot="palette-filter-chips"]').getByText("crispr").waitFor();
  await dialog.getByText("CRISPR Off-Target Kinetics").first().waitFor();
  await dialog.getByText("Single-Cell Perturbation Assay").waitFor();
  assert.equal(
    await dialog.getByText("DESeq2 Dispersion Shrinkage Notes").count(),
    0,
    "tag filter should exclude entries without 'crispr'",
  );

  // 6. Click wiki result -> opens wiki-entry editor tab and closes palette.
  await dialog.getByText("CRISPR Off-Target Kinetics").click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /CRISPR Off-Target Kinetics/ }).waitFor();

  // 7. Ctrl+Shift+P opens directly in Commands scope; run a command ("切换底部面板").
  await page.keyboard.press("Control+Shift+P");
  await dialog.waitFor();
  await dialog.getByRole("button", { name: /命令.*显示全部/ }).waitFor();
  await dialog.locator('[data-slot="command-input"]').fill("切换底部面板");
  await dialog.getByText("切换底部面板").first().waitFor();
  await page.keyboard.press("Enter");
  await dialog.waitFor({ state: "detached" });
  await page.locator('section[data-bottom-panel]').waitFor();

  // 7b. Wiki scope: a typed name that matches nothing offers "新建词条「…」",
  // which creates the entry (POST) and opens it as a tab.
  // '#' switches the palette to wiki scope, then the name is typed after it.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill("#");
  await dialog.getByRole("button", { name: /知识库.*显示全部/ }).waitFor();
  await input.pressSequentially("Organoid Passaging");
  const createRow = dialog.getByRole("option", { name: /新建词条「Organoid Passaging」/ });
  await createRow.waitFor();
  const postedTitles = [];
  await page.route(`${origin}/api/v1/wiki/entries`, async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const body = route.request().postDataJSON();
    postedTitles.push(body.title);
    const id = `wiki-new-${postedTitles.length}`;
    WIKI_ENTRIES.push({ id, title: body.title, alias: [], tags: [], mtime: 1, content: body.content });
    return route.fulfill({ json: { id, title: body.title } });
  });
  await createRow.click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /Organoid Passaging/ }).waitFor();
  assert.deepEqual(postedTitles, ["Organoid Passaging"], "create row should POST the typed title");

  // 7c. The static "新建词条" command creates an untitled entry and opens it.
  await page.keyboard.press("Control+Shift+P");
  await dialog.waitFor();
  await dialog.locator('[data-slot="command-input"]').fill("新建词条");
  await dialog.getByRole("option", { name: /新建词条/ }).waitFor();
  await page.keyboard.press("Enter");
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /未命名词条/ }).waitFor();
  assert.deepEqual(postedTitles.slice(1).map((title) => title.startsWith("未命名词条")), [true], "static command should create an untitled entry");

  // 8. Wiki sidebar search button opens unified palette scoped to Wiki.
  await page.getByRole("button", { name: "知识库", exact: true }).click();
  await page.getByRole("button", { name: "检索(Ctrl+K)", exact: true }).click();
  await dialog.waitFor();
  await dialog.getByRole("button", { name: /知识库.*显示全部/ }).waitFor();

  // Switch to light mode and screenshot to verify light-mode contrast!
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  await page.evaluate(() => document.documentElement.classList.remove("dark"));
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await dialog.getByText("CRISPR Off-Target Kinetics").first().waitFor();
  await page.waitForTimeout(200);
  await page.screenshot({ path: "/tmp/autonomics-unified-palette-light.png" });

  // 9. Ctrl+1 quick-jumps to the first open tab.
  await page.keyboard.press("Control+1");
  await dialog.waitFor({ state: "detached" });

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join("; ")}`);
  console.log("PASS: unified Ctrl+K Orca-style command palette verified");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}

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

// Local library records behind `POST /bib/search/v2`. Like the real index, a
// term matches whole tokens only, so `gut microb` finds nothing while the last
// word is still being typed.
const ARTICLES = [
  {
    id: "art-1",
    title: "Gut Microbiome Signatures in Cardiovascular Disease",
    authors: [{ fore_name: "Wei", last_name: "Zhang" }, { fore_name: "Ana", last_name: "Silva" }],
    year: 2024,
    journal: "Nature Medicine",
    keywords: ["microbiota"],
    fulltext: "metabolites derived from the gut microbiota",
    snippet: "…interplay between gut microbiota and metabolites…",
  },
  {
    id: "art-2",
    title: "Gut Barrier Dysfunction and Inflammation",
    authors: [{ fore_name: "Min", last_name: "Lee" }],
    year: 2021,
    journal: "Gut",
    keywords: [],
    fulltext: "",
    snippet: "",
  },
  {
    id: "art-3",
    title: "Stress-sensitive neural circuits shape the gut microbiome",
    authors: [{ fore_name: "Soo", last_name: "Kim" }],
    year: 2026,
    journal: "Cell",
    keywords: [],
    fulltext: "",
    snippet: "",
  },
  {
    id: "art-4",
    title: "Organoid Passaging Protocols",
    authors: [{ fore_name: "Iris", last_name: "Park" }],
    year: 2023,
    journal: "Nature Protocols",
    keywords: ["organoid"],
    fulltext: "",
    snippet: "",
  },
];
const ACP_SESSIONS = [
  {
    id: "sess-1",
    harness_id: "harness-1",
    harness_name: "Claude Code",
    title: "Refactor transcript pipeline",
    cwd: "/work/transcript-run",
    workspace_id: "ws-1",
    additional_dirs: [],
    permission_mode: "ask",
    attach_mcp: true,
    mcp_access: "read_only",
    mcp_attached: true,
    status: "running",
    live: true,
    pending_permissions_count: 0,
    created_at: 1700000200,
    updated_at: 1700000300,
  },
];
const ACP_WORKSPACES = [
  {
    id: "ws-1",
    name: "Autonomics GUI",
    slug: "autonomics-gui",
    kind: "managed",
    root_path: "/work/autonomics-gui",
    mounts: [],
    permission_mode: "ask",
    mcp_access: "read_only",
    tags: ["palette-ws"],
    pinned: true,
    archived: false,
    created_at: 1700000100,
    updated_at: 1700000200,
    session_count: 1,
  },
];
const ACP_HARNESSES = [
  {
    id: "harness-1",
    name: "Claude Code",
    preset: "claude",
    command: "claude-acp-binary",
    args: ["--stdio"],
    env: {},
    env_remove: [],
    permission_mode: "ask",
    attach_mcp: true,
    mcp_access: "read_only",
    enabled: true,
    created_at: 1700000000,
    updated_at: 1700000100,
  },
];
const wordsOf = (text) => new Set(text.toLowerCase().split(/[^a-z0-9]+/));
const queryTerms = (expression) => {
  if (!expression) return [];
  if (expression.op === "term" || expression.op === "phrase") return [expression.value.toLowerCase()];
  return expression.clauses.flatMap(queryTerms);
};
const sharedCell = {
  id: "cell-shared",
  title: "Shared electrophoresis notes",
  kind: "md",
  position: 0,
  body: "Independent cell preview.",
  markdown: "Independent cell preview.",
};
const structuredCells = [
  { id: "cell-plan", title: "Standalone plan editor", kind: "plan", position: 0, markdown: "",
    body: { steps: [{ title: "First step", targets: [] }], notes: "" } },
  { id: "cell-quiz", title: "Standalone quiz editor", kind: "quiz", position: 0, markdown: "",
    body: { _id: "quiz-1", type: "A1", question: "Original question", options: [{ oid: "A", text: "An option" }], answer: "A" } },
  { id: "cell-image", title: "Standalone image editor", kind: "image", position: 0, markdown: "",
    body: { entry_id: "", attachment_id: "", filename: "" } },
];
const cellReferences = [];

const bibSearchRequests = [];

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
    if (path === "/wiki/cells") {
      const term = (url.searchParams.get("q") ?? "").toLowerCase();
      const matches = sharedCell.title.toLowerCase().includes(term) || sharedCell.body.toLowerCase().includes(term);
      const structured = structuredCells.filter((cell) => cell.title.toLowerCase().includes(term));
      return route.fulfill({ json: [...(matches ? [{ ...sharedCell, preview: sharedCell.body }] : []), ...structured] });
    }
    if (path === `/wiki/cells/${sharedCell.id}`) {
      if (route.request().method() === "PATCH") sharedCell.title = route.request().postDataJSON().title;
      if (route.request().method() === "PUT") {
        const edit = route.request().postDataJSON();
        assert.equal(edit.kind, "md");
        assert.equal(edit.expected_body, "Independent cell preview.");
        sharedCell.body = edit.body;
        sharedCell.markdown = edit.body;
      }
      const references = WIKI_ENTRIES.filter((entry) => cellReferences.includes(entry.id))
        .map((entry) => ({ entry_id: entry.id, title: entry.title, stored: false, recycled: false }));
      return route.fulfill({ json: { ...sharedCell, references } });
    }
    const structuredCell = structuredCells.find((cell) => path === `/wiki/cells/${cell.id}`);
    if (structuredCell) {
      if (route.request().method() === "PUT") {
        const edit = route.request().postDataJSON();
        assert.equal(edit.kind, structuredCell.kind);
        assert.deepEqual(edit.expected_body, structuredCell.body);
        structuredCell.body = edit.body;
      }
      return route.fulfill({ json: { ...structuredCell, references: [] } });
    }
    if (path === "/wiki/artifacts") return route.fulfill({ json: { artifacts: [] } });
    if (path.endsWith(`/cell-references/${sharedCell.id}`)) {
      cellReferences.push(path.split("/")[3]);
      assert.equal(route.request().method(), "PUT");
      return route.fulfill({ status: 204 });
    }
    if (path === "/wiki/entries") {
      const title = url.searchParams.get("title");
      if (title !== null) {
        return route.fulfill({ json: { entries: WIKI_ENTRIES.filter((entry) => entry.title === title) } });
      }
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
    if (path === "/wiki/entries/wiki-1/attachments" && route.request().method() === "POST") {
      return route.fulfill({ json: { attachment_id: "image-1", filename: "figure.png" } });
    }
    if (path.startsWith("/wiki/entries/") && path.endsWith("/attachments")) {
      return route.fulfill({ json: { attachments: [] } });
    }
    if (path.startsWith("/wiki/entries/")) {
      const id = path.split("/")[3];
      const entry = WIKI_ENTRIES.find((e) => e.id === id);
      if (entry) return route.fulfill({ json: entry });
    }
    if (path === "/bib/search/v2" && route.request().method() === "POST") {
      const body = route.request().postDataJSON();
      bibSearchRequests.push(body);
      const terms = queryTerms(body.expression);
      // An empty default_fields list means every field, attachment text included.
      const fulltext = (body.default_fields ?? []).length === 0;
      const metadata = (a) => [a.title, ...a.authors.map((x) => x.last_name), a.journal, ...a.keywords].join(" ");
      const found = ARTICLES.filter((a) =>
        terms.every((term) => wordsOf(metadata(a)).has(term) || (fulltext && a.fulltext.includes(term)))
      );
      const sorted = body.sort === "newest" ? [...found].sort((a, b) => b.year - a.year) : found;
      const hits = sorted.map((a) => {
        const titleTerms = terms.filter((term) => wordsOf(a.title).has(term));
        const fromTitle = terms.length === 0 || titleTerms.length === terms.length;
        const snippet = fromTitle ? a.title : a.snippet;
        const term = fromTitle ? titleTerms[0] : terms.find((t) => snippet.toLowerCase().includes(t));
        const start = term ? snippet.toLowerCase().indexOf(term) : -1;
        return {
          article_id: a.id,
          title: a.title,
          score: 1,
          snippet,
          matched_field: fromTitle ? "title" : "abstract",
          highlight_ranges: start >= 0 ? [{ start, end: start + term.length }] : [],
        };
      });
      return route.fulfill({
        json: {
          hits,
          articles: sorted.map(({ fulltext: _fulltext, snippet: _snippet, ...article }) => article),
          total: hits.length,
          index_generation: "g1",
          attachment_summaries: Object.fromEntries(
            sorted.map((a) => [a.id, { pdf: a.id === "art-1", count: 1 }])
          ),
        },
      });
    }
    if (path === "/acp/sessions/sess-1/mcp") {
      return route.fulfill({ json: { servers: [] } });
    }
    if (path === "/acp/sessions/sess-1") {
      return route.fulfill({
        json: {
          ...ACP_SESSIONS[0],
          pending_permissions: [],
          plan: [],
          stderr: [],
          events: [],
          available_commands: [],
          config_options: [],
        },
      });
    }
    if (path.startsWith("/acp/workspaces/") && path.endsWith("/outputs")) {
      return route.fulfill({ json: { workspace_id: "ws-1", entries: [], truncated: false } });
    }
    if (path.startsWith("/acp/workspaces/") && path.endsWith("/git/diff")) {
      return route.fulfill({ json: { branch: null, head_short: "", dirty_count: 0, files: [] } });
    }
    if (path.startsWith("/acp/workspaces/") && path.endsWith("/git")) {
      return route.fulfill({
        json: { repo_root: "", branch: null, head_short: "", dirty_count: 0, ahead: null, behind: null, is_worktree: false },
      });
    }
    if (path.startsWith("/acp/workspaces/") && path.endsWith("/files")) {
      return route.fulfill({ json: [] });
    }
    const defaults = {
      "/bib/collections": { collections: [] },
      "/bib/articles": { articles: [], total: 0 },
      "/bib/health": { article_count: 0 },
      "/bib/search/status": { engine: "legacy" },
      "/acp/presets": [],
      "/acp/sessions": ACP_SESSIONS,
      "/acp/workspaces": ACP_WORKSPACES,
      "/acp/harnesses": ACP_HARNESSES,
      "/acp/runners": [],
      "/model-config": { providers: [], models: [], groups: [], active_model: null },
      "/embedding-config": {
        enabled: true,
        base_url: "http://127.0.0.1:11434",
        model: "qwen3-embedding:0.6b",
        batch_size: 32,
        timeout_secs: 30,
      },
      // The status bar reads usage preferences; `{}` crashes it before Ctrl+K.
      "/acp/usage": {
        preferences: { status_bar_mode: "compact", pinned_providers: [], enabled_providers: {} },
        providers: {},
      },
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

  // 4c. The local library is a fifth source (`POST /bib/search/v2`). With no
  // query the section lists the newest publications, capped with "see more".
  const litRow = (title) => dialog.getByRole("option", { name: new RegExp(title) });
  await dialog.getByText("最新文献").waitFor();
  const newest = litRow("Stress-sensitive neural circuits");
  await newest.waitFor();
  assert.ok(
    await newest.evaluate(
      (el, older) => Boolean(el.compareDocumentPosition(older) & Node.DOCUMENT_POSITION_FOLLOWING),
      await litRow("Gut Microbiome Signatures").elementHandle(),
    ),
    "newest literature should list 2026 before 2024",
  );
  assert.equal(await litRow("Gut Barrier Dysfunction").count(), 0, "all scope caps newest literature at 3");
  await dialog.getByText("还有 1 篇文献").waitFor();
  {
    const last = bibSearchRequests.at(-1);
    assert.equal(last.expression, null, "empty query sends no expression");
    assert.equal(last.sort, "newest");
    assert.equal(last.mode, "lexical");
    assert.ok(last.default_fields.includes("title"), `expected metadata fields, got ${last.default_fields}`);
  }

  // 4d. Typing '/' switches to the Literature scope chip; Backspace restores All.
  await input.fill("/");
  await dialog.getByRole("button", { name: /文献.*显示全部/ }).waitFor();
  assert.equal(
    await dialog.locator('[data-slot="palette-section-header"]').filter({ hasText: "知识库" }).count(),
    0,
    "literature scope should hide wiki section",
  );
  await page.keyboard.press("Backspace");
  await dialog.getByRole("button", { name: /文献.*显示全部/ }).waitFor({ state: "detached" });

  // 4e. A typed query ranks library records by relevance. A match outside the
  // title shows the server snippet; a record with a PDF gets a badge.
  // Results from the previous query stay visible during the debounce, so wait
  // for the request itself rather than for a row that may already be on screen.
  const nextBibSearch = () =>
    page.waitForResponse(
      (response) => response.url().includes("/bib/search/v2") && response.request().method() === "POST",
    );
  await input.fill("/");
  const gutSearched = nextBibSearch();
  await input.fill("gut");
  await gutSearched;
  await page.waitForTimeout(50);
  const microbiome = litRow("Gut Microbiome Signatures");
  await microbiome.waitFor();
  await litRow("Gut Barrier Dysfunction").waitFor();
  assert.equal(await litRow("Organoid Passaging").count(), 0, "non-matching article should be filtered out");
  await microbiome.getByText("PDF", { exact: true }).waitFor();
  await microbiome.getByText(/Zhang et al\./).waitFor();
  assert.equal(
    await litRow("Gut Barrier Dysfunction").getByText("PDF", { exact: true }).count(),
    0,
    "article without PDF should have no badge",
  );
  {
    const last = bibSearchRequests.at(-1);
    assert.deepEqual(last.expression, { op: "term", value: "gut", field: null });
    assert.equal(last.sort, "relevance");
    assert.equal(last.include_facets, false);
  }

  // 4f. Tokens are sent as bare terms, never parsed as query syntax.
  await input.fill('gut (year:2021');
  await dialog.getByText("没有匹配的文献").waitFor();
  assert.deepEqual(
    bibSearchRequests.filter((r) => queryTerms(r.expression).includes("(year:2021")).at(-1).expression,
    { op: "and", clauses: [
      { op: "term", value: "gut", field: null },
      { op: "term", value: "(year:2021", field: null },
    ] },
    "parens and field prefixes should be searched literally",
  );

  // 4g. A word still being typed matches nothing as a whole token, so
  // `gut microb` reruns without the last token and filters it as a substring.
  await input.fill("gut");
  await litRow("Gut Barrier Dysfunction").waitFor();
  const requestsBefore = bibSearchRequests.length;
  await input.fill("gut microb");
  await litRow("Gut Barrier Dysfunction").waitFor({ state: "detached" });
  await page.waitForTimeout(400);
  assert.equal(await microbiome.count(), 1, "fallback should keep titles containing the partial word");
  assert.equal(await litRow("Stress-sensitive neural circuits").count(), 1);
  assert.equal(bibSearchRequests.length - requestsBefore, 2, "fallback should issue exactly one extra request");
  assert.deepEqual(queryTerms(bibSearchRequests.at(-2).expression), ["gut", "microb"]);
  assert.deepEqual(queryTerms(bibSearchRequests.at(-1).expression), ["gut"]);

  // 4h. The Filter popover widens the literature search to attachment text.
  await page.keyboard.press("Tab");
  const fulltextSwitch = page.getByRole("switch", { name: "文献：全文与批注" });
  await fulltextSwitch.waitFor();
  await fulltextSwitch.click();
  await page.keyboard.press("Escape");
  const metabolitesSearched = nextBibSearch();
  await input.fill("metabolites");
  await metabolitesSearched;
  {
    const last = bibSearchRequests.at(-1);
    assert.deepEqual(last.default_fields, [], "full-text switch should drop the metadata field restriction");
  }
  // The snippet carries the server's highlight around the matched word.
  const snippet = microbiome.getByText("…interplay between gut microbiota and metabolites…").first();
  await snippet.waitFor();
  assert.ok(
    await snippet.locator("span").filter({ hasText: /^metabolites$/ }).count() > 0,
    "matched word in the snippet should be wrapped in a highlight span",
  );
  await page.keyboard.press("Tab");
  await fulltextSwitch.click();
  await page.keyboard.press("Escape");
  await input.fill("");
  await newest.waitFor();
  // Step 5 expects a fresh palette in the All scope.
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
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
  assert.equal(
    await dialog.locator('[data-slot="palette-section-header"]').filter({ hasText: "文献" }).count(),
    0,
    "wiki tag filter should hide the literature section in all scope",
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

  // Search by cell body, open the cell, then rename it and reference it from two entries.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill("Independent cell preview");
  await dialog.getByRole("option", { name: /Shared electrophoresis notes/ }).click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /Shared electrophoresis notes/ }).waitFor();
  await page.getByText("Independent cell preview.", { exact: true }).waitFor();

  await page.getByRole("textbox", { name: "卡片标题" }).fill("Shared method notes");
  await page.getByRole("button", { name: "保存标题" }).click();
  await page.getByRole("tab", { name: /Shared method notes/ }).waitFor();

  for (const entry of WIKI_ENTRIES.slice(0, 2)) {
    await page.getByRole("textbox", { name: "词条完整标题" }).fill(entry.title);
    await page.getByRole("button", { name: "添加引用" }).click();
    await page.getByText(`已将卡片添加到「${entry.title}」`).waitFor();
  }
  assert.deepEqual(cellReferences, ["wiki-1", "wiki-2"]);
  const references = page.getByRole("heading", { name: "引用此卡片的词条" }).locator("..");
  for (const entry of WIKI_ENTRIES.slice(0, 2)) {
    await references.getByRole("button", { name: entry.title, exact: true }).waitFor();
  }
  await page.getByRole("button", { name: "编辑正文", exact: true }).click();
  await page.getByRole("textbox", { name: "正文", exact: true }).fill("Edited standalone cell.");
  await page.getByRole("button", { name: "保存正文", exact: true }).click();
  await page.getByText("Edited standalone cell.", { exact: true }).waitFor();
  await references.getByRole("button", { name: WIKI_ENTRIES[0].title, exact: true }).click();
  await page.getByRole("tab", { name: new RegExp(WIKI_ENTRIES[0].title) }).waitFor();

  for (const [cell, field, value] of [
    [structuredCells[0], "步骤 1", "Updated first step"],
    [structuredCells[1], "题干", "Updated question"],
  ]) {
    await page.keyboard.press("Control+k");
    await dialog.waitFor();
    await input.fill(cell.title);
    await dialog.getByRole("option", { name: new RegExp(cell.title) }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByRole("button", { name: "编辑正文", exact: true }).click();
    await page.getByRole("textbox", { name: field, exact: true }).fill(value);
    assert.equal(await page.getByRole("textbox", { name: "题目 JSON" }).count(), 0);
    await page.getByRole("button", { name: "保存 cell", exact: true }).click();
    await page.getByText(value, { exact: true }).waitFor();
  }
  assert.equal(structuredCells[0].body.steps[0].title, "Updated first step");
  assert.equal(structuredCells[1].body.question, "Updated question");

  const imageCell = structuredCells[2];
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill(imageCell.title);
  await dialog.getByRole("option", { name: new RegExp(imageCell.title) }).click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("button", { name: "编辑正文", exact: true }).click();
  await page.getByRole("textbox", { name: "用于保存附件的词条完整标题" }).fill(WIKI_ENTRIES[0].title);
  await page.getByRole("button", { name: "继续编辑", exact: true }).click();
  await page.getByLabel("上传图片").setInputFiles({
    name: "figure.png",
    mimeType: "image/png",
    buffer: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jX1sAAAAASUVORK5CYII=", "base64"),
  });
  await page.getByRole("textbox", { name: "图片名称" }).waitFor();
  await page.getByRole("button", { name: "保存 cell", exact: true }).click();
  await page.getByRole("button", { name: "编辑正文", exact: true }).waitFor();
  assert.deepEqual(imageCell.body, { entry_id: "wiki-1", attachment_id: "image-1", filename: "figure.png" });

  console.log("PASS: standalone wiki cell search, editing and references verified");

  // 9b. ':' opens the ACP scope, searching sessions, workspaces, and harnesses.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill(":");
  await dialog.getByRole("button", { name: /ACP.*显示全部/ }).waitFor();
  await dialog.getByRole("option", { name: /Refactor transcript pipeline/ }).waitFor();
  await dialog.getByRole("option", { name: /Autonomics GUI.*工作区/ }).waitFor();
  await dialog.getByRole("option", { name: /Claude Code.*Harness/ }).waitFor();
  await input.fill("Refactor");
  const sessionRow = dialog.getByRole("option", { name: /Refactor transcript pipeline/ });
  await sessionRow.waitFor();
  await sessionRow.click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /Refactor transcript pipeline/ }).waitFor();
  await page.locator('[data-acp-session="sess-1"]').waitFor();

  // Selecting a workspace focuses it in the ACP workspace tab's inspector.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill(":");
  await input.fill("palette-ws");
  const workspaceRow = dialog.getByRole("option", { name: /Autonomics GUI/ });
  await workspaceRow.waitFor();
  await workspaceRow.click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /外部 ACP/ }).waitFor();
  await page.locator('[data-testid="acp-workspace-panel"]').getByText("Autonomics GUI").waitFor();

  // Selecting a harness opens its configuration tab.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill(":");
  await input.fill("claude-acp-binary");
  const harnessRow = dialog.getByRole("option", { name: /Claude Code/ });
  await harnessRow.waitFor();
  await harnessRow.click();
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /设置/ }).waitFor();

  // 10. Selecting a library record opens (or focuses) the library tab on it and
  // closes the palette. Last, because the library moves focus to the record
  // once it loads, which would dismiss the Filter popover of an earlier step.
  await page.keyboard.press("Control+k");
  await dialog.waitFor();
  await input.fill("/");
  await input.fill("Gut Microbiome Signatures");
  await dialog.getByRole("option", { name: /Gut Microbiome Signatures/ }).press("Enter");
  await dialog.waitFor({ state: "detached" });
  await page.getByRole("tab", { name: /文献与证据/ }).waitFor();

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join("; ")}`);
  console.log("PASS: unified Ctrl+K Orca-style command palette verified");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}

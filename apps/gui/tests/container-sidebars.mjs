// End-to-end verification of independent per-container sidebars:
// - No global unified workbench sidebar or secondary sidebar.
// - Each container (Library, Manuscripts, Subscriptions, Wiki, Wiki Entry,
//   VFS, VFS File, Agent, ACP, ACP Session) independently manages its own
//   collapsible sidebar, responding to both its own toggle button and Ctrl+B.
// - Bottom panel renders only global Events & Notices; manuscript build log
//   lives inside the Manuscripts container.
// - Mobile viewport exposes ActivityBar horizontally without overflow and
//   container sidebars open as dismissible overlay drawers.

import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

const origin = "http://127.0.0.1:1455";
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1455", "--strictPort", "--bypass-lock"],
  { stdio: ["ignore", "pipe", "pipe"] },
);
let output = "";
let browser;
server.stdout.on("data", (chunk) => { output += chunk; });
server.stderr.on("data", (chunk) => { output += chunk; });

try {
  for (let n = 0; !output.includes(origin); n++) {
    if (server.exitCode !== null || n > 200) throw new Error(output);
    await new Promise((r) => setTimeout(r, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      ["/usr/bin/chromium", "/opt/google/chrome/chrome"].find(existsSync),
    args: ["--no-sandbox"],
  });

  const page = await browser.newPage({
    locale: "en-US",
    viewport: { width: 1440, height: 950 },
  });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on("pageerror", (error) => {
    errors.push(error.message);
    console.error("PAGE ERROR:", error.stack || error.message);
  });

  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/events", () => new Promise(() => {}));
  await page.route("**/api/v1/**", (route) => {
    const url = new URL(route.request().url());
    const path = url.pathname.replace("/api/v1", "");
    if (path === "/state") {
      return route.fulfill({
        json: {
          last_seq: 0,
          agents: [{ path: "/root/alpha", agent_id: "a1", status: "Idle", model: "openai:gpt-5" }],
          contexts: { "/root/alpha": { id: "ctx-1" } },
          display_settings: {},
        },
      });
    }
    if (path === "/storage/agents") return route.fulfill({ json: [] });
    if (path === "/agents/root/alpha/history" || path === "/agents/root/alpha/sessions") {
      return route.fulfill({ json: [] });
    }
    if (path === "/agents/root/alpha/effort") return route.fulfill({ json: { effort: null } });
    if (path === "/bib/collections") {
      return route.fulfill({ json: { collections: [{ id: "c1", name: "Core Papers", article_ids: [] }] } });
    }
    if (path === "/bib/articles") return route.fulfill({ json: { articles: [], total: 0 } });
    if (path === "/bib/health") return route.fulfill({ json: { article_count: 0 } });
    if (path === "/bib/search/status") return route.fulfill({ json: { engine: "legacy" } });
    if (path === "/bib/manuscripts") {
      return route.fulfill({
        json: [
          {
            id: "m1",
            title: "Cell Atlas Draft",
            main_file: "main.tex",
            article_ids: [],
            created_at: "2026-12-01",
            updated_at: "2026-12-01",
          },
        ],
      });
    }
    if (path === "/bib/manuscripts/m1") {
      return route.fulfill({
        json: {
          project: { id: "m1", title: "Cell Atlas Draft", main_file: "main.tex", article_ids: [], created_at: "2026-12-01", updated_at: "2026-12-01" },
          files: [{ path: "main.tex", content: "\\section{Intro}\nHello", revision: 1 }],
          assets: [],
        },
      });
    }
    if (path === "/bib/manuscripts/m1/builds/latest") {
      return route.fulfill({
        json: { id: "b1", main_file: "main.tex", status: "failed", log: "! Undefined control sequence", diagnostics: [], source_revisions: {} },
      });
    }
    if (path === "/bib/rss/feeds") {
      return route.fulfill({
        json: {
          feeds: [{ id: "f1", version: 1, spec: { name: "Nature Feed", url: "https://example.org/rss", enabled: true, interval_seconds: 3600, max_items_per_feed: 500 }, unread_count: 0, item_count: 0, last_success_ms: null, next_due_ms: null }],
        },
      });
    }
    if (path === "/bib/rss/items") return route.fulfill({ json: { items: [], next: null } });
    if (path === "/bib/rss/status") return route.fulfill({ json: { scheduler: { running: true, active_checks: 0, last_error: null } } });
    if (path === "/wiki/entries") {
      return route.fulfill({
        json: { entries: [{ id: "w1", title: "Spatial Transcriptomics", mtime: 1700000000, tags: ["bio"] }] },
      });
    }
    if (path === "/wiki/entries/w1") {
      return route.fulfill({
        json: { id: "w1", title: "Spatial Transcriptomics", alias: [], tags: ["bio"], content: "# Spatial Transcriptomics\nNotes", mtime: 1700000000 },
      });
    }
    if (path === "/wiki/entries/w1/links") return route.fulfill({ json: { outgoing: [], incoming: [] } });
    if (path === "/wiki/entries/w1/mentions") return route.fulfill({ json: { mentions: [] } });
    if (path === "/wiki/entries/w1/versions") return route.fulfill({ json: { versions: [] } });
    if (path === "/vfs/mounts") return route.fulfill({ json: { mounts: [] } });
    if (path === "/vfs/list") {
      return route.fulfill({
        json: {
          path: "/",
          entries: [{ path: "/readme.md", name: "readme.md", is_dir: false, size: 12 }],
          returned: 1,
          truncated: false,
        },
      });
    }
    if (path === "/vfs/text") {
      return route.fulfill({ json: { contents: "# Hello VFS", size: 11, truncated: false } });
    }
    if (path === "/acp/presets") return route.fulfill({ json: [] });
    if (path === "/acp/harnesses") return route.fulfill({ json: [] });
    if (path === "/acp/usage") {
      return route.fulfill({
        json: {
          providers: {}, credentials: {}, refreshing: false,
          preferences: { enabled_providers: {}, pinned_providers: [], percentage_display: "used", status_bar_mode: "off", status_bar_windows: {}, poll_interval_secs: 60 },
        },
      });
    }
    if (path === "/acp/sessions") {
      return route.fulfill({
        json: [{ id: "s1", harness_id: "h1", harness_name: "Claude", title: "Analysis Run", cwd: "/tmp", status: "idle", live: false, pending_permissions_count: 0, created_at: "2026-12-01", updated_at: "2026-12-01" }],
      });
    }
    if (path === "/acp/sessions/s1") {
      return route.fulfill({
        json: { id: "s1", harness_id: "h1", harness_name: "Claude", title: "Analysis Run", cwd: "/tmp", additional_dirs: [], permission_mode: "ask", attach_mcp: true, mcp_attached: true, status: "idle", live: false, pending_permissions_count: 0, pending_permissions: [], plan: [], stderr: [], events: [], available_commands: [], config_options: [], created_at: 1700000000, updated_at: 1700000000 },
      });
    }
    if (path === "/acp/sessions/s1/mcp") {
      return route.fulfill({ json: { servers: [], restart_recommended: false } });
    }
    return route.fulfill({ json: {} });
  });

  await page.goto(origin);
  await page.locator("main[data-workbench]").waitFor();

  // 1. No global unified sidebar or secondary sidebar exists.
  assert.equal(await page.locator('[data-slot="workbench-sidebar"]').count(), 0);
  assert.equal(await page.locator("[data-secondary-sidebar]").count(), 0);

  const rail = page.getByRole("navigation", { name: "Workbench activity bar" });

  // 2. Bibliography Library owns its own collapsible sidebar + Ctrl+B.
  await rail.getByRole("button", { name: "Bibliography", exact: true }).click();
  await page.locator("aside[data-container-sidebar]:visible").getByText("Core Papers", { exact: true }).waitFor();
  await page.keyboard.press("Control+b");
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);
  await page.keyboard.press("Control+b");
  await page.locator("aside[data-container-sidebar]:visible").getByText("Core Papers", { exact: true }).waitFor();

  // 3. Manuscripts owns its own collapsible sidebar AND internal build log panel.
  await rail.getByRole("button", { name: "Manuscripts", exact: true }).click();
  await page.getByRole("button", { name: /Cell Atlas Draft/ }).click();
  await page.locator(".manuscript-workspace aside[data-container-sidebar]").waitFor({ state: "visible" });
  await page.keyboard.press("Control+b");
  await page.locator(".manuscript-workspace aside[data-container-sidebar]").waitFor({ state: "detached" });
  await page.keyboard.press("Control+b");
  await page.locator(".manuscript-workspace aside[data-container-sidebar]").waitFor({ state: "visible" });
  await page.locator(".manuscript-source").getByRole("button", { name: "Manuscript actions" }).click();
  await page.getByRole("menuitem", { name: /Build log/i }).click();
  await page.locator(".manuscript-activity").getByText("! Undefined control sequence").waitFor();

  // 4. Wiki workspace has its sidebar open by default; wiki-entry tab toggles its own sidebar on demand.
  await rail.getByRole("button", { name: "Knowledge base", exact: true }).click();
  const wikiSidebar = page.locator("aside[data-container-sidebar]:visible");
  await wikiSidebar.getByText("Spatial Transcriptomics", { exact: true }).waitFor();
  await wikiSidebar.getByRole("button", { name: "Spatial Transcriptomics" }).click();
  await page.locator('[data-editor-group] [role="tab"]', { hasText: "Spatial Transcriptomics" }).waitFor();
  // Entry tab starts with its sidebar collapsed for full reading/editing width.
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);
  await page.keyboard.press("Control+b");
  await page.locator("aside[data-container-sidebar]:visible").getByText("Spatial Transcriptomics", { exact: true }).waitFor();

  // 5. VFS workspace has its sidebar open; vfs-file tab toggles its own sidebar on demand.
  await rail.getByRole("button", { name: "VFS files", exact: true }).click();
  await page.locator("[data-vfs-sidebar]:visible [data-vfs-path='/readme.md']").click();
  await page.locator("[data-vfs-editor='/readme.md']").waitFor();
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);
  await page.keyboard.press("Control+b");
  await page.locator("aside[data-container-sidebar]:visible [data-vfs-path='/readme.md']").waitFor();

  // 6. Agent tab starts with sidebar collapsed; toggles via Ctrl+B and ActivityBar repeat click.
  await rail.getByRole("button", { name: "Agent", exact: true }).click();
  await page.locator('[data-agent-workspace="/root/alpha"]').waitFor();
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);
  await page.keyboard.press("Control+b");
  await page.locator("aside[data-container-sidebar]:visible #agent-sidebar-list").waitFor();
  await rail.getByRole("button", { name: "Agent", exact: true }).click();
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);

  // 7. ACP workspace has its sidebar open; opening a session keeps the sidebar
  //    open, and the session tab still toggles it on demand. Session settings
  //    dock in a right-hand sidebar of their own.
  await rail.getByRole("button", { name: "External ACP", exact: true }).click();
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.locator("aside[data-container-sidebar]:visible").getByText("Analysis Run").click();
  await page.locator('[data-acp-session="s1"]').waitFor();
  await page.locator('aside[data-container-sidebar][data-sidebar-side="right"]:visible').getByRole("tab", { name: "Session settings" }).waitFor();
  await page.keyboard.press("Control+b");
  assert.equal(await page.locator('aside[data-container-sidebar][data-sidebar-side="left"]:visible').count(), 0);
  await page.keyboard.press("Control+b");
  await page.locator('aside[data-container-sidebar][data-sidebar-side="left"]:visible [data-acp-sidebar-tab="list"]').waitFor();

  // 8. Bottom panel has only Events & Notices (no view-location menus).
  await page.keyboard.press("Control+j");
  const bottomTabs = await page.locator("section[data-bottom-panel] [role='tab']").allTextContents();
  assert.deepEqual(bottomTabs, ["Events", "Notices"]);

  // 9. Split-pane narrow container on a wide desktop viewport switches to drawer mode
  //    based on container width (not viewport width), without squishing main content.
  await page.evaluate(async () => {
    const store = await import("/src/app/workbench/workbench-store.ts");
    store.splitEditor();
  });
  // Wait for split layout to settle so the narrow ACP session pane (< 720px) switches to drawer mode
  // and auto-collapses on push -> drawer crossing.
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-acp-session="s1"]')?.closest("[data-sidebar-mode]");
    return el?.getAttribute("data-sidebar-mode") === "drawer";
  });
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0, "auto-collapsed on push -> drawer crossing");
  const contentWidthBefore = await page.locator('[data-acp-session="s1"]').evaluate((el) => el.getBoundingClientRect().width);
  await page.keyboard.press("Control+b");
  const drawerAside = page.locator('aside[data-container-sidebar][data-sidebar-mode="drawer"]:visible');
  await drawerAside.waitFor({ state: "visible" });
  const contentWidthAfter = await page.locator('[data-acp-session="s1"]').evaluate((el) => el.getBoundingClientRect().width);
  assert.ok(Math.abs(contentWidthAfter - contentWidthBefore) <= 1, `drawer must not squish content (${contentWidthBefore} -> ${contentWidthAfter})`);
  // Escape closes an open overlay drawer.
  await page.keyboard.press("Escape");
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);
  // Closing the split and refocusing the tab restores push mode on the wide container.
  await page.evaluate(async () => {
    const store = await import("/src/app/workbench/workbench-store.ts");
    store.closeSplit();
    const found = store.allGroups(store.getWorkbenchState().groups)
      .flatMap(([, g]) => g.editors)
      .find((e) => e.kind === "acp-session");
    if (found) store.activateEditorById(found.id);
  });
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-acp-session="s1"]')?.closest("[data-sidebar-mode]");
    return el?.getAttribute("data-sidebar-mode") === "push";
  });

  // 10. Mobile viewport: horizontal ActivityBar visible, zero overflow, overlay sidebar dismissible.
  await page.setViewportSize({ width: 390, height: 844 });
  await rail.waitFor({ state: "visible" });
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth));
  await page.keyboard.press("Control+b");
  await page.locator('aside[data-container-sidebar][data-sidebar-mode="drawer"]:visible').waitFor();
  await page.getByRole("button", { name: "Collapse side bar" }).click({ position: { x: 340, y: 200 } });
  assert.equal(await page.locator("aside[data-container-sidebar]:visible").count(), 0);

  assert.deepEqual(errors, []);
  console.log("PASS: container-sidebars.mjs (all 10 per-container push/drawer sidebar checks passed)");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}

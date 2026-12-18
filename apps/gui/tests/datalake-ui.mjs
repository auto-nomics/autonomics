// End-to-end verification of the redesigned Data Lake workbench view:
// - Single-row toolbar (never wraps search + register into stacked rows).
// - Unified empty state when the data lake has no assets.
// - Focused modal Register Asset dialog with path-to-title inference and
//   collapsible advanced options.
// - Populated master-detail list with tabbed inspector (Files, Replicas,
//   Versions & Lineage) and collapsible sidebar.

import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

const origin = "http://127.0.0.1:1457";
const screenshotDir = process.env.DATALAKE_SCREENSHOT_DIR || "";

const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1457", "--strictPort", "--bypass-lock"],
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
    locale: "zh-CN",
    viewport: { width: 1440, height: 860 },
    colorScheme: "dark",
  });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on("pageerror", (error) => {
    errors.push(error.message);
    console.error("PAGE ERROR:", error.stack || error.message);
  });
  page.on("console", (msg) => {
    if (msg.type() === "error") console.error("CONSOLE ERROR:", msg.text());
  });

  const locations = [
    {
      id: "local",
      name: "This machine",
      kind: "local",
      ssh_host: null,
      network_zone: null,
      scheduler: null,
      default_scratch_root: null,
      notes: "",
      last_reachable_at: Date.now(),
      created_at: Date.now(),
      updated_at: Date.now(),
    },
  ];
  const warehouses = [
    {
      id: "wh-default",
      location_id: "local",
      name: "Default Lake",
      slug: "default",
      storage_mode: "managed",
      root_path: "/data/lake",
      retention_secs: 604800,
    },
  ];
  const namespaces = [
    { id: "ns-default", warehouse_id: "wh-default", full_name: "default", description: "" },
  ];
  const assets = [];

  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/events", () => new Promise(() => {}));
  await page.route("**/api/v1/**", async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace("/api/v1", "");
    const method = req.method();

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
    if (path === "/acp/usage") {
      return route.fulfill({
        json: {
          preferences: { status_bar_mode: "compact", pinned_providers: [], enabled_providers: {} },
          providers: {},
        },
      });
    }
    if (path === "/datalake/locations" && method === "GET") {
      return route.fulfill({ json: { locations } });
    }
    if (path === "/datalake/warehouses" && method === "GET") {
      return route.fulfill({ json: { warehouses } });
    }
    if (path === "/datalake/warehouses/wh-default/namespaces" && method === "GET") {
      return route.fulfill({ json: { namespaces } });
    }
    if (path === "/acp/host-directories" && method === "GET") {
      const dir = url.searchParams.get("path") || "/home/me";
      const hidden = url.searchParams.get("hidden") === "true";
      const withFiles = url.searchParams.get("files") === "true";
      const tree = {
        "/home/me": [
          { name: "datasets", is_dir: true },
          { name: "notes.txt", is_dir: false },
          { name: ".config", is_dir: true },
        ],
        "/home/me/datasets": [
          { name: "cohort_2026.csv", is_dir: false },
          { name: "raw", is_dir: true },
        ],
      };
      return route.fulfill({
        json: {
          path: dir,
          parent: dir === "/" ? null : dir.split("/").slice(0, -1).join("/") || "/",
          home: "/home/me",
          truncated: false,
          entries: (tree[dir] ?? [])
            .filter((entry) => hidden || !entry.name.startsWith("."))
            .filter((entry) => withFiles || entry.is_dir)
            .map((entry) => ({
              path: `${dir === "/" ? "" : dir}/${entry.name}`,
              name: entry.name,
              is_dir: entry.is_dir,
              readable: true,
            })),
        },
      });
    }
    if (path === "/datalake/assets" && method === "GET") {
      const q = (url.searchParams.get("query") || "").toLowerCase();
      const filtered = q
        ? assets.filter((a) => a.title.toLowerCase().includes(q) || a.slug.toLowerCase().includes(q))
        : assets;
      return route.fulfill({ json: { count: filtered.length, assets: filtered } });
    }
    if (path === "/datalake/assets" && method === "POST") {
      const body = JSON.parse(req.postData() || "{}");
      const now = Date.now();
      const asset = {
        id: `asset-${assets.length + 1}`,
        warehouse_id: "wh-default",
        namespace_id: "ns-default",
        namespace: body.namespace || "default",
        slug: (body.title || "dataset").toLowerCase().replace(/\s+/g, "-"),
        title: body.title || "dataset",
        kind: body.kind || "dataset",
        format: body.format || "csv",
        description: body.description || "",
        tags: body.tags || [],
        bib_citekeys: [],
        wiki_entry_ids: [],
        latest_version: 1,
        deleted_at: null,
        logical_uri: `datalake://default/${body.namespace || "default"}/${(body.title || "dataset").toLowerCase().replace(/\s+/g, "-")}`,
        created_at: now,
        updated_at: now,
        locations: [body.location_id || "local"],
        network_zones: [],
        score: 1,
      };
      assets.push(asset);
      return route.fulfill({
        status: 201,
        json: {
          asset,
          version: {
            id: `ver-${asset.id}-1`,
            asset_id: asset.id,
            version: 1,
            entry_kind: "file",
            file_count: 1,
            total_bytes: 24576,
            profile: {},
            provenance: {},
            created_at: now,
          },
          replica: {
            id: `rep-${asset.id}-1`,
            version_id: `ver-${asset.id}-1`,
            location_id: "local",
            path: body.path,
            storage_mode: body.storage_mode || "linked",
            status: "available",
            is_primary: true,
            verified_at: now,
            created_at: now,
            location_name: "This machine",
          },
          namespace: namespaces[0],
          warehouse: warehouses[0],
          logical_uri: asset.logical_uri,
          created_asset: true,
        },
      });
    }
    if (path.startsWith("/datalake/assets/") && path.endsWith("/files")) {
      return route.fulfill({
        json: {
          headers: ["sample_id", "condition", "expression", "p_value"],
          header_sample: [
            "sample_id,condition,expression,p_value",
            "S001,treated,14.82,0.0012",
            "S002,control,6.41,0.0340",
          ],
          files: [{ path: "cohort_2026.csv", bytes: 24576 }],
        },
      });
    }
    if (path.startsWith("/datalake/assets/") && path.endsWith("/lineage")) {
      return route.fulfill({ json: { nodes: [] } });
    }
    if (path.startsWith("/datalake/assets/") && method === "GET") {
      const id = path.split("/").pop();
      const asset = assets.find((a) => a.id === id) || assets[0];
      return route.fulfill({
        json: {
          asset,
          namespace: namespaces[0],
          warehouse: warehouses[0],
          logical_uri: asset.logical_uri,
          versions: [
            {
              id: `ver-${asset.id}-1`,
              asset_id: asset.id,
              version: 1,
              entry_kind: "file",
              file_count: 1,
              total_bytes: 24576,
              profile: {},
              provenance: {},
              created_at: asset.created_at,
            },
          ],
          tags: [{ asset_id: asset.id, tag_name: "v1-paper", version_id: `ver-${asset.id}-1`, updated_at: asset.created_at }],
          replicas: [
            {
              id: `rep-${asset.id}-1`,
              version_id: `ver-${asset.id}-1`,
              location_id: "local",
              path: "/mnt/datasets/cohort_2026.csv",
              storage_mode: "linked",
              status: "available",
              is_primary: true,
              verified_at: asset.created_at,
              created_at: asset.created_at,
              location_name: "This machine",
            },
          ],
          lineage_parents: [],
          lineage_children: [],
          wiki_entries: [],
        },
      });
    }

    return route.fulfill({ json: {} });
  });

  await page.addInitScript(() => {
    localStorage.setItem("autonomics.lang", "zh");
    localStorage.setItem("autonomics.theme", "dark");
  });

  await page.goto(origin);
  // Open Data Lake via activity bar button
  const datalakeNav = page.getByRole("button", { name: /数据湖|Data Lake/i });
  await datalakeNav.click();

  const view = page.getByTestId("datalake-view");
  await view.waitFor();

  // 1. Verify unified empty state and single-row toolbar
  const registerBtn = page.getByTestId("datalake-register-toggle");
  await registerBtn.waitFor();
  const toolbarBox = await registerBtn.evaluate((el) => el.parentElement.getBoundingClientRect());
  assert.ok(toolbarBox.height <= 52, `Toolbar should stay single-row, got height ${toolbarBox.height}`);

  await page.getByText("还没有数据资产").waitFor();
  if (screenshotDir) {
    await page.screenshot({ path: `${screenshotDir}/01-empty.png` });
  }

  // 2. Open Register Asset dialog and verify auto-inference
  await registerBtn.click();
  const dialog = page.getByTestId("datalake-register-dialog");
  await dialog.waitFor();

  // Browse with the shared FileManager picker: open home, enter datasets,
  // select a CSV file, and confirm the path + inferred title are filled in.
  await dialog.getByTestId("dl-reg-path-browse").click();
  const picker = page.getByTestId("datalake-path-picker");
  await picker.waitFor();
  const pickerTree = picker.getByTestId("file-manager");
  await pickerTree.locator('[data-file-row="home/me/datasets"]').waitFor();
  assert.equal(await pickerTree.locator('[data-file-row="home/me/.config"]').count(), 0, "dot entries are hidden by default");
  await pickerTree.locator('[data-file-row="home/me/datasets"]').dblclick();
  await pickerTree.locator('[data-file-row="home/me/datasets/cohort_2026.csv"]').waitFor();
  await pickerTree.locator('[data-file-row="home/me/datasets/cohort_2026.csv"]').click();
  assert.equal(
    await picker.getByTestId("datalake-path-picker-current").textContent(),
    "/home/me/datasets/cohort_2026.csv",
  );
  await picker.getByTestId("datalake-path-picker-select").click();
  await picker.waitFor({ state: "hidden" });
  assert.equal(await dialog.locator("#dl-reg-path").inputValue(), "/home/me/datasets/cohort_2026.csv");
  assert.equal(await dialog.locator("#dl-reg-title").inputValue(), "cohort_2026");

  await dialog.locator("#dl-reg-path").fill("/mnt/datasets/cohort_2026.csv");
  const inferredTitle = await dialog.locator("#dl-reg-title").inputValue();
  assert.equal(inferredTitle, "cohort_2026");

  if (screenshotDir) {
    await page.screenshot({ path: `${screenshotDir}/02-register-dialog.png` });
  }

  await dialog.getByRole("button", { name: "注册资产" }).click();
  await dialog.waitFor({ state: "hidden" });

  // 3. Verify populated master-detail and tabbed inspector
  await page.getByTestId("datalake-asset-row").first().waitFor();
  const detail = page.getByTestId("datalake-detail");
  await detail.waitFor();
  await detail.getByText("sample_id", { exact: true }).waitFor();

  if (screenshotDir) {
    await page.screenshot({ path: `${screenshotDir}/03-detail-files.png` });
  }

  // Switch to Replicas tab
  await detail.getByRole("tab", { name: /副本/ }).click();
  await detail.getByText("/mnt/datasets/cohort_2026.csv").waitFor();
  await page.waitForTimeout(200);
  if (screenshotDir) {
    await page.screenshot({ path: `${screenshotDir}/04-detail-replicas.png` });
  }

  // Switch to Versions & Lineage tab
  await detail.getByRole("tab", { name: /版本与血缘/ }).click();
  await detail.getByText("v1-paper").waitFor();

  assert.equal(errors.length, 0, `Unexpected page errors: ${errors.join("; ")}`);
  console.log("datalake-ui: PASS");
} finally {
  if (browser) await browser.close().catch(() => {});
  server.kill("SIGTERM");
}

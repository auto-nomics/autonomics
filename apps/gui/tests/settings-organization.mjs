// Verifies the Obsidian-style settings organization:
// 1. Grouped left sidebar navigation (Options / AI & Agents / Execution & Extensions)
//    with WAI-ARIA tablist/tab roles and clean page switching.
// 2. Live search filters categories and lists matching settings & providers;
//    clicking a provider result jumps to Models and expands that provider.
// 3. Appearance toggles persist via PUT /settings and theme switching updates `html.dark`.
// 4. General language selector switches locale live; narrow viewport has no horizontal overflow.
// 5. Right content viewport scrolls cleanly when content overflows.
// Run with: node tests/settings-organization.mjs
import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

const origin = "http://127.0.0.1:1469";
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1469", "--strictPort", "--bypass-lock"],
  { stdio: ["ignore", "pipe", "pipe"] },
);

let output = "";
let browser;
const errors = [];
server.stdout.on("data", (chunk) => { output += chunk; });
server.stderr.on("data", (chunk) => { output += chunk; });

try {
  for (let i = 0; !output.includes(origin); i++) {
    if (server.exitCode !== null || i > 400) throw new Error(output);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined),
    args: ["--no-sandbox"],
  });
  const page = await browser.newPage({ viewport: { width: 1280, height: 760 } });
  page.setDefaultTimeout(15000);
  page.on("pageerror", (error) => errors.push(error.message));

  await page.addInitScript(() => {
    localStorage.setItem("autonomics.lang", "en");
    localStorage.setItem("autonomics.theme", "dark");
  });

  const settingWrites = [];
  const providers = Array.from({ length: 16 }, (_, index) => ({
    id: index + 1,
    name: index === 0 ? "anthropic" : index === 1 ? "ollama" : `provider-${index}`,
    provider_type: index === 1 ? "ollama" : "custom",
    base_url: index === 1 ? "http://127.0.0.1:11434" : "https://example.invalid",
    api_key: index === 0 ? "sk-test" : "",
  }));

  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/**", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace("/api/v1", "");
    if (path === "/events") return new Promise(() => {});
    if (path === "/state") {
      return route.fulfill({
        json: {
          last_seq: 1,
          agents: [{ path: "/root/alpha", agent_id: "a1", status: "Idle" }],
          contexts: { "/root/alpha": { id: "c1", title: "Demo", created_at: 1, last_active: 1 } },
          display_settings: {
            collapse_thinking: false,
            collapse_tool_calls: false,
            collapse_tool_results: false,
          },
        },
      });
    }
    if (path === "/model-config") {
      return route.fulfill({
        json: {
          active_model: "anthropic:claude-sonnet",
          providers,
          models: [
            {
              provider_name: "anthropic",
              model_name: "claude-sonnet",
              context_length: 200000,
              max_output_tokens: 8192,
              custom: false,
              vision_ability: true,
              supports_function_calling: true,
              supports_streaming: true,
              supports_thinking: true,
              thinking_enabled: true,
              input_token_price: 0,
              output_token_price: 0,
            },
            {
              provider_name: "ollama",
              model_name: "qwen3:8b",
              context_length: 32768,
              max_output_tokens: 8192,
              custom: true,
              vision_ability: false,
              supports_function_calling: true,
              supports_streaming: true,
              supports_thinking: true,
              thinking_enabled: true,
              input_token_price: 0,
              output_token_price: 0,
            },
          ],
          groups: [],
        },
      });
    }
    if (path === "/embedding-config") {
      return route.fulfill({
        json: {
          enabled: true,
          base_url: "http://127.0.0.1:11434",
          model: "qwen3-embedding:0.6b",
          batch_size: 32,
          timeout_secs: 30,
        },
      });
    }
    if (path === "/settings" && req.method() === "PUT") {
      settingWrites.push(req.postDataJSON());
      return route.fulfill({ json: { ok: true } });
    }
    if (path.endsWith("/config")) {
      return route.fulfill({
        json: {
          runtime: { use_memory: null, generate_memory: null, reasoning_effort: null },
          effective: { use_memory: true, generate_memory: false, reasoning_effort: null },
        },
      });
    }
    if (path === "/storage/agents") return route.fulfill({ json: [] });
    if (path === "/gateway/status") return route.fulfill({ json: { running: true } });
    if (path === "/acp/overview") return route.fulfill({ json: { harnesses: [], presets: [], sessions: [] } });
    if (path === "/acp/presets" || path === "/acp/harnesses" || path === "/acp/sessions") {
      return route.fulfill({ json: [] });
    }
    if (path === "/acp/mcp/servers") {
      return route.fulfill({ json: { servers: [], agent_files: {}, agent_problems: {} } });
    }
    if (path === "/acp/mcp/servers/discovered") return route.fulfill({ json: [] });
    if (path === "/acp/skills") {
      return route.fulfill({ json: { skills: [], sources: [], scanned_at: 0 } });
    }
    if (path === "/acp/skills/providers" || path === "/acp/skills/installed") {
      return route.fulfill({ json: [] });
    }
    return route.fulfill({ status: 404, json: { error: `not mocked: ${path}` } });
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.locator("main[data-workbench]").waitFor();
  await page.locator("nav").first().getByRole("button", { name: "Settings", exact: true }).click();

  const shell = page.locator("[data-settings-shell]");
  await shell.waitFor();

  // 1. Sidebar groups and default Models page + scroll check.
  for (const group of ["Options", "AI & Agents", "Execution & Extensions"]) {
    await shell.getByText(group, { exact: true }).waitFor();
  }
  assert.equal(await shell.getByRole("tab", { name: "Models" }).getAttribute("aria-selected"), "true");
  await shell.getByRole("heading", { name: "Providers" }).waitFor();

  // Refresh catalog uses the unified Sonner toast instead of an inline banner inside SettingsShell.
  await shell.getByRole("button", { name: "Refresh catalog" }).click();
  await page.locator("[data-sonner-toast]").filter({ hasText: "Catalog refreshed" }).waitFor();
  assert.equal(await shell.getByRole("status").count(), 0);

  const viewport = page.getByLabel("Configuration", { exact: true });
  const dims = await viewport.evaluate((el) => ({ client: el.clientHeight, scroll: el.scrollHeight }));
  assert.ok(dims.scroll > dims.client, "settings right pane should scroll when overflowing");
  await viewport.hover();
  await page.mouse.wheel(0, 400);
  await page.waitForTimeout(150);
  assert.ok((await viewport.evaluate((el) => el.scrollTop)) > 0, "mouse wheel scrolls settings pane");

  // 2. Appearance page: theme switching + display switches.
  await shell.getByRole("tab", { name: "Appearance" }).click();
  assert.equal(await shell.getByRole("tab", { name: "Appearance" }).getAttribute("aria-selected"), "true");
  await shell.getByLabel("Collapse thinking").click();
  assert.deepEqual(settingWrites, [{ key: "collapse_thinking", value: "1" }]);

  await shell.getByLabel("Color scheme").click();
  await page.getByRole("option", { name: "Light", exact: true }).click();
  assert.equal(await page.evaluate(() => document.documentElement.classList.contains("dark")), false);
  await shell.getByLabel("Color scheme").click();
  await page.getByRole("option", { name: "Dark", exact: true }).click();
  assert.equal(await page.evaluate(() => document.documentElement.classList.contains("dark")), true);

  // 3. Search across settings & providers, then click a provider result to jump and expand.
  const search = shell.locator("[data-settings-search]");
  await search.fill("Monaco");
  await shell.locator("[data-settings-search-results]").getByRole("button", { name: /Editor settings/ }).click();
  const monacoTab = shell.getByRole("tab", { name: "Monaco Editor", exact: true });
  assert.equal(await monacoTab.getAttribute("aria-selected"), "true");
  const monacoSettings = shell.locator('[data-setting-id="monaco-editor"]');
  const fontSize = monacoSettings.getByRole("spinbutton", { name: "Font size" });
  const applyMonaco = monacoSettings.getByRole("button", { name: "Apply", exact: true });
  await fontSize.fill("0");
  await applyMonaco.click();
  assert.equal(await fontSize.evaluate((input) => input.validity.rangeUnderflow), true);
  assert.equal(await page.evaluate(() => localStorage.getItem("autonomics.monaco.options")), null);
  await fontSize.fill("18");
  await monacoSettings.getByRole("button", { name: "Apply", exact: true }).click();
  await monacoSettings.getByRole("status").getByText("Settings applied").waitFor();
  assert.equal(await page.evaluate(() => JSON.parse(localStorage.getItem("autonomics.monaco.options")).fontSize), 18);
  await shell.getByRole("tab", { name: "Appearance" }).click();
  await monacoTab.click();
  assert.equal(await monacoSettings.getByRole("spinbutton", { name: "Font size" }).inputValue(), "18");

  await search.fill("qwen3:8b");
  const results = shell.locator("[data-settings-search-results]");
  await results.getByText("ollama", { exact: true }).waitFor();
  await results.getByRole("button", { name: /ollama/ }).click();

  // Search clears, Models tab becomes active, and ollama expands revealing qwen3:8b.
  assert.equal(await search.inputValue(), "");
  assert.equal(await shell.getByRole("tab", { name: "Models" }).getAttribute("aria-selected"), "true");
  await shell.getByText("qwen3:8b", { exact: true }).waitFor();

  // 4. General page: language switcher updates live.
  await shell.getByRole("tab", { name: "General" }).click();
  await shell.getByLabel("Language").click();
  await page.getByRole("option", { name: "中文", exact: true }).click();
  await shell.getByText("选项", { exact: true }).waitFor();

  // 5. ACP Harnesses, MCP Servers, and Skills mount as independent sidebar tabs inside Settings.
  await shell.getByRole("tab", { name: "ACP Harness" }).click();
  const acpBlock = shell.locator('[data-settings-block="acp"]');
  await acpBlock.waitFor();
  assert.equal(await acpBlock.getByRole("button", { name: "MCP 服务", exact: true }).count(), 0);
  assert.equal(await acpBlock.getByRole("button", { name: "Skills 技能", exact: true }).count(), 0);

  await shell.getByRole("tab", { name: "MCP 服务" }).click();
  await shell.locator('[data-settings-block="acp-mcp"]').waitFor();
  await shell.getByTestId("acp-mcp-panel").waitFor();

  await shell.getByRole("tab", { name: "Skills 技能" }).click();
  await shell.locator('[data-settings-block="acp-skills"]').waitFor();
  await shell.getByTestId("acp-skills-panel").waitFor();

  // 6. Narrow viewport has no horizontal overflow.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(150);
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth),
    true,
    "narrow viewport must not overflow horizontally",
  );

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join("; ")}`);
  console.log("PASS: settings-organization.mjs");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}

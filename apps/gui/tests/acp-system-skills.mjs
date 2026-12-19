// Run with: node tests/acp-system-skills.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { chromium } from "playwright";

const port = "1482";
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
  page.setDefaultNavigationTimeout(60000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.addInitScript(() => localStorage.setItem("autonomics.lang", "en"));

  const skillId = "autonomics-evidence";
  const workspace = { id: "fixture", kind: "managed", name: "Evidence workspace", root_path: "/workspace", archived: false };
  const harnesses = [
    { id: "fixture-codex", preset: "codex", name: "Codex fixture", enabled: true },
    { id: "fixture-claude", preset: "claude-code", name: "Claude fixture", enabled: true },
  ];
  let current = { skill_id: skillId, version: "1.0.0", previous_version: null, revision: "r1", harness_ids: ["fixture-codex"] };
  let conflict = true;
  const writes = [];
  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/**", (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace("/api/v1", "");
    if (path === "/events") return new Promise(() => {});
    if (path === "/state") return route.fulfill({ json: { last_seq: 0, agents: [], contexts: {} } });
    if (path === "/model-config") return route.fulfill({ json: { active_model: null, models: [], providers: [], groups: [] } });
    if (path === "/embedding-config") {
      return route.fulfill({ json: { enabled: false, base_url: "", model: "", batch_size: 32, timeout_secs: 30 } });
    }
    if (path === "/gateway/status") return route.fulfill({ json: { running: true } });
    if (path === "/acp/harnesses") return route.fulfill({ json: harnesses });
    if (path === "/acp/workspaces") return route.fulfill({ json: [workspace] });
    if (path === "/acp/skills") return route.fulfill({ json: { skills: [], sources: [], scanned_at: 0 } });
    if (["/acp/presets", "/acp/sessions", "/storage/agents", "/acp/skills/providers", "/acp/skills/installed"].includes(path)) {
      return route.fulfill({ json: [] });
    }
    if (path === "/acp/skills/system") {
      return route.fulfill({ json: [{ id: skillId, version: "2.0.0", required_tools: ["wiki_search"] }] });
    }
    if (path === "/acp/skills/system/preview") {
      const input = request.postDataJSON();
      assert.equal(input.workspace_id, workspace.id);
      assert.equal(input.skill_id, skillId);
      const version = input.action === "rollback" ? current.previous_version : input.version ?? current.version;
      return route.fulfill({ json: {
        current,
        version,
        placements: [{
          provider: "claude-code",
          path: "/workspace/.claude/skills/autonomics-evidence",
          action: version === current.version ? "install" : "update",
          conflict: conflict ? "A user skill occupies this path." : null,
        }],
        conflicts: conflict ? ["/workspace/.claude/skills/autonomics-evidence: A user skill occupies this path."] : [],
      } });
    }
    if (path === `/acp/workspaces/${workspace.id}/system-skills`) {
      if (request.method() === "GET") return route.fulfill({ json: [current] });
      assert.equal(request.method(), "PUT");
      const input = request.postDataJSON();
      assert.equal(input.revision, current.revision);
      writes.push(input);
      const version = input.action === "rollback" ? current.previous_version : input.version ?? current.version;
      current = {
        ...current,
        version,
        previous_version: input.action === "rollback" ? null : version === current.version ? current.previous_version : current.version,
        revision: `r${writes.length + 1}`,
        harness_ids: input.harness_ids,
      };
      return route.fulfill({ json: current });
    }
    return route.fulfill({ status: 404, json: { error: `not mocked: ${path}` } });
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.locator("nav").first().getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator("[data-settings-shell]").getByRole("tab", { name: "Skills", exact: true }).click();
  const panel = page.getByTestId("acp-system-skills");
  const preview = panel.getByTestId("acp-system-skill-preview");
  const apply = preview.getByRole("button", { name: "Apply changes" });

  const codex = panel.getByRole("checkbox", { name: "Codex fixture" });
  const claude = panel.getByRole("checkbox", { name: "Claude fixture" });
  await panel.getByText("Installed version 1.0.0").waitFor();
  assert.equal(await codex.isChecked(), true);
  await claude.check();
  await panel.getByRole("button", { name: "Preview changes" }).click();
  await preview.getByText("A user skill occupies this path.").waitFor();
  await preview.getByText("wiki_search", { exact: true }).waitFor();
  assert.equal(await apply.isDisabled(), true);
  assert.equal(await preview.getByText("A user skill occupies this path.").count(), 1);
  assert.equal(writes.length, 0);

  conflict = false;
  await panel.getByRole("button", { name: "Preview changes" }).click();
  await preview.getByText("/workspace/.claude/skills/autonomics-evidence", { exact: true }).waitFor();
  await apply.click();
  await preview.waitFor({ state: "hidden" });
  assert.deepEqual(writes[0].harness_ids, ["fixture-codex", "fixture-claude"]);

  await panel.getByRole("button", { name: "Preview update to 2.0.0" }).click();
  await preview.getByText("Target version 2.0.0").waitFor();
  await apply.click();
  await panel.getByText("Installed version 2.0.0").waitFor();

  await panel.getByRole("button", { name: "Preview rollback to 1.0.0" }).click();
  await preview.getByText("Target version 1.0.0").waitFor();
  await apply.click();
  await panel.getByText("Installed version 1.0.0").waitFor();
  assert.equal(writes[2].action, "rollback");

  await claude.uncheck();
  await panel.getByRole("button", { name: "Preview changes" }).click();
  await apply.click();
  await preview.waitFor({ state: "hidden" });
  assert.deepEqual(writes[3].harness_ids, ["fixture-codex"]);
  assert.deepEqual(errors, []);
  console.log("PASS: acp-system-skills.mjs");
} finally {
  await browser?.close();
  server.kill();
}

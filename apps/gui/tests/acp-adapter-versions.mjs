// Run with: node tests/acp-adapter-versions.mjs
import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";

const origin = "http://127.0.0.1:1479";
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1479", "--strictPort", "--bypass-lock"],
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
  page.setDefaultNavigationTimeout(60000);
  page.on("pageerror", (error) => errors.push(error.message));

  await page.addInitScript(() => {
    localStorage.setItem("autonomics.lang", "en");
    localStorage.setItem("autonomics.theme", "dark");
  });

  const packageName = "@agentclientprotocol/codex-acp";
  const harness = {
    id: "codex-test", name: "Codex fixture", preset: "codex", command: "npx",
    args: ["-y", packageName], env: {}, env_remove: [],
    permission_mode: "ask", attach_mcp: true, mcp_access: "read_only", enabled: true,
    created_at: 1, updated_at: 1, launch_revision: 0,
  };
  let nodeCandidate = "24.1.0";
  let runnerWrites = 0;
  const runnerState = {
    npx: { runner: "npx", supported: true, system_available: true, installed: null, previous: null, revision: 0 },
    uvx: { runner: "uvx", supported: true, system_available: false, installed: null, previous: null, revision: 0 },
  };
  let catalogVersion = "3.1.0";
  let deployedNative;
  const nativeDigest = () => (catalogVersion === "3.1.0" ? "a" : "b").repeat(64);
  const registry = () => [{
    id: "native-demo", preset: "native-demo", name: "Native fixture",
    version: catalogVersion, description: "Catalog binary fixture",
    distribution: "binary", command: "native-demo", args: [], env: {},
    installable: true, runnable: false, has_native_release: true,
  }];
  let configured = null;
  let previous = null;
  let verification = null;
  let candidate = "2.1.0";
  let registryOnline = true;
  let checks = 0;
  let probes = 0;
  let savedRevision;
  const state = () => ({
    package: packageName,
    configured_version: configured,
    runner: "npx",
    previous_version: previous,
    verification,
    revision: harness.launch_revision,
  });
  function setVersion(version) {
    previous = configured;
    configured = version;
    harness.args = ["-y", `${packageName}@${version}`];
    harness.launch_revision++;
    verification = null;
  }

  await page.route(`${origin}/api/session`, (route) => route.fulfill({ json: {} }));
  await page.route("**/api/v1/**", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname.replace("/api/v1", "");
    if (path === "/events") return new Promise(() => {});
    if (path === "/state") return route.fulfill({ json: { last_seq: 0, agents: [], contexts: {} } });
    if (path === "/model-config") {
      return route.fulfill({ json: { active_model: null, models: [], providers: [], groups: [] } });
    }
    if (path === "/embedding-config") {
      return route.fulfill({ json: { enabled: false, base_url: "", model: "", batch_size: 32, timeout_secs: 30 } });
    }
    if (path === "/gateway/status") return route.fulfill({ json: { running: true } });
    if (path === "/acp/runners") return route.fulfill({ json: Object.values(runnerState) });
    const match = /^\/acp\/runners\/(npx|uvx)\/(check|install|restore)$/.exec(path);
    if (match) {
      const [, runner, action] = match;
      const current = runnerState[runner];
      const release = runner === "npx" ? nodeCandidate : "0.14.0";
      if (action === "check") {
        return route.fulfill({
          json: { current, release, update_available: current.installed?.release !== release },
        });
      }
      runnerWrites++;
      const requestBody = request.postDataJSON();
      assert.equal(requestBody.revision, current.revision);
      if (action === "install") {
        assert.equal(requestBody.version, release);
        current.previous = current.installed;
        current.installed = { release, runner_version: runner === "npx" ? "11.0.1" : release };
      } else {
        current.installed = current.previous;
        current.previous = null;
      }
      current.revision++;
      return route.fulfill({ json: current });
    }
    if (path === "/acp/harnesses") return route.fulfill({ json: deployedNative ? [harness, deployedNative] : [harness] });
    if (path === "/acp/registry") return route.fulfill({ json: registry() });
    if (path === "/acp/native/native-demo/check") {
      const configured = deployedNative?.command.split("/").at(-2) ?? null;
      return route.fulfill({
        json: {
          id: "native-demo", version: catalogVersion, digest: nativeDigest(),
          source: "Vendor release manifest", configured_version: configured,
          update_available: catalogVersion !== configured,
        },
      });
    }
    if (path === "/acp/native/native-demo/deploy") {
      const input = request.postDataJSON();
      assert.equal(input.version, catalogVersion);
      assert.equal(input.digest, nativeDigest());
      if (deployedNative) {
        assert.equal(input.harness_id, deployedNative.id);
        assert.equal(input.revision, deployedNative.launch_revision);
      } else {
        assert.equal(input.harness_id, undefined);
      }
      deployedNative = {
        ...harness, id: "native", name: "Native fixture", preset: "native-demo", args: [],
        command: `/mock/acp-deployments/native-demo/${catalogVersion}/native-demo`,
        launch_revision: (deployedNative?.launch_revision ?? -1) + 1,
        previous_deployed_command: deployedNative?.command,
      };
      return route.fulfill({ json: deployedNative });
    }
    if (path === "/acp/harnesses/native/deployment/restore") {
      assert.equal(request.postDataJSON().revision, deployedNative.launch_revision);
      deployedNative = {
        ...deployedNative, command: deployedNative.previous_deployed_command,
        launch_revision: deployedNative.launch_revision + 1, previous_deployed_command: undefined,
      };
      return route.fulfill({ json: deployedNative });
    }
    if (["/acp/presets", "/acp/sessions", "/storage/agents"].includes(path)) {
      return route.fulfill({ json: [] });
    }

    const base = "/acp/harnesses/codex-test";
    if (path === `${base}/version` && request.method() === "GET") {
      return route.fulfill({ json: state() });
    }
    if (path === `${base}/version/check`) {
      checks++;
      if (!registryOnline) return route.fulfill({ status: 502, json: { error: "Registry offline" } });
      return route.fulfill({
        json: { current: state(), candidate_version: candidate,
          status: candidate === configured ? "current" : "available", registry: "https://registry.npmjs.org" },
      });
    }
    if (path === `${base}/version` && request.method() === "PUT") {
      const input = request.postDataJSON();
      if (input.revision !== harness.launch_revision) {
        return route.fulfill({ status: 409, json: { error: "Revision changed" } });
      }
      assert.equal(input.version, candidate);
      setVersion(input.version);
      return route.fulfill({ json: state() });
    }
    if (path === `${base}/version/restore`) {
      assert.equal(request.postDataJSON().revision, harness.launch_revision);
      setVersion(previous);
      previous = null;
      return route.fulfill({ json: state() });
    }
    if (path === `${base}/probe`) {
      probes++;
      verification = { Verified: { reported_version: "9.8.7" } };
      return route.fulfill({ json: { ok: true, protocol_version: 1 } });
    }
    if (path === base && request.method() === "PUT") {
      savedRevision = url.searchParams.get("revision");
      return route.fulfill({ json: harness });
    }
    return route.fulfill({ status: 404, json: { error: `not mocked: ${path}` } });
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.locator("nav").first().getByRole("button", { name: "Settings", exact: true }).click();
  const shell = page.locator("[data-settings-shell]");
  await shell.getByRole("tab", { name: "ACP Harness" }).click();
  const harnesses = shell.locator('[data-settings-block="acp"]');
  const runners = harnesses.getByRole("region", { name: "Package runners" });
  const checkNpx = runners.getByRole("button", { name: "Check npx releases" });
  await checkNpx.click();
  assert.equal(runnerWrites, 0);
  await runners.getByRole("button", { name: "Install Node.js 24.1.0" }).click();
  await runners.getByText("Managed Node.js 24.1.0 · runner 11.0.1", { exact: true }).waitFor();
  nodeCandidate = "24.2.0";
  await checkNpx.click();
  await runners.getByRole("button", { name: "Update Node.js to 24.2.0" }).click();
  await runners.getByRole("button", { name: "Restore Node.js 24.1.0" }).click();
  await runners.getByText("Managed Node.js 24.1.0 · runner 11.0.1", { exact: true }).waitFor();
  await runners.getByRole("button", { name: "Check uvx releases" }).click();
  await runners.getByRole("button", { name: "Install uv 0.14.0" }).click();
  await runners.getByText("Managed uv 0.14.0 · runner 0.14.0", { exact: true }).waitFor();
  assert.equal(runnerWrites, 4);

  await harnesses.getByRole("button", { name: "Expand settings" }).click();
  const panel = harnesses.getByRole("region", { name: "ACP adapter version" });
  await panel.getByText("Unpinned", { exact: true }).waitFor();
  assert.equal(checks, 0);

  const check = panel.getByRole("button", { name: "Check for updates" });
  const verify = panel.getByRole("button", { name: "Verify saved version" });
  await check.click();
  await panel.getByRole("button", { name: "Pin 2.1.0" }).click();
  await panel.getByText("Pending", { exact: true }).waitFor();
  assert.equal(probes, 0);
  await verify.click();
  await panel.getByText("9.8.7", { exact: true }).waitFor();

  candidate = "2.2.0";
  await check.click();
  await panel.getByRole("button", { name: "Apply 2.2.0" }).click();
  await panel.getByText("Pending", { exact: true }).waitFor();
  registryOnline = false;
  await check.click();
  await panel.getByText("Registry offline", { exact: true }).waitFor();
  await panel.getByRole("button", { name: "Restore 2.1.0" }).click();
  await panel.getByText("2.1.0", { exact: true }).waitFor();
  assert.equal(checks, 3);

  registryOnline = true;
  await check.click();
  const apply = panel.getByRole("button", { name: "Apply 2.2.0" });
  await apply.waitFor();
  const args = harnesses.getByRole("textbox", { name: "Arguments (one per line)" });
  await args.fill(`-y\n${packageName}@2.1.0\n--local-draft`);
  setVersion("2.3.0");
  await apply.click();
  await panel.getByText("2.3.0", { exact: true }).waitFor();
  assert.match(await args.inputValue(), /--local-draft/);
  const save = harnesses.getByRole("button", { name: "Save", exact: true });
  assert.equal(await save.isEnabled(), false);
  await harnesses.getByRole("button", { name: "Discard draft and reload" }).click();
  assert.equal(await args.inputValue(), `-y\n${packageName}@2.3.0`);
  await save.click();
  await harnesses.getByRole("button", { name: "Expand settings" }).waitFor();
  assert.equal(savedRevision, String(harness.launch_revision));

  await harnesses.getByRole("button", { name: "ACP Registry", exact: true }).click();
  const nativeRow = harnesses.getByRole("button", { name: /^Native fixture/ }).last();
  const nativePanel = harnesses.getByRole("region", { name: "Vendor native CLI" });
  await nativeRow.click();
  await nativePanel.getByRole("button", { name: "Check native release" }).click();
  await nativePanel.getByText("Available 3.1.0 from Vendor release manifest", { exact: true }).waitFor();
  assert.equal(deployedNative, undefined);
  await nativePanel.getByRole("button", { name: "Install native CLI 3.1.0" }).click();
  await harnesses.getByRole("button", { name: "Deploy update 3.1.0", exact: true }).waitFor();
  catalogVersion = "3.2.0";
  await nativeRow.click();
  await nativePanel.getByRole("button", { name: "Check native release" }).click();
  await nativePanel.getByText("Managed version 3.1.0", { exact: true }).waitFor();
  await Promise.all([
    page.waitForResponse((response) => response.url().endsWith("/acp/native/native-demo/deploy") && response.ok()),
    nativePanel.getByRole("button", { name: "Upgrade native CLI to 3.2.0" }).click(),
  ]);
  assert.equal(deployedNative.launch_revision, 1);
  const restoreBinary = harnesses.getByRole("button", { name: "Restore previous binary", exact: true });
  await restoreBinary.click();
  await page.getByText("Restored Native fixture and verified ACP startup.", { exact: true }).waitFor();
  assert.match(deployedNative.command, /\/3\.1\.0\//);


  assert.deepEqual(errors, []);
  console.log("PASS: acp-adapter-versions.mjs");
} finally {
  await browser?.close();
  server.kill();
}

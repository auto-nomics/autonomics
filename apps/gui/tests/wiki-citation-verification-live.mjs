// Launch through Gateway's ignored acp_citation_verification_live test.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "playwright";

function setting(name) {
  const value = process.env[`AUTONOMICS_WIKI_LIVE_${name}`];
  assert.ok(value, `Missing AUTONOMICS_WIKI_LIVE_${name}`);
  return value;
}

const origin = new URL(setting("GATEWAY"));
assert.equal(origin.protocol, "http:");
assert.equal(origin.hostname, "127.0.0.1");
assert.ok(origin.port && !origin.username && !origin.password);
const entryId = setting("ENTRY_ID");
const entryTitle = setting("ENTRY_TITLE");
const workspaceId = setting("WORKSPACE_ID");
const harnessId = setting("HARNESS_ID");
const validKey = setting("VALID_CITEKEY");
const missingKey = setting("MISSING_CITEKEY");
const supportFragment = setting("SUPPORT_FRAGMENT");

const browser = await chromium.launch({
  executablePath: process.env.PDF_TEST_CHROMIUM
    || (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined),
  args: ["--no-sandbox"],
});

try {
  const context = await browser.newContext({ baseURL: origin.origin, viewport: { width: 1440, height: 1000 } });
  const login = await context.request.post("/api/session", { data: { token: setting("TOKEN") } });
  assert.equal(login.status(), 200, "Gateway browser sign-in failed");
  await context.addInitScript(() => localStorage.setItem("autonomics.lang", "en"));
  const page = await context.newPage();
  page.setDefaultTimeout(30_000);
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await page.locator("main[data-workbench]").waitFor();
  await page.getByRole("navigation").getByRole("button", { name: /^(Wiki|Knowledge Base)$/i }).click();
  await page.getByRole("button", { name: entryTitle, exact: true }).first().click();
  await page.getByRole("heading", { name: entryTitle, exact: true }).first().waitFor();

  await page.getByTestId("wiki-verify-citations").click();
  const dialog = page.getByTestId("wiki-citation-verification");
  await dialog.getByLabel(/^Workspace/).selectOption(workspaceId);
  await dialog.getByLabel(/^Harness/).selectOption(harnessId);

  const createResponse = page.waitForResponse(response =>
    new URL(response.url()).pathname === "/api/v1/acp/sessions" && response.request().method() === "POST");
  const promptResponse = page.waitForResponse(response =>
    /\/api\/v1\/acp\/sessions\/[^/]+\/prompt$/.test(new URL(response.url()).pathname)
      && response.request().method() === "POST", { timeout: 60_000 });
  // A creation failure has its own assertion. Avoid an unhandled rejection from
  // the prompt listener when we exit early after that assertion.
  void promptResponse.catch(() => {});
  await dialog.getByRole("button", { name: "Start verification", exact: true }).click();
  const creation = await createResponse;
  assert.equal(creation.status(), 201, await creation.text());
  const request = creation.request().postDataJSON();
  assert.equal(request.research_task, "verify_citations");
  assert.equal(request.wiki_entry_id, entryId);
  assert.equal(request.workspace_id, workspaceId);
  assert.equal(request.harness_id, harnessId);
  const session = await creation.json();
  const prompt = await promptResponse;
  assert.equal(new URL(prompt.url()).pathname, `/api/v1/acp/sessions/${session.id}/prompt`);
  assert.equal(prompt.status(), 202, await prompt.text());
  assert.ok(prompt.request().postDataJSON().text.includes(entryId));
  const { turn_id: turnId } = await prompt.json();
  await page.getByRole("tab", { name: session.title, exact: true }).waitFor();
  console.log("Wiki action created a citation session and submitted one prompt.");

  let detail;
  let events = [];
  const deadline = Date.now() + 240_000;
  while (Date.now() < deadline) {
    const response = await context.request.get(`/api/v1/acp/sessions/${session.id}`);
    assert.equal(response.status(), 200);
    detail = await response.json();
    assert.notEqual(detail.status, "error", detail.last_error ?? "ACP session failed");
    assert.notEqual(detail.status, "waiting_permission", "Citation verification unexpectedly requested approval");
    events = detail.events.filter(event => event.turn_id === turnId);
    const failure = events.find(event => event.kind === "error");
    assert.ok(!failure, failure?.payload?.message ?? "ACP turn failed");
    if (events.some(event => event.kind === "turn_end")) break;
    await delay(750);
  }
  const end = events.find(event => event.kind === "turn_end");
  assert.ok(end, "Timed out waiting for the live ACP turn");
  assert.equal(end.payload.stop_reason, "end_turn", "The live ACP turn did not finish normally");
  assert.equal(detail.research_task, "verify_citations");
  assert.equal(detail.mcp_attached, true);

  const result = events.filter(event => event.kind === "assistant_message")
    .map(event => event.payload.text).join("\n");
  const titles = events.filter(event => event.kind === "tool_call" && event.payload.status === "completed")
    .map(event => event.payload.title ?? "");
  assert.ok(titles.some(title => title.includes("autonomics-evidence") && /skill/i.test(title)),
    `No completed evidence skill read. Observed: ${titles.join(", ")}`);
  for (const name of ["wiki_get", "bib_resolve_citekeys", "bib_get_article"]) {
    assert.ok(titles.some(title => title.includes(name)), `No completed ${name} call. Observed: ${titles.join(", ")}`);
  }
  assert.ok(result.includes(validKey), "The answer omitted the imported citation key");
  assert.ok(result.includes(missingKey), "The answer omitted the unresolved citation key");
  const normalizePercent = (text) => text.replace(/(\d+)\s*(?:percent|%)/gi, "$1%");
  assert.ok(normalizePercent(result).includes(supportFragment),
    "The answer omitted the result available only in the local abstract");
  const lines = result.split("\n");
  const missingContext = lines.flatMap((line, index) =>
    line.includes(missingKey) ? [lines.slice(Math.max(index - 1, 0), index + 2).join(" ")] : []);
  assert.ok(missingContext.some(line => /unresolv|missing|no match|not found|could not (?:find|resolve)|not (?:in|present|resolvable|verified)/i.test(line)),
    "The answer did not flag the unresolved citation as missing");
  const resultMarker = /^\d+%$/.test(supportFragment)
    ? new RegExp(`\\b${supportFragment.slice(0, -1)}\\s*(?:%|percent)`, "i")
    : supportFragment;
  await page.getByText(resultMarker, { exact: false }).last().waitFor();

  if (process.env.AUTONOMICS_WIKI_LIVE_SCREENSHOT) {
    await page.screenshot({ path: process.env.AUTONOMICS_WIKI_LIVE_SCREENSHOT });
  }
  console.log(`PASS: live Wiki citation verification (${detail.models?.current_model_id ?? "model not reported"})`);
  console.log(`Verified completed tools: ${[...new Set(titles)].join(", ")}`);
} finally {
  await browser.close();
}

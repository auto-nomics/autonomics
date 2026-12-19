import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { createServer } from "node:http";
import { chromium } from "playwright";

const port = process.env.SELECTION_ASSISTANT_TEST_PORT ?? "1487";
const origin = "http://127.0.0.1:" + port;
const history = new Map();
const requests = [];
const directRequests = [];
const createdSessions = [];
const discoverySessions = [];
const removedDiscoverySessions = [];
const removedSetupSessions = [];
const usedModels = new Map();
const cancels = [];
const clients = new Set();
const errors = [];
const original = "HEAD\r\n  old 🧪  \r\nTAIL\r\n";
const readerText = "Summary\nThis reader passage has source offsets.\nEnd.";
const csvData = Buffer.from("sample,value\r\nbeta,20\r\nalpha,3\r\n");
const imageBytes = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j1/gAAAAASUVORK5CYII=", "base64");
const wikiEntry = { id: "wiki-test", title: "Selection notes", content: "Wiki baseline", alias: [], tags: [], ctime: 1, mtime: 1 };
const manuscript = {
  id: "paper", title: "Selection manuscript", main_file: "main.tex", article_ids: [],
  created_at: "2026-12-01", updated_at: "2026-12-01",
};
const now = Date.now();
const harness = { id: "claude", name: "Claude Code", preset: "claude-code", enabled: true };
const workspace = {
  id: "ws", name: "Notes", kind: "local", root_path: "/work/notes", mounts: [], tags: [],
  session_count: 2, permission_mode: "ask", mcp_access: "read_only",
};
const session = (id, title, restricted = false) => ({
  id, title, harness_id: "claude", harness_name: "Claude Code", cwd: "/work/notes",
  workspace_id: "ws", selection_only: restricted, status: "idle", live: true,
  permission_mode: "ask", attach_mcp: false, mcp_access: "read_only",
  created_at: now, updated_at: now, additional_dirs: [], pending_permissions_count: 0,
  pending_permissions: [], queued_prompts: [], config_options: [], available_commands: [],
  plan: [], stderr: [], events: [],
});
const sessions = [session("main", "Existing session"), session("other", "Other session")];
let seq = 1;
let diskWrites = 0;
let omitQuestionModel = false;

function textPdf() {
  const stream = "BT /F1 20 Tf 82 700 Td (PDF selection fixture) Tj ET";
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
    "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    "<< /Length " + stream.length + " >>\nstream\n" + stream + "\nendstream",
  ];
  let pdf = "%PDF-1.4\n";
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += (index + 1) + " 0 obj\n" + object + "\nendobj\n";
    return offset;
  });
  const xref = pdf.length;
  pdf += "xref\n0 6\n0000000000 65535 f \n";
  pdf += offsets.map(offset => String(offset).padStart(10, "0") + " 00000 n \n").join("");
  return Buffer.from(pdf + "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n" + xref + "\n%%EOF");
}

function emit(data) {
  for (const res of clients) res.write("id: " + seq++ + "\nevent: acp\ndata: " + JSON.stringify(data) + "\n\n");
}
function event(request, kind, payload) {
  const id = request.sessionId;
  const events = history.get(id) ?? [];
  const item = { seq: events.length + 1, session_id: id, turn_id: request.body.selection.request_id, kind, payload, created_at: now };
  history.set(id, [...events, item]);
  emit({ kind: "session_event", session_id: id, event: item });
}
function status(id, next) {
  const summary = sessions.find(item => item.id === id);
  Object.assign(summary, { status: next, updated_at: Date.now() });
  emit({ kind: "session_updated", session: summary });
}
function finish(request, answer, reason = "end_turn") {
  if (answer) event(request, "assistant_message", { text: answer });
  event(request, "turn_end", { stop_reason: reason });
  emit({ kind: "turn_finished", session_id: request.sessionId, turn_id: request.body.selection.request_id, stop_reason: reason });
  status(request.sessionId, "idle");
}

const mock = createServer(async (req, res) => {
  const path = new URL(req.url, "http://localhost").pathname;
  function json(value, code = 200) {
    res.writeHead(code, { "content-type": "application/json" });
    res.end(JSON.stringify(value));
  }
  if (path === "/api/session") return json({});
  if (path === "/api/v1/events") {
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    res.write(": ready\n\n");
    clients.add(res);
    req.on("close", () => clients.delete(res));
    return;
  }
  if (path === "/api/v1/state") return json({ last_seq: 0, agents: [], contexts: {}, display_settings: {} });
  if (path === "/api/v1/model-config") return json({
    models: [{ model_name: "rewrite:v1", provider_name: "fixture" }],
    providers: [{ id: 1, name: "fixture", provider_type: "anthropic" }],
    groups: [], active_model: null,
  });
  if (path === "/api/v1/selection/rewrite" && req.method === "POST") {
    let data = "";
    for await (const part of req) data += part;
    const body = JSON.parse(data);
    directRequests.push(body);
    if (body.text.startsWith("Cancel")) {
      const timer = setTimeout(() => json({ replacement: "Late text" }), 3000);
      res.on("close", () => clearTimeout(timer));
      return;
    }
    return json({ replacement: "Direct replacement." });
  }
  if (path === "/api/v1/embedding-config") return json({ enabled: false });
  if (path === "/api/v1/acp/presets") return json([]);
  if (path === "/api/v1/acp/harnesses") return json([harness, { id: "pi", name: "Pi", preset: "pi", enabled: true }]);
  if (path === "/api/v1/acp/workspaces") return json([workspace]);
  if (path === "/api/v1/acp/workspaces/ws/files" || path === "/api/v1/acp/workspaces/ws/outputs") return json([]);
  if (path === "/api/v1/acp/sessions" && req.method === "GET") return json(sessions);
  if ((path === "/api/v1/acp/sessions" || path === "/api/v1/acp/sessions/selection") && req.method === "POST") {
    let data = "";
    for await (const part of req) data += part;
    const body = JSON.parse(data);
    const restricted = path.endsWith("/selection");
    const discovery = body.title === "Discovering models";
    const detail = {
      ...session(discovery ? "probe-" + (discoverySessions.length + 1) : "new-" + (createdSessions.length + 1), body.title, restricted),
      harness_id: body.harness_id, workspace_id: body.workspace_id, live: false,
      selection_read_tools: Boolean(body.selection_read_tools),
    };
    (discovery ? discoverySessions : createdSessions).push(detail);
    sessions.push(detail);
    emit({ kind: "session_created", session: detail });
    return json(detail, 201);
  }
  if (path === "/api/v1/acp/workspaces/ws/file") {
    if (req.method === "PUT") { diskWrites++; return json({}); }
    if (new URL(req.url, "http://localhost").searchParams.get("path") === "plot.png") {
      res.writeHead(200, { "content-type": "image/png" });
      return res.end(imageBytes);
    }
    res.writeHead(200, { "content-type": "text/plain; charset=utf-8" });
    return res.end(original);
  }
  if (path === "/api/v1/bib/articles/doc/raw" || path.endsWith("/attachments/TXT/raw")) {
    res.writeHead(200, { "content-type": "text/plain; charset=utf-8" });
    return res.end(readerText);
  }
  if (path === "/api/v1/bib/articles/doc") return json({ article: { id: "doc", title: "Reader document", authors: [] } });
  if (path === "/api/v1/bib/manuscripts") return json([manuscript]);
  if (path === "/api/v1/bib/manuscripts/paper") return json({
    project: manuscript,
    files: [{
      path: "main.tex", revision: 1,
      content: "\\begin{document}\nEvidence and discovery.\n\\end{document}",
    }],
    assets: [],
  });
  if (path === "/api/v1/bib/manuscripts/paper/files" && req.method === "PUT") {
    diskWrites++;
    return json({});
  }
  if (path.endsWith("/attachments/PDF/raw")) {
    res.writeHead(200, { "content-type": "application/pdf" });
    return res.end(textPdf());
  }
  if (path.endsWith("/attachments/table.csv/raw")) {
    const headers = { "content-type": "text/csv", "accept-ranges": "bytes", etag: '"table-hash"' };
    if (req.method === "HEAD") {
      res.writeHead(200, { ...headers, "content-length": csvData.length });
      return res.end();
    }
    const [, first, last] = req.headers.range.match(/^bytes=(\d+)-(\d+)$/);
    const end = Math.min(Number(last), csvData.length - 1);
    res.writeHead(206, { ...headers, "content-range": `bytes ${first}-${end}/${csvData.length}` });
    return res.end(csvData.subarray(Number(first), end + 1));
  }
  if (path.endsWith("/annotations")) return json({ annotations: [] });
  if (path === "/api/v1/wiki/entries/wiki-test") return json(wikiEntry);
  if (path === "/api/v1/wiki/entries/wiki-test/cells") return json({
    id: wikiEntry.id, mtime: wikiEntry.mtime, cells: [{ id: "wiki-cell", position: 0, kind: "md", body: wikiEntry.content }],
  });
  const match = /^\/api\/v1\/acp\/sessions\/([^/]+)(\/.*)?$/.exec(path);
  if (match) {
    const [, id, action] = match;
    const summary = sessions.find(item => item.id === id);
    if (!summary) return json({}, 404);
    if (!action && req.method === "DELETE") {
      sessions.splice(sessions.indexOf(summary), 1);
      (id.startsWith("probe-") ? removedDiscoverySessions : removedSetupSessions).push(id);
      emit({ kind: "session_deleted", session_id: id });
      res.writeHead(204);
      return res.end();
    }
    if (action === "/start") {
      summary.live = true;
      if (summary.selection_only) {
        summary.config_options = [{
          id: "model", name: "Model", category: "model", current_value: "claude-default",
          options: [{ value: "claude-default", name: "Claude Default" }, { value: "claude-rewrite", name: "Claude Rewrite" }],
        }];
      } else {
        summary.models = {
          current_model_id: "pi-default",
          available_models: [{ model_id: "pi-default", name: "Pi Default" },
            ...(omitQuestionModel ? [] : [{ model_id: "pi-question", name: "Pi Question" }])],
        };
      }
      return json(summary);
    }
    if (req.method === "PUT" && (action === "/model" || action === "/config")) {
      let data = "";
      for await (const part of req) data += part;
      const body = JSON.parse(data);
      if (action === "/model" && summary.models) {
        summary.models.current_model_id = body.model_id;
        return json(summary.models);
      }
      if (action === "/config" && summary.config_options[0]?.id === body.config_id) {
        summary.config_options[0].current_value = body.value;
        return json(summary.config_options);
      }
      return json({ error: "Invalid model switch" }, 400);
    }
    if (!action) return json({ ...summary, events: history.get(id) ?? [] });
    if (action === "/prompt") {
      let data = "";
      for await (const part of req) data += part;
      const body = JSON.parse(data);
      if (!body.selection) {
        errors.push("Unexpected main composer submission");
        return json({}, 400);
      }
      const request = { sessionId: id, body };
      requests.push(request);
      usedModels.set(id, summary.models?.current_model_id ?? summary.config_options[0]?.current_value);
      if (body.text.startsWith("Busy")) return json({ error: "session busy" }, 409);
      status(id, "running");
      // Deliberately send updates before the HTTP acknowledgement.
      event(request, "user_prompt", { text: body.text, selection: body.selection });
      if (body.selection.intent === "ask") {
        emit({ kind: "message_chunk", session_id: id, turn_id: "unrelated", text: "Unrelated turn" });
        emit({ kind: "message_chunk", session_id: id, turn_id: body.selection.request_id, text: "Streaming answer" });
      }
      return setTimeout(() => json({ turn_id: body.selection.request_id, queued: false }, 202), 80);
    }
    const cancel = /^\/turns\/([^/]+)\/cancel$/.exec(action);
    if (cancel) {
      cancels.push([id, cancel[1]]);
      const current = requests.find(item => item.sessionId === id && item.body.selection.request_id === cancel[1]);
      if (!current) return json({}, 409);
      finish(current, "", "cancelled");
      res.writeHead(204);
      return res.end();
    }
  }
  return json({ error: "Unmocked request" }, 404);
});

mock.listen(0, "127.0.0.1");
await once(mock, "listening");
const vite = spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", port, "--strictPort", "--bypass-lock"], {
  env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: "127.0.0.1:" + mock.address().port },
  stdio: ["ignore", "pipe", "pipe"],
});
let viteLog = "";
vite.stdout.on("data", part => { viteLog += part; });
vite.stderr.on("data", part => { viteLog += part; });
let browser, page;
try {
  const deadline = Date.now() + 60_000;
  while (!viteLog.includes(origin)) {
    assert.ok(vite.exitCode === null && Date.now() < deadline, viteLog);
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined);
  browser = await chromium.launch({ executablePath, args: ["--no-sandbox"] });
  page = await browser.newPage({ locale: "en-US", viewport: { width: 1400, height: 900 } });
  page.setDefaultTimeout(10000);
  page.on("pageerror", error => errors.push(error.stack ?? error.message));
  await page.addInitScript(() => localStorage.setItem("autonomics.lang", "en"));
  await page.goto(origin);
  await page.locator("[data-workbench]").waitFor();
  const opened = await page.evaluate(async () => {
    const { openConfigEditor, openEditor } = await import("/src/app/workbench/workbench-store.ts");
    const opened = {
      chat: openEditor({ kind: "acp-session", params: { sessionId: "main" } }),
      file: openEditor({ kind: "acp-workspace-file", params: { workspaceId: "ws", path: "src/notes.txt", writable: true }, activate: false }),
    };
    return { ...opened, settings: openConfigEditor("general") };
  });
  const focus = id => page.evaluate(async editorId => {
    const { activateEditorById } = await import("/src/app/workbench/workbench-store.ts");
    activateEditorById(editorId);
  }, id);
  const setShortcut = page.getByRole("button", { name: "Set shortcut for Selection question" });
  await setShortcut.click();
  await page.keyboard.press("Control+Alt+y");
  assert.match(await setShortcut.textContent(), /Alt\+Y/);
  await focus(opened.chat);
  const composer = page.locator('[data-acp-session="main"] [data-composer-input]');
  await composer.fill("Chat draft remains here");
  await focus(opened.file);
  const editor = page.locator('[data-testid="monaco-text-editor"]:visible');
  const toolbar = page.getByRole("toolbar", { name: "Selection assistant" });
  const popup = page.getByRole("dialog", { name: "Selection assistant" });
  const selectLine = async () => {
    await editor.locator(".view-line").first().click();
    await page.keyboard.press("Control+Home");
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Home");
    await page.keyboard.press("Home");
    await page.keyboard.press("Shift+End");
  };
  const instruction = popup.getByRole("textbox", { name: "Selection instruction" });
  const click = (name, root = popup) => root.getByRole("button", { name, exact: true }).click();

  await selectLine();
  await toolbar.getByRole("button", { name: "Ask", exact: true }).waitFor();
  assert.equal(requests.length, 0, "capture alone does not send");
  assert.equal(createdSessions.length, 0, "capture alone does not create a session");
  await page.keyboard.press("Control+Alt+y");
  await popup.waitFor();
  assert.equal(await popup.getByText("Selection question", { exact: true }).count(), 0);
  assert.equal(await popup.getByRole("button", { name: "Rewrite", exact: true }).count(), 0);
  await instruction.fill("What does this selection contain?");
  assert.ok(await popup.getByRole("button", { name: "Send", exact: true }).isDisabled());
  assert.equal(await popup.getByRole("combobox").count(), 0);
  await click("Open settings");
  const pick = async (label, option) => {
    const trigger = page.getByRole("combobox", { name: label, exact: true });
    assert.equal(await trigger.getAttribute("data-slot"), "select-trigger");
    await trigger.click();
    const choice = page.getByRole("option", { name: option, exact: true });
    await choice.click();
    await choice.waitFor({ state: "hidden" });
  };
  await pick("Question harness", "Pi");
  await page.getByRole("combobox", { name: "Rewrite harness", exact: true }).click();
  await page.getByRole("option", { name: "Pi", exact: true }).waitFor();
  const claudeOption = page.getByRole("option", { name: "Claude Code", exact: true });
  await claudeOption.click();
  await claudeOption.waitFor({ state: "hidden" });
  await pick("Question model", "Pi Question");
  await pick("Rewrite model", "Claude Rewrite");
  const allowReadTools = page.getByRole("switch", { name: "Allow read-only tools in rewrites" });
  assert.equal(await allowReadTools.getAttribute("aria-checked"), "false");
  await allowReadTools.click();
  assert.equal(await allowReadTools.getAttribute("aria-checked"), "true");
  assert.deepEqual(removedDiscoverySessions, discoverySessions.map(item => item.id));
  assert.equal(discoverySessions[1].selection_only, true);
  assert.equal(createdSessions.length, 0);
  await focus(opened.file);
  await page.getByRole("button", { name: "Resume selection assistant" }).click();
  assert.equal(await instruction.textContent(), "What does this selection contain?");
  await instruction.evaluate((input, png) => {
    const clipboardData = new DataTransfer();
    const bytes = Uint8Array.from(atob(png), char => char.charCodeAt(0));
    clipboardData.items.add(new File([bytes], "selection-note.png", { type: "image/png" }));
    input.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
  }, imageBytes.toString("base64"));
  await popup.getByRole("button", { name: "selection-note.png", exact: true }).waitFor();
  await instruction.press("Control+Enter");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  assert.equal(await popup.getByText("Unrelated turn", { exact: true }).count(), 0);
  assert.equal(requests[0].sessionId, createdSessions[0].id);
  assert.equal(createdSessions[0].harness_id, "pi");
  assert.equal(usedModels.get(requests[0].sessionId), "pi-question");
  assert.equal(createdSessions[0].workspace_id, "ws");
  assert.equal(requests[0].body.attachments[0].data, imageBytes.toString("base64"));
  assert.ok(!requests[0].body.text.includes("Chat draft"));
  const first = JSON.parse(requests[0].body.text.split("）：\n")[1])[0];
  assert.equal(first.content, "  old 🧪  ");
  assert.equal(first.location.path, "src/notes.txt");
  assert.equal(first.location.ranges[0].startLineNumber, 2);
  assert.equal(first.location.ranges[0].startColumn, 1);
  await page.keyboard.press("Escape");
  await popup.waitFor({ state: "hidden" });
  finish(requests[0], "The selected line includes an emoji.");
  await page.getByRole("button", { name: "Resume selection assistant" }).click();
  await popup.getByText("The selected line includes an emoji.").waitFor();
  await click("Open in session");
  await page.locator(`[data-acp-session="${requests[0].sessionId}"]`).getByText("Selection question", { exact: true }).waitFor();
  await focus(opened.chat);
  await composer.waitFor();
  assert.equal(await composer.textContent(), "Chat draft remains here");
  await focus(opened.file);
  await page.getByRole("button", { name: "Resume selection assistant" }).click();
  await click("Ask a follow-up");
  await instruction.fill("Which emoji?");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  assert.notEqual(requests.at(-1).sessionId, requests[0].sessionId);
  assert.match(requests.at(-1).body.text, /The selected line includes an emoji/);
  finish(requests.at(-1), "The emoji is a test tube.");
  await popup.getByText("The emoji is a test tube.", { exact: true }).waitFor();
  await click("Rewrite");
  assert.equal(await popup.getByRole("combobox").count(), 0);
  await click("Discard");

  await selectLine();
  await click("Rewrite", toolbar);
  assert.equal(await popup.getByRole("combobox").count(), 0);
  await instruction.fill("Use new words and preserve the indentation.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  assert.equal(requests.at(-1).sessionId, createdSessions.at(-1).id);
  assert.equal(createdSessions.at(-1).harness_id, "claude");
  assert.equal(createdSessions.at(-1).selection_only, true);
  assert.equal(createdSessions.at(-1).selection_read_tools, true);
  assert.equal(usedModels.get(requests.at(-1).sessionId), "claude-rewrite");
  assert.equal(requests.at(-1).body.selection.intent, "rewrite");
  event(requests.at(-1), "tool_call", { kind: "read", title: "Read local reference" });
  finish(requests.at(-1), JSON.stringify({ replacement: "  new 🧪  " }));
  const diff = popup.getByRole("region", { name: "Selection diff" });
  await diff.waitFor();
  assert.match(await diff.textContent(), /old 🧪[\s\S]*new 🧪/);
  assert.match(await editor.locator(".view-lines").innerText(), /old/);
  if (process.env.SELECTION_ASSISTANT_SCREENSHOT) {
    await page.screenshot({ path: process.env.SELECTION_ASSISTANT_SCREENSHOT, clip: { x: 0, y: 0, width: 780, height: 356 } });
  }
  await click("Apply to selection");
  await popup.getByText("Applied. Undo is available in the editor.").waitFor();
  await editor.locator(".view-line").filter({ hasText: /new/ }).waitFor();
  assert.equal(diskWrites, 0, "writing back goes through the editor's unsaved draft");
  await page.keyboard.press("Control+z");
  await editor.locator(".view-line").filter({ hasText: /old/ }).waitFor();
  await click("Discard");

  await selectLine();
  await click("Rewrite", toolbar);
  await instruction.fill("Generate a patch while I type.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  await editor.locator(".view-line").first().click();
  await page.keyboard.press("Home");
  await page.keyboard.insertText("Updated ");
  finish(requests.at(-1), JSON.stringify({ replacement: "this patch should be stale" }));
  await page.getByRole("button", { name: "Resume selection assistant" }).click();
  await popup.getByText(/The source changed or is read-only/).waitFor();
  await popup.getByText("Current text at this location", { exact: true }).click();
  await popup.locator("details").filter({ hasText: /Current text at this location/ }).locator("pre").getByText("old 🧪", { exact: true }).waitFor();
  assert.equal(await popup.getByRole("button", { name: "Apply to selection" }).count(), 0);
  await click("Reselect");
  assert.match(await editor.locator(".view-lines").innerText(), /Updated\sHEAD/);

  await selectLine();
  await click("Rewrite", toolbar);
  await instruction.fill("Remove the selected text.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  finish(requests.at(-1), '{"replacement":"","path":"another-file"}');
  await popup.getByRole("alert").filter({ hasText: /complete replacement/ }).waitFor();
  assert.equal(await popup.getByRole("button", { name: "Apply to selection" }).count(), 0);
  await click("Regenerate");
  assert.equal(await instruction.textContent(), "Remove the selected text.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  finish(requests.at(-1), JSON.stringify({ replacement: "" }));
  const selectedLine = editor.locator(".view-line").filter({ hasText: /old\s+🧪/ });
  await click("Apply to selection");
  await selectedLine.waitFor();
  await click("Confirm selection deletion");
  await popup.getByText("Applied. Undo is available in the editor.").waitFor();
  await selectedLine.waitFor({ state: "hidden" });
  await page.keyboard.press("Control+z");
  await selectedLine.waitFor();
  await click("Discard");

  await page.setViewportSize({ width: 390, height: 840 });
  await page.evaluate(async () => {
    const { openEditor } = await import("/src/app/workbench/workbench-store.ts");
    openEditor({ kind: "reader", params: { articleId: "doc", title: "Reader document", attachmentKey: "TXT" } });
  });
  const prose = page.locator(".reader-txt-document");
  await prose.getByText("This reader passage", { exact: false }).waitFor();
  await prose.evaluate(node => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    node.closest(".reader-reflow").dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
  });
  await page.locator(".reader-selection-popup").getByRole("button", { name: "Ask", exact: true }).click();
  const bounds = await popup.boundingBox();
  assert.ok(bounds && bounds.x >= 0 && bounds.x + bounds.width <= 391, "popup fits the narrow viewport");
  assert.equal(await popup.getByRole("button", { name: "Rewrite", exact: true }).count(), 0);
  omitQuestionModel = true;
  const countBeforeRejectedModel = requests.length;
  await instruction.fill("Check the missing model.");
  await click("Send");
  await popup.getByRole("alert").filter({ hasText: /pi-question is unavailable/ }).waitFor();
  assert.equal(await instruction.textContent(), "Check the missing model.");
  assert.equal(requests.length, countBeforeRejectedModel);
  assert.deepEqual(removedSetupSessions, [createdSessions.at(-1).id]);
  omitQuestionModel = false;
  await instruction.fill("Busy request");
  await click("Send");
  await popup.getByRole("alert").filter({ hasText: /session busy/ }).waitFor();
  assert.equal(await instruction.textContent(), "Busy request");
  await instruction.fill("What is in the reader?");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  await click("Stop this request");
  await popup.getByText("This request was stopped.").waitFor();
  assert.deepEqual(cancels, [[requests.at(-1).sessionId, requests.at(-1).body.selection.request_id]]);
  const readerContext = JSON.parse(requests.at(-1).body.text.split("）：\n")[1])[0];
  assert.equal(readerContext.location.articleId, "doc");
  assert.equal(readerContext.location.attachmentKey, "TXT");
  assert.equal(readerContext.location.start, 0);
  assert.ok(readerContext.location.end > 20);

  await click("Discard");
  await page.setViewportSize({ width: 1400, height: 900 });
  await page.evaluate(async () => {
    const { openWikiEntryEditor } = await import("/src/app/workbench/workbench-store.ts");
    openWikiEntryEditor("wiki-test", { title: "Selection notes" });
  });
  const cell = page.locator('[data-cell-id="wiki-cell"]');
  await cell.locator(".wiki-md").getByText("Wiki baseline", { exact: true }).evaluate(node => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  });
  await page.locator(".wiki-selection-send:visible").getByRole("button", { name: "Ask", exact: true }).click();
  await instruction.fill("Explain the Wiki selection.");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  const wikiReadRequest = requests.at(-1);
  const wikiReadContext = JSON.parse(wikiReadRequest.body.text.split("）：\n")[1])[0];
  assert.equal(wikiReadContext.location.cellId, "wiki-cell");
  assert.equal(wikiReadContext.content, "Wiki baseline");
  finish(wikiReadRequest, "Wiki selection retained.");
  await popup.getByText("Wiki selection retained.").waitFor();
  await click("Discard");

  await cell.locator(".wiki-canvas-node-label").dblclick();
  const wikiInput = cell.locator(".cm-content");
  await wikiInput.click();
  await page.keyboard.press("Control+a");
  await click("Rewrite", toolbar);
  await instruction.fill("Rewrite the Wiki text.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  const wikiRequest = requests.at(-1);
  const wikiContext = JSON.parse(wikiRequest.body.text.split("）：\n")[1])[0];
  assert.equal(wikiContext.location.cellId, "wiki-cell");
  assert.equal(wikiContext.location.entryId, "wiki-test");
  finish(wikiRequest, JSON.stringify({ replacement: "Wiki updated" }));
  await click("Apply to selection");
  await wikiInput.getByText("Wiki updated", { exact: true }).waitFor();
  await page.keyboard.press("Control+z");
  await wikiInput.getByText("Wiki baseline", { exact: true }).waitFor();

  await page.evaluate(async () => {
    const { openEditor } = await import("/src/app/workbench/workbench-store.ts");
    openEditor({ kind: "reader", params: { articleId: "pdf-doc", title: "PDF document", attachmentKey: "PDF" } });
  });
  await page.locator('.reader-text-layer:visible').getByText("PDF selection fixture", { exact: true }).evaluate(node => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    node.closest(".reader-page-area").dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
  });
  await page.locator(".reader-selection-popup:visible").getByRole("button", { name: "Ask", exact: true }).click();
  await instruction.fill("Summarize the PDF selection.");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  const pdfRequest = requests.at(-1);
  const pdfContext = JSON.parse(pdfRequest.body.text.split("）：\n")[1])[0];
  assert.equal(pdfContext.location.page, 1);
  assert.ok(pdfContext.location.regions[0].rects.length > 0);
  finish(pdfRequest, "PDF source retained.");
  await popup.getByText("PDF source retained.").waitFor();
  await click("Discard");

  await page.evaluate(async () => {
    const { openEditor } = await import("/src/app/workbench/workbench-store.ts");
    openEditor({ kind: "acp-workspace-file", params: { workspaceId: "ws", path: "plot.png", writable: true } });
  });
  await page.getByTestId("acp-workspace-image").getByRole("button", { name: "Selection question", exact: true }).click();
  await instruction.fill("Describe this image.");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  const imageRequest = requests.at(-1);
  assert.equal(imageRequest.body.attachments[0].data, imageBytes.toString("base64"));
  const imageContext = JSON.parse(imageRequest.body.text.split("）：\n")[1])[0];
  assert.equal(imageContext.location.workspacePath, "/work/notes/plot.png");
  assert.equal(imageContext.content, "");
  finish(imageRequest, "Image source retained.");
  await popup.getByText("Image source retained.").waitFor();
  await click("Discard");

  await page.getByRole("button", { name: "Manuscripts", exact: true }).click();
  await page.getByRole("button", { name: /Selection manuscript/ }).click();
  const manuscriptLines = page.locator(".manuscript-monaco .view-line");
  await manuscriptLines.getByText("Evidence and discovery.", { exact: true }).click();
  await page.keyboard.press("Home");
  await page.keyboard.press("Shift+End");
  await click("Rewrite", toolbar);
  await instruction.fill("Rewrite the manuscript line.");
  await click("Send");
  await popup.getByText("Waiting for ACP", { exact: true }).waitFor();
  const manuscriptRequest = requests.at(-1);
  const manuscriptContext = JSON.parse(manuscriptRequest.body.text.split("）：\n")[1])[0];
  assert.equal(manuscriptContext.location.uri, "manuscript:paper/main.tex");
  assert.equal(manuscriptContext.location.ranges[0].startLineNumber, 2);
  assert.equal(manuscriptContext.content, "Evidence and discovery.");
  finish(manuscriptRequest, JSON.stringify({ replacement: "Evidence and results." }));
  await click("Apply to selection");
  await manuscriptLines.getByText("Evidence and results.", { exact: true }).waitFor();
  await page.keyboard.press("Control+z");
  await manuscriptLines.getByText("Evidence and discovery.", { exact: true }).waitFor();
  assert.equal(diskWrites, 0, "inline edits preserve the manuscript's explicit save flow");
  await click("Discard");

  await focus(opened.settings);
  await pick("Rewrite backend", "Direct text model");
  await pick("Text rewrite model", "fixture · rewrite:v1");
  await page.getByRole("button", { name: "Manuscripts", exact: true }).click();
  const selectManuscriptLine = async () => {
    await manuscriptLines.getByText("Evidence and discovery.", { exact: true }).click();
    await page.keyboard.press("Home");
    await page.keyboard.press("Shift+End");
    await click("Rewrite", toolbar);
  };
  const acpCount = createdSessions.length;
  await selectManuscriptLine();
  await instruction.fill("Cancel this direct rewrite.");
  await click("Send");
  await popup.getByText("Generating replacement", { exact: true }).waitFor();
  await click("Stop this request");
  await popup.getByText("This request was stopped.").waitFor();
  assert.equal(await popup.getByRole("button", { name: "Apply to selection" }).count(), 0);
  await click("Discard");

  await selectManuscriptLine();
  await instruction.fill("Rewrite with the configured text model.");
  await click("Send");
  await diff.waitFor();
  assert.match(await diff.textContent(), /Direct replacement\./);
  assert.equal(createdSessions.length, acpCount);
  assert.equal(directRequests.at(-1).provider, "fixture");
  assert.equal(directRequests.at(-1).model, "rewrite:v1");
  assert.match(directRequests.at(-1).text, /Evidence and discovery/);
  await manuscriptLines.getByText("Evidence and discovery.", { exact: true }).waitFor();
  await click("Apply to selection");
  await manuscriptLines.getByText("Direct replacement.", { exact: true }).waitFor();
  assert.equal(diskWrites, 0);

  await page.evaluate(async () => {
    const { openEditor } = await import("/src/app/workbench/workbench-store.ts");
    openEditor({ kind: "attachment", params: {
      articleId: "table-doc", attachmentKey: "table.csv", title: "Table document",
      filename: "table.csv", contentType: "text/csv", expectedHash: "table-hash",
    } });
  });
  const table = page.getByRole("table", { name: "Table preview" });
  await table.getByRole("button", { name: "value", exact: true }).click();
  assert.equal(await table.getByRole("cell").first().textContent(), "alpha");
  await table.getByRole("cell", { name: "alpha", exact: true }).evaluate(node => {
    const range = document.createRange();
    range.selectNodeContents(node);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
  });
  await click("Ask", toolbar);
  await instruction.fill("Explain this table cell.");
  await click("Send");
  await popup.getByText("Streaming answer", { exact: true }).waitFor();
  const tableRequest = requests.at(-1);
  const tableContext = JSON.parse(tableRequest.body.text.split("）：\n")[1])[0];
  assert.equal(tableContext.content, "alpha");
  assert.equal(tableContext.location.uri, "bib:table-doc/table.csv");
  assert.equal(tableContext.location.contentHash, "table-hash");
  assert.equal(tableContext.location.start.row, "2");
  assert.equal(tableContext.location.start.gridRow, "2");
  assert.equal(tableContext.location.start.column, "1");
  finish(tableRequest, "Table source retained.");
  await popup.getByText("Table source retained.").waitFor();
  assert.equal(createdSessions.length - removedSetupSessions.length, requests.length);
  for (const request of requests) {
    assert.equal(usedModels.get(request.sessionId), request.body.selection.intent === "rewrite" ? "claude-rewrite" : "pi-question");
  }
  assert.equal(new Set(requests.map(request => request.sessionId)).size, requests.length);
  assert.deepEqual(errors, []);
  console.log("PASS: Monaco, LaTeX and Wiki rewrites, streaming, turn isolation, conflict, PDF/TXT, image and sorted table sources, scoped cancellation");
} catch (error) {
  if (errors.length) console.error(errors);
  if (page) await page.screenshot({ path: "/tmp/autonomics-selection-failure.png" }).catch(() => {});
  throw error;
} finally {
  await browser?.close();
  vite.kill();
  mock.closeAllConnections();
  mock.close();
}


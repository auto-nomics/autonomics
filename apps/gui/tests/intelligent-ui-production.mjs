// Exercise the production chat entry point with live and restored text blocks.
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "node:http";
import { build } from "vite";
import { chromium } from "playwright";

const gui = fileURLToPath(new URL("..", import.meta.url));
const outDir = await mkdtemp(path.join(tmpdir(), "iui-production-"));
const demo = {
  attachment: {
    entry_id: "11111111-1111-4111-8111-111111111111",
    attachment_id: "22222222-2222-4222-8222-222222222222",
    filename: "Chat demo.tsx",
    mime: "application/vnd.autonomics.demo+tsx",
  },
  source: 'export default function Example() { return <p>Ready inside the demo</p>; }',
};
const demoPath = "/api/v1/wiki/entries/" + demo.attachment.entry_id + "/attachments/" + demo.attachment.attachment_id + "/demo";
const demoBlock = ["```wiki-demo", "wiki-demo://" + demo.attachment.entry_id + "/" + demo.attachment.attachment_id, "title Chat demo", "```"].join("\n");
const agent = "/root/math";
const assistantText = text => ({ role: "assistant", content: [{ type: "text", text }] });
let history = [assistantText("Ready to explore.")];
let browser, server, client;
let sequence = 0;
const emit = event => client.write(`id: ${++sequence}\nevent: agent\ndata: ${JSON.stringify({ agent, event })}\n\n`);
const mockSnapshot = {
  last_seq: 0,
  agents: [{ path: agent, agent_id: "math", status: "Idle" }],
  contexts: { [agent]: { id: "session", title: "Math", created_at: 1, last_active: 2 } },
  display_settings: { collapse_tool_calls: true, collapse_tool_results: true },
};

try {
  await build({ root: gui, configFile: path.join(gui, "vite.config.ts"),
    build: { outDir, emptyOutDir: true, copyPublicDir: false } });
  server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://localhost");
    const json = value => response.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify(value));
    switch (url.pathname) {
      case "/api/session":
        return json({});
      case "/api/v1/state":
        return json({ ...mockSnapshot, last_seq: sequence });
      case "/api/v1/agents/math/sessions/session/history":
        return json({ messages: history });
      case demoPath:
        return json(demo);
      case "/api/v1/events":
        response.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
        response.flushHeaders();
        client = response;
        request.on("close", () => { if (client === response) client = undefined; });
        return;
    }
    if (url.pathname.startsWith("/api/")) return json({});
    const pathname = url.pathname === "/" ? "/index.html" : url.pathname;
    const filename = path.join(outDir, pathname);
    const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html" };
    try {
      const data = await readFile(filename);
      response.writeHead(200, { "Content-Type": types[path.extname(filename)] ?? "application/octet-stream" }).end(data);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  browser = await chromium.launch({ executablePath: process.env.PDF_TEST_CHROMIUM || "/usr/bin/chromium", args: ["--no-sandbox"] });
  const page = await browser.newPage({ locale: "en-US", colorScheme: "light", viewport: { width: 1200, height: 850 } });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  const streamReady = page.waitForResponse("**/api/v1/events");
  await page.goto(`http://127.0.0.1:${server.address().port}`);
  await page.getByText("Ready to explore.", { exact: true }).waitFor();
  await streamReady;
  assert.ok(client, "gateway stream connected");

  // A wiki-demo fence stays pending while it streams and mounts only once closed.
  const lead = "Here is the stored demonstration.\n\n";
  // Break inside the attachment URI line, well before the closing fence, so
  // the first chunk is a genuinely unterminated fence.
  const full = lead + demoBlock;
  const split = full.indexOf("wiki-demo://") + "wiki-demo://".length + 8;
  emit({ TextDelta: full.slice(0, split) });
  await page.getByText("Loading the demo…", { exact: true }).waitFor();
  assert.equal(await page.getByRole("region", { name: "Chat demo" }).count(), 0, "an unclosed fence does not mount");
  emit({ TextDelta: full.slice(split) + "\n\nEnd of the visualization examples." });
  emit("Done");
  const demoRegion = page.getByRole("region", { name: "Chat demo" });
  await page.getByText("End of the visualization examples.", { exact: true }).waitFor();
  assert.equal(await page.locator("[data-slot='trace']").count(), 0, "text blocks require no tool trace");
  await demoRegion.frameLocator('iframe').frameLocator('iframe[title="Demo document"]')
    .getByText("Ready inside the demo", { exact: true }).waitFor();
  await demoRegion.getByRole("button", { name: "Stop demo" }).click();

  // An older generative-ui block is restored as inert source: it never executes.
  const legacy = "```generative-ui\n{\"jsFunctions\":\"window.ranLegacy = true\"}\n```";
  history = [assistantText(lead + demoBlock + "\n\n" + legacy)];
  await page.reload();
  await page.getByText("View source of an older visualization", { exact: true }).click();
  await page.locator("pre").getByText(/ranLegacy/).waitFor();
  assert.equal(await page.evaluate(() => window.ranLegacy), undefined, "legacy UI source is not executed");
  const restoredDemo = page.getByRole("region", { name: "Chat demo" });
  await restoredDemo.frameLocator('iframe').frameLocator('iframe[title="Demo document"]')
    .getByText("Ready inside the demo", { exact: true }).waitFor();
  assert.deepEqual(errors, []);
  console.log("Production Intelligent UI: streamed demo fences and inert legacy sources passed.");
} finally {
  await browser?.close();
  if (server) await new Promise(resolve => server.close(resolve));
  await rm(outDir, { recursive: true, force: true });
}

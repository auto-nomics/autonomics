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
const plot = {
  title: "Tangent and derivative",
  spec: [
    "x -3 3",
    'y -4 9 "Height"',
    'slider a -2 2 0.1 1 "Point on the curve"',
    'curve "Parabola" = x^2',
    'curve "Tangent" = 2*a*(x-a) + a^2',
    'point "Contact" = a, a^2',
    'readout "Tangent slope" = 2*a',
    'readout "Powers" = -2^2+2^3^2+2^-1',
  ].join("\n"),
};
const circle = {
  title: "Unit circle",
  spec: [
    "x -2 2",
    "y -2 2",
    "aspect equal",
    'slider a 0 tau pi/4 0 "Angle"',
    'parametric "Circle" 0 tau = cos(t), sin(t)',
    'point "Position" = cos(a), sin(a)',
    'readout "Undefined value" = sqrt(-1)',
  ].join("\n"),
};
const mathviz = ({ title, spec }, delimiter = "```") =>
  [delimiter + "mathviz", 'title "' + title + '"', spec, delimiter].join("\n");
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
const toolHistory = input => ({
  role: "user",
  content: [{ type: "tool_result", tool_use_id: "plot-1",
    content: JSON.stringify({ type: "autonomics.math_plot", version: 1, ...input }) }],
});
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

  const firstBlock = "Move the point to explore the derivative.\n\n" + mathviz(plot);
  const split = firstBlock.indexOf("2*a*(x-a)");
  emit({ TextDelta: firstBlock.slice(0, split) });
  await page.getByRole("status").getByText("Preparing the interactive plot…").waitFor();
  assert.equal(await page.getByRole("figure", { name: plot.title }).count(), 0);
  emit({ TextDelta: firstBlock.slice(split) });
  const figure = page.getByRole("figure", { name: plot.title });
  await figure.waitFor();
  assert.equal(await figure.locator("xpath=ancestor::*[@data-slot='trace']").count(), 0);
  const slider = figure.getByRole("slider", { name: "Point on the curve" });
  const slope = figure.locator("dl > div").filter({ hasText: "Tangent slope" }).locator("dd");
  assert.equal(await slope.innerText(), "2");
  assert.equal(await figure.locator("dl > div").filter({ hasText: "Powers" }).locator("dd").innerText(), "508.5");
  const graph = figure.getByRole("img", { name: "Graph of Tangent and derivative" });
  const before = await graph.evaluate(canvas => canvas.toDataURL());
  await slider.press("ArrowRight");
  assert.equal(await slope.innerText(), "2.2");
  const moved = await graph.evaluate(canvas => canvas.toDataURL());
  assert.notEqual(moved, before, "curve redraws when the slider changes");
  await page.getByRole("button", { name: /Color theme/ }).filter({ visible: true }).click();
  await page.waitForFunction(() => !document.documentElement.classList.contains("dark"));
  assert.equal(await slope.innerText(), "2.2");
  assert.notEqual(await graph.evaluate(canvas => canvas.toDataURL()), moved, "plot adopts the new theme");
  await figure.getByRole("button", { name: "Reset" }).click();
  assert.equal(await slope.innerText(), "2");
  await slider.press("ArrowRight");

  const secondBlock = "\n\nThe next example uses equal axis scales.\n\n" + mathviz(circle, "~~~~");
  emit({ TextDelta: secondBlock.slice(0, -1) });
  const circleFigure = page.getByRole("figure", { name: circle.title });
  await page.getByText("Preparing the interactive plot…", { exact: true }).waitFor();
  assert.equal(await circleFigure.count(), 0, "a shorter delimiter leaves the fence open");
  emit({ TextDelta: "~" });
  await circleFigure.getByRole("img", { name: "Graph of Unit circle" }).waitFor();
  assert.equal(await slope.innerText(), "2.2", "later text keeps an earlier plot's state");
  await circleFigure.getByText("(1, 0)", { exact: true }).waitFor();
  await circleFigure.getByRole("slider", { name: "Angle" }).press("ArrowRight");
  await circleFigure.getByText("(0.70710678, 0.70710678)", { exact: true }).waitFor();
  assert.equal(await circleFigure.locator("dd").innerText(), "Undefined");

  const invalid = { title: "Invalid plot", spec: '# invalid example\nreadout "Unsafe" = window.alert(1)' };
  const lastBlock = "\n\n" + mathviz(invalid) + "\n\n" + demoBlock + "\n\nEnd of the visualization examples.";
  const demoFenceEnd = lastBlock.lastIndexOf("```");
  emit({ TextDelta: lastBlock.slice(0, demoFenceEnd) });
  const demoRegion = page.getByRole("region", { name: "Chat demo" });
  await page.getByText("Loading the demo…", { exact: true }).waitFor();
  assert.equal(await demoRegion.count(), 0);
  emit({ TextDelta: lastBlock.slice(demoFenceEnd) });
  emit("Done");
  await page.getByText("End of the visualization examples.", { exact: true }).waitFor();
  assert.equal(await page.locator("[data-slot='trace']").count(), 0, "text blocks require no tool trace");
  const invalidRegion = page.getByRole("region", { name: invalid.title });
  assert.match(await invalidRegion.getByRole("alert").innerText(), /Line 3/);
  await invalidRegion.getByText("View plot specification", { exact: true }).click();
  assert.match(await invalidRegion.locator("pre").innerText(), /window\.alert/);
  await demoRegion.getByRole("button", { name: "Run demo" }).click();
  await demoRegion.frameLocator('iframe[title="Chat demo"]').frameLocator('iframe[title="Demo document"]')
    .getByText("Ready inside the demo", { exact: true }).waitFor();
  await demoRegion.getByRole("button", { name: "Stop demo" }).click();

  const legacy = "\`\`\`generative-ui\n{\"jsFunctions\":\"window.ranLegacy = true\"}\n\`\`\`";
  const historicalPlot = { ...plot, title: "Plot from a historical tool result" };
  history = [assistantText(firstBlock + secondBlock + lastBlock), toolHistory(historicalPlot), assistantText(legacy)];
  await page.reload();
  await figure.getByRole("slider").waitFor();
  assert.equal(await slope.innerText(), "2");
  await demoRegion.getByRole("button", { name: "Run demo" }).waitFor();
  await page.getByRole("figure", { name: historicalPlot.title }).getByRole("slider").waitFor();
  const oldSource = page.getByText("View source of an older visualization", { exact: true });
  await oldSource.click();
  await page.locator("pre").getByText(/ranLegacy/).waitFor();
  assert.equal(await page.evaluate(() => window.ranLegacy), undefined);
  assert.equal(await page.locator("iframe").count(), 0);
  assert.deepEqual(errors, []);
  console.log("Production Intelligent UI: streamed plots and demo attachments, validation and history passed.");
} finally {
  await browser?.close();
  if (server) await new Promise(resolve => server.close(resolve));
  await rm(outDir, { recursive: true, force: true });
}

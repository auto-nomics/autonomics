import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron } from "playwright";

async function serve(handler) {
  const server = createServer(handler);
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  return { server, origin: `http://127.0.0.1:${server.address().port}` };
}

const stateDir = await mkdtemp(join(tmpdir(), "autonomics-electron-test-"));
const agent = "/root/browser-test";
const token = "desktop-test-gateway-token";
const gateway = await serve(async (request, response) => {
  const pathname = new URL(request.url, "http://localhost").pathname;
  if (pathname.startsWith("/api/v1/")) {
    if (request.headers.authorization !== `Bearer ${token}`) {
      response.writeHead(401, { "Content-Type": "application/json" });
      return response.end('{"error":"Unauthorized"}');
    }
    if (pathname === "/api/v1/events") {
      response.writeHead(200, { "Content-Type": "text/event-stream" });
      return response.write(": connected\n\n");
    }
    response.writeHead(200, { "Content-Type": "application/json" });
    if (pathname === "/api/v1/state") return response.end(JSON.stringify({
      last_seq: 0, agents: [{ path: agent, agent_id: "browser-test", status: "Idle" }],
      contexts: { [agent]: { id: "main", title: "Main" } }, display_settings: {},
    }));
    if (pathname === "/api/v1/wiki/entries") return response.end('{"entries":[]}');
    if (pathname === "/api/v1/wiki/tasks") return response.end('{"tasks":[]}');
    if (pathname === "/api/v1/storage/agents") return response.end("[]");
    if (pathname.endsWith("/context")) return response.end(JSON.stringify({
      agent_id: "browser-test", active_context: { id: "main", title: "Main" },
    }));
    return response.end("{}");
  }
  const files = {
    "/": ["index.html", "text/html"],
    "/assets/gui.js": ["assets/gui.js", "text/javascript"],
    "/assets/gui.css": ["assets/gui.css", "text/css"],
    "/assets/gui.mjs": ["assets/gui.mjs", "text/javascript"],
  };
  const asset = files[pathname];
  if (!asset) {
    response.writeHead(404);
    return response.end();
  }
  response.writeHead(200, { "Content-Type": asset[1] });
  response.end(await readFile(new URL(`../dist/${asset[0]}`, import.meta.url)));
});
const fixture = await serve((request, response) => {
  response.writeHead(200, { "Content-Type": "text/html" });
  response.end(request.url === "/second"
    ? "<title>Second fixture</title><h1>Second page</h1>"
    : '<title>First fixture</title><p>Visible fixture text</p><input id="note"><a id="next" href="/second">Next</a>');
});

let app;
try {
  app = await _electron.launch({
    args: ["electron/main.cjs"],
    chromiumSandbox: true,
    env: {
      ...process.env,
      AUTONOMICS_STATE_DIR: stateDir,
      AUTONOMICS_HTTP_API_ADDR: new URL(gateway.origin).host,
      AUTONOMICS_HTTP_API_TOKEN: token,
    },
  });
  const shell = await app.firstWindow();
  await shell.setViewportSize({ width: 1280, height: 800 });
  shell.setDefaultTimeout(15000);
  shell.on("pageerror", error => console.error(error));
  await shell.locator(`[data-agent-workspace="${agent}"]`).waitFor();
  await shell.keyboard.press(process.platform === "darwin" ? "Meta+Shift+p" : "Control+Shift+p");
  await shell.getByPlaceholder("Run a command…").fill("Open Browser");
  await shell.getByText("Open Browser", { exact: true }).click();
  const address = shell.getByRole("textbox", { name: "Address" });
  await address.fill(fixture.origin);
  await address.press("Enter");
  await shell.getByLabel("First fixture").waitFor();
  await shell.getByRole("button", { name: `Share with ${agent}` }).click();
  await shell.getByText(`Shared with ${agent}`).waitFor();

  const descriptor = join(stateDir, "electron-browser.json");
  const { port, token: bridgeToken } = JSON.parse(await readFile(descriptor, "utf8"));
  const action = (input, caller = agent, bearer = bridgeToken) => fetch(`http://127.0.0.1:${port}/current-page`, {
    method: "POST",
    headers: { Authorization: `Bearer ${bearer}`, "Content-Type": "application/json" },
    body: JSON.stringify({ agent: caller, input }),
  });
  assert.equal((await action({ action: "read" }, "/root/other")).status, 403);
  assert.equal((await action({ action: "read" }, agent, "incorrect")).status, 403);
  const read = await (await action({ action: "read" })).json();
  assert.match(read.text, /Visible fixture text/);
  assert.equal(read.elements.find(element => element.tag === "input")?.selector, "#note");
  assert.equal((await action({ action: "type", url: read.url, selector: "#note", text: "Agent wrote this" })).status, 200);
  const guest = await app.evaluate(async ({ BrowserWindow }, backend) => {
    const view = BrowserWindow.getAllWindows()[0].contentView.children.at(-1);
    return {
      visible: view.getVisible(),
      value: await view.webContents.executeJavaScript("document.querySelector('#note').value"),
      appBridge: await view.webContents.executeJavaScript("typeof window.autonomicsBrowser"),
      desktopBridge: await view.webContents.executeJavaScript("typeof window.autonomicsDesktop"),
      gatewayBlocked: await view.webContents.executeJavaScript(
        `fetch(${JSON.stringify(`${backend}/api/v1/state`)}, {mode:'no-cors'}).then(() => false, () => true)`,
      ),
    };
  }, gateway.origin);
  assert.deepEqual(guest, { visible: true, value: "Agent wrote this", appBridge: "undefined", desktopBridge: "undefined", gatewayBlocked: true });

  assert.equal((await action({ action: "click", url: read.url, selector: "#next" })).status, 200);
  await shell.getByLabel("Second fixture").waitFor();
  assert.equal((await action({ action: "scroll", url: read.url, delta: 200 })).status, 400);
  const destination = join(stateDir, "export.txt");
  await app.evaluate(({ dialog }, filePath) => {
    dialog.showSaveDialog = async () => ({ canceled: false, filePath });
  }, destination);
  assert.equal(await shell.evaluate(() =>
    window.autonomicsDesktop.saveFile("export.txt", new TextEncoder().encode("desktop export"))), destination);
  assert.equal(await readFile(destination, "utf8"), "desktop export");
  await shell.getByRole("button", { name: "Stop sharing" }).click();
  await shell.getByText("Agent access off").waitFor();
  assert.equal((await action({ action: "read" })).status, 403);
  await assert.rejects(readFile(descriptor), { code: "ENOENT" });
  const acp = "acp:37e0a1c9-1aa5-42d3-910e-43950542890e";
  await shell.evaluate((recipient) => window.autonomicsBrowser.command("share", recipient), acp);
  assert.equal((await action({ action: "read" })).status, 403);
  const acpRead = await (await action({ action: "read" }, acp)).json();
  assert.equal(acpRead.title, "Second fixture");
  assert.equal((await action({ action: "scroll", url: acpRead.url, delta: 100 }, acp)).status, 200);
  await shell.getByRole("tab", { name: "Browser", exact: true }).locator("button").click();
  await shell.getByRole("textbox", { name: "Address" }).waitFor({ state: "detached" });
  assert.equal((await action({ action: "read" })).status, 403);
  assert.equal((await action({ action: "read" }, acp)).status, 403);
  console.log("Electron browser: desktop authentication, shared reads and actions, agent isolation, revocation");
} finally {
  await app?.close();
  gateway.server.close();
  gateway.server.closeAllConnections();
  fixture.server.close();
  await rm(stateDir, { recursive: true, force: true });
}

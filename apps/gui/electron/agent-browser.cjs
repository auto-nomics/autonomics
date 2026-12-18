const { randomBytes } = require("node:crypto");
const { createServer } = require("node:http");
const fs = require("node:fs/promises");
const path = require("node:path");

function pageOperation(input) {
  if (input.action === "read") {
    function selectorFor(element) {
      const parts = [];
      for (let node = element; node && node !== document.body; node = node.parentElement) {
        if (node.id) {
          const id = `#${CSS.escape(node.id)}`;
          if (document.querySelectorAll(id).length === 1) return [id, ...parts].join(" > ");
        }
        const siblings = Array.from(node.parentElement?.children ?? []).filter(child => child.localName === node.localName);
        parts.unshift(`${node.localName}:nth-of-type(${siblings.indexOf(node) + 1})`);
      }
      return ["body", ...parts].join(" > ");
    }
    const elements = Array.from(document.querySelectorAll("a[href], button, input, textarea, select, [role=button]"))
      .filter(element => element.getClientRects().length && getComputedStyle(element).visibility === "visible")
      .slice(0, 60)
      .map(element => ({
        tag: element.tagName.toLowerCase(),
        selector: selectorFor(element),
        name: element.getAttribute("name"),
        label: (element.getAttribute("aria-label") || element.innerText || element.getAttribute("placeholder") || "").slice(0, 140),
      }));
    return { url: location.href, title: document.title, text: document.body?.innerText.slice(0, 24000) ?? "", elements };
  }
  if (input.url !== location.href) throw new Error("Page changed. Read the current page before acting.");
  if (input.action === "scroll") {
    window.scrollBy(0, input.delta);
    return { scrolled: input.delta };
  }
  const element = document.querySelector(input.selector);
  if (!(element instanceof HTMLElement) || !element.getClientRects().length ||
      getComputedStyle(element).visibility !== "visible" || element.matches(":disabled")) {
    throw new Error("No visible enabled element matches the selector.");
  }
  element.scrollIntoView({ block: "center", inline: "nearest" });
  if (input.action === "click") {
    element.click();
    return { clicked: input.selector };
  }
  const prototype = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype
    : element instanceof HTMLInputElement && ["text", "search", "url", "tel", "email", "number"].includes(element.type)
      ? HTMLInputElement.prototype : null;
  if (!prototype || element.readOnly) throw new Error("Select an editable text field.");
  element.focus();
  Object.getOwnPropertyDescriptor(prototype, "value").set.call(element, input.text);
  element.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: input.text }));
  element.dispatchEvent(new Event("change", { bubbles: true }));
  return { typed: input.selector };
}

async function startAgentBrowser(page, stateDir, allowedPage) {
  const descriptor = path.join(stateDir, "electron-browser.json");
  const token = randomBytes(32).toString("hex");
  let agent = null;
  let busy = false;
  let updates = Promise.resolve();

  const server = createServer(async (request, response) => {
    const send = (status, value) => {
      response.writeHead(status, { "Content-Type": "application/json", "Cache-Control": "no-store" });
      response.end(JSON.stringify(value));
    };
    if (request.method !== "POST" || request.url !== "/current-page" ||
        request.headers.authorization !== `Bearer ${token}`) return send(403, { error: "Access denied" });
    let executing = false;
    try {
      let body = "";
      for await (const chunk of request) {
        body += chunk;
        if (body.length > 65536) return send(413, { error: "Request too large" });
      }
      const { agent: caller, input } = JSON.parse(body);
      if (!agent || caller !== agent) return send(403, { error: "Share the browser with this agent in the workbench first." });
      if (busy) return send(409, { error: "The browser is executing another action." });
      if (!input || !["read", "click", "type", "scroll"].includes(input.action) ||
          (["click", "type"].includes(input.action) && (typeof input.selector !== "string" || input.selector.length > 1024)) ||
          (input.action === "type" && (typeof input.text !== "string" || input.text.length > 4096)) ||
          (input.action === "scroll" && (!Number.isInteger(input.delta) || Math.abs(input.delta) > 4000))) {
        return send(400, { error: "Invalid browser action" });
      }
      if (!allowedPage(page.getURL()) || page.isLoadingMainFrame()) return send(409, { error: "Open a page and wait for it to finish loading." });
      busy = executing = true;
      // A dedicated world uses browser DOM APIs without sharing the page's JavaScript globals.
      const result = await page.executeJavaScriptInIsolatedWorld(1001, [{
        code: `(${pageOperation})(${JSON.stringify(input)})`,
      }], input.action !== "read");
      send(200, result);
    } catch (error) {
      send(400, { error: error.message });
    } finally {
      if (executing) busy = false;
    }
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const port = server.address().port;

  function share(nextAgent) {
    if (nextAgent !== null && (typeof nextAgent !== "string" || (!nextAgent.startsWith("/") && !/^acp:[0-9a-f-]{36}$/.test(nextAgent)) || nextAgent.length > 512)) {
      return Promise.reject(new Error("Select an agent first."));
    }
    agent = nextAgent;
    const update = updates.catch(() => {}).then(async () => {
      if (nextAgent === null) {
        const current = await fs.readFile(descriptor, "utf8").catch(() => "");
        if (current && JSON.parse(current).token === token) await fs.rm(descriptor, { force: true });
        return;
      }
      await fs.mkdir(stateDir, { recursive: true, mode: 0o700 });
      const temporary = `${descriptor}.${token}`;
      try {
        await fs.writeFile(temporary, JSON.stringify({ port, token }), { mode: 0o600 });
        await fs.rename(temporary, descriptor);
      } finally {
        await fs.rm(temporary, { force: true });
      }
    });
    updates = update;
    return update;
  }

  return { port, share, get agent() { return agent; }, async close() {
    server.close();
    await share(null);
  } };
}

module.exports = { startAgentBrowser };

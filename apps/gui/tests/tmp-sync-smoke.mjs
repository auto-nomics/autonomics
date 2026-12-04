// Temporary: does moving the cursor in the editor scroll the PDF preview?
import { chromium } from "playwright";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { readFileSync } from "node:fs";

const fixture = JSON.parse(readFileSync("/tmp/fx.json", "utf8"));
const origin = "http://127.0.0.1:1447";
const server = spawn(
  process.execPath,
  ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", "1447", "--strictPort"],
  { stdio: ["ignore", "pipe", "pipe"] },
);
let output = "";
server.stdout.on("data", (v) => (output += v));
server.stderr.on("data", (v) => (output += v));
let browser;
const project = { id: "p1", title: "Sync check", main_file: "main.tex", article_ids: [], created_at: "2026-11-15", updated_at: "2026-11-15" };
const withMap = process.env.NO_MAP !== "1";

try {
  for (let i = 0; !output.includes(origin); i++) {
    if (i > 200 || server.exitCode !== null) throw new Error(output);
    await new Promise((r) => setTimeout(r, 50));
  }
  browser = await chromium.launch({ executablePath: "/usr/bin/chromium", args: ["--no-sandbox"] });
  const page = await browser.newPage({ viewport: { width: 1600, height: 960 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => { if (m.text().startsWith("DBGSYNC") || m.type() === "error") console.log(m.text().slice(0, 300)); });
  const pdf = Buffer.from(fixture.pdf, "base64");
  await page.addInitScript(() => localStorage.setItem("manuscripts.livePreview", "0"));
  await page.route(`${origin}/`, (route) =>
    route.fulfill({ contentType: "text/html", body: '<html><body style="margin:0"></body></html>' }),
  );
  await page.route("**/api/v1/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/api/v1/bib/manuscripts") return route.fulfill({ json: [project] });
    if (path === "/api/v1/bib/manuscripts/p1")
      return route.fulfill({
        json: {
          project,
          files: [
            { path: "main.tex", content: fixture.tex, revision: 1, updated_at: "2026-11-15" },
            { path: "references.bib", content: "", revision: 1, updated_at: "2026-11-15" },
          ],
          assets: [],
          cited_count: 0,
          snapshot: "s1",
          git: true,
          synctex_base64: withMap ? fixture.synctex : null,
        },
      });
    if (path.endsWith("/builds/latest"))
      return route.fulfill({
        json: {
          id: "b1",
          status: "succeeded",
          main_file: "main.tex",
          log: "",
          diagnostics: [],
          source_revisions: {},
          created_at: "2026-11-15",
          synctex: withMap,
          synctex_base64: withMap ? fixture.synctex : null,
        },
      });
    if (path.endsWith("/builds/b1/pdf"))
      return route.fulfill({ contentType: "application/pdf", body: pdf });
    return route.fulfill({ status: 404, json: { error: `unmocked ${path}` } });
  });
  await page.goto(origin);
  await page.evaluate(async () => {
    await import("/src/app.css");
    (await import("/src/lib/theme.ts")).setThemeMode("light");
    const { default: refresh } = await import("/@react-refresh");
    refresh.injectIntoGlobalHook(window);
    window.$RefreshReg$ = () => {};
    window.$RefreshSig$ = () => (type) => type;
    window.__vite_plugin_react_preamble_installed__ = true;
    const { mountManuscripts } = await import("/tests/manuscripts-mount.tsx");
    mountManuscripts();
  });
  await page.getByRole("button", { name: /Sync check/ }).click();
  const editor = page.getByRole("textbox", { name: "LaTeX source main.tex" });
  await editor.waitFor();
  await page.waitForFunction(() => document.querySelector('.manuscript-page canvas[data-rendered="true"]'), null, { timeout: 30000 });
  const state = () =>
    page.evaluate(() => ({
      page: document.querySelector(".manuscript-pagination")?.textContent?.trim(),
      top: Math.round(document.querySelector(".manuscript-paper-scroll")?.scrollTop ?? -1),
      rendered: document.querySelectorAll('.manuscript-page canvas[data-rendered="true"]').length,
      pages: document.querySelectorAll(".manuscript-page").length,
    }));
  console.log("initial", JSON.stringify(await state()));

  // Put the caret on a line deep in the document by clicking its text.
  const caretOn = async (text) => {
    const box = await page.evaluate((needle) => {
      const walker = document.createTreeWalker(document.querySelector(".manuscript-source .view-lines"), NodeFilter.SHOW_TEXT);
      let node;
      while ((node = walker.nextNode())) {
        const at = node.textContent.indexOf(needle);
        if (at >= 0) {
          const range = document.createRange();
          range.setStart(node, at + 2);
          range.setEnd(node, at + 3);
          const rect = range.getBoundingClientRect();
          return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
        }
      }
      return null;
    }, text);
    assert.ok(box, `text not visible: ${text}`);
    await page.mouse.click(box.x, box.y);
  };
  await editor.focus();
  await editor.evaluate((element) => element.scrollIntoView());
  // Use keyboard navigation so the caret lands on known lines without scrolling issues.
  await page.keyboard.press("Control+Home");
  await page.waitForTimeout(600);
  console.log("caret line 1", JSON.stringify(await state()));

  // Move down 90 lines (the fixture has one block every 2 lines).
  for (let i = 0; i < 90; i++) await page.keyboard.press("ArrowDown");
  await page.waitForTimeout(2200);
  const deep = await state();
  console.log("caret line 91", JSON.stringify(deep));
  await page.keyboard.press("Control+Home");
  await page.waitForTimeout(2200);
  const home = await state();
  console.log("back at line 1", JSON.stringify(home));
  assert.deepEqual(errors, []);
  if (withMap) {
    assert.ok(deep.top > 1000, `preview did not follow the cursor: ${JSON.stringify(deep)}`);
    assert.ok(home.top < 200, `preview did not return to the top: ${JSON.stringify(home)}`);
    console.log("PASS cursor sync follows the caret");
  } else console.log("NO_MAP run: no assertion");
} finally {
  await browser?.close();
  server.kill();
  if (server.exitCode === null) await once(server, "exit");
}

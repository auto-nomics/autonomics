import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { chromium } from "playwright";
import * as xlsx from "xlsx";

const port = 1497;
const origin = `http://127.0.0.1:${port}`;
const vite = spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", String(port), "--strictPort", "--bypass-lock"]);
let output = "";
vite.stdout.on("data", (chunk) => { output += chunk; });
vite.stderr.on("data", (chunk) => { output += chunk; });

const rowCount = 35_000;
const large = Buffer.from(
  "id\tlabel\tnotes\r\n" +
  Array.from({ length: rowCount }, (_, index) => `${index}\tentry-${index}\t"quoted\ttext\nsecond line"\r\n`).join(""),
);
const workbook = xlsx.utils.book_new();
xlsx.utils.book_append_sheet(workbook, xlsx.utils.aoa_to_sheet([["sample"], ["worksheet first"]]), "First");
xlsx.utils.book_append_sheet(workbook, xlsx.utils.aoa_to_sheet([["sample"], ["worksheet second"]]), "Second");
const fixtures = {
  excel: xlsx.write(workbook, { type: "buffer", bookType: "xlsx" }),
  wide: Buffer.from([
    Array.from({ length: 350 }, (_, index) => `header-${index}`).join(","),
    Array.from({ length: 350 }, (_, index) => `value-${index}`).join(","),
  ].join("\n")),
  small: Buffer.from('\uFEFF"sample\nname";value\r\n"beta; one";20\r\nalpha;3\r\n'),
  large,
  empty: Buffer.alloc(0),
};
let requests = [];
let changeNextRange = false;
let browser;
try {
  for (let attempt = 0; !output.includes(origin); attempt += 1) {
    if (vite.exitCode !== null || attempt > 100) throw new Error(output);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  browser = await chromium.launch({
    executablePath: process.env.PDF_TEST_CHROMIUM || (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined),
    args: ["--no-sandbox"],
  });
  const page = await browser.newPage({ viewport: { width: 920, height: 500 } });
  const pageErrors = [];
  page.on("pageerror", (error) => pageErrors.push(error.message));
  await page.route(`${origin}/`, (route) => route.fulfill({
    contentType: "text/html", body: '<html><body style="height:100vh;display:flex;margin:0"></body></html>',
  }));
  await page.route("**/api/v1/bib/articles/paper/attachments/*/raw*", (route) => {
    const request = route.request();
    const [, key] = new URL(request.url()).pathname.match(/attachments\/([^/]+)\/raw$/);
    const data = fixtures[key];
    const range = request.headers().range;
    const hash = new URL(request.url()).searchParams.get("expected_hash");
    requests.push({ key, method: request.method(), range, hash });
    const headers = { etag: `"${key}-hash"`, "content-type": "text/plain", "accept-ranges": "bytes" };
    if (request.method() === "HEAD") {
      return route.fulfill({ headers: { ...headers, "content-length": String(data.length) } });
    }
    if (key === "excel") return route.fulfill({ headers, body: data });
    assert.equal(hash, `${key}-hash`);
    if (changeNextRange) {
      changeNextRange = false;
      return route.fulfill({ status: 409 });
    }
    const [, first, last] = range.match(/^bytes=(\d+)-(\d+)$/);
    const body = data.subarray(Number(first), Number(last) + 1);
    return route.fulfill({ status: 206, headers: {
      ...headers,
      "content-range": `bytes ${first}-${last}/${data.length}`,
      "content-length": String(body.length),
    }, body });
  });
  await page.goto(origin);
  await page.evaluate(async () => {
    await import("/src/app.css");
    const { default: refresh } = await import("/@react-refresh");
    refresh.injectIntoGlobalHook(window);
    window.$RefreshReg$ = () => {};
    window.$RefreshSig$ = () => (type) => type;
    window.__vite_plugin_react_preamble_installed__ = true;
    const { mountTablePreview } = await import("/tests/attachment-table-preview-mount.tsx");
    window.openFixture = await mountTablePreview(document.body);
  });

  await page.evaluate(() => document.documentElement.classList.add("dark"));
  await page.evaluate(() => window.openFixture("small", "samples.csv", "text/csv"));
  await page.getByRole("cell", { name: "beta; one" }).waitFor();
  const sampleHeader = page.getByRole("columnheader").filter({ has: page.getByRole("button", { name: "sample name" }) });
  const valueHeader = page.getByRole("columnheader").filter({ has: page.getByRole("button", { name: "value" }) });
  assert.ok((await sampleHeader.boundingBox()).width > (await valueHeader.boundingBox()).width);
  assert.ok(await valueHeader.evaluate((node) => {
    const style = getComputedStyle(node);
    return style.borderRightWidth === "1px" && !style.borderRightColor.endsWith(" / 0)");
  }));
  const handle = page.getByRole("separator", { name: "Resize column 2" });
  const originalWidth = Number(await handle.getAttribute("aria-valuenow"));
  await handle.focus();
  await page.keyboard.press("Shift+ArrowRight");
  assert.equal(Number(await handle.getAttribute("aria-valuenow")), originalWidth + 40);
  await page.keyboard.press("Home");
  assert.equal(Number(await handle.getAttribute("aria-valuenow")), originalWidth);
  await page.getByRole("button", { name: "value" }).click();
  assert.equal(await page.getByRole("cell").first().textContent(), "alpha");
  await page.getByRole("searchbox", { name: "Filter rows" }).fill("beta");
  assert.equal(await page.getByRole("cell").first().textContent(), "beta; one");
  await page.getByRole("combobox", { name: "Delimiter" }).click();
  await page.getByRole("option", { name: "Comma", exact: true }).click();
  await page.getByRole("combobox", { name: "Delimiter" }).click();
  await page.getByRole("option", { name: "Auto detect", exact: true }).click();
  await page.getByRole("cell", { name: "alpha" }).waitFor();
  assert.equal(requests.length, 2);

  requests = [];
  changeNextRange = true;
  await page.evaluate(() => window.openFixture("large", "readings.tsv", "text/tab-separated-values"));
  await page.getByRole("button", { name: "Retry" }).click();
  await page.getByRole("cell", { name: "entry-0", exact: true }).waitFor();
  const table = page.getByRole("table", { name: "Table preview" });
  const scroll = page.getByTestId("csv-scroll");
  assert.equal(await table.getAttribute("aria-rowcount"), String(rowCount + 1));
  if (process.env.ATTACHMENT_TABLE_SCREENSHOT) {
    await page.screenshot({ path: process.env.ATTACHMENT_TABLE_SCREENSHOT });
  }
  assert.ok(await table.getByRole("row").count() < 50);
  const reads = requests.length;
  await scroll.evaluate((node) => { node.scrollTop = 28 * 28_000; });
  await table.getByRole("cell", { name: "entry-28000", exact: true }).waitFor();
  assert.ok(requests.length > reads);
  assert.ok(requests.slice(reads).every(({ range }) => range));
  const header = await table.getByRole("columnheader", { name: "label" }).boundingBox();
  assert.ok(Math.abs(header.y - (await scroll.boundingBox()).y) < 1);
  assert.equal(await table.getByRole("columnheader", { name: "label" }).count(), 1);

  await page.evaluate(() => window.openFixture("wide", "wide.csv", "text/csv"));
  await page.getByRole("cell", { name: "value-0", exact: true }).waitFor();
  assert.ok(await table.getByRole("columnheader").count() < 25);
  await scroll.evaluate((node) => { node.scrollLeft = node.scrollWidth; });
  await page.getByRole("cell", { name: "value-349", exact: true }).waitFor();
  const gutter = await table.getByRole("columnheader", { name: "#" }).boundingBox();
  assert.ok(Math.abs(gutter.x - (await scroll.boundingBox()).x) < 1);

  await page.evaluate(() => window.openFixture("excel", "sheets.xlsx", "application/octet-stream"));
  await page.getByRole("cell", { name: "worksheet first" }).waitFor();
  await page.getByRole("tab", { name: "Second" }).click();
  await page.getByRole("cell", { name: "worksheet second" }).waitFor();

  await page.evaluate(() => window.openFixture("empty", "empty.csv", "text/csv"));
  await page.getByText("This file has no rows to show.").waitFor();
  assert.deepEqual(requests.filter(({ key }) => key === "empty").map(({ method }) => method), ["HEAD"]);
  assert.deepEqual(pageErrors, []);
  console.log("Attachment table preview passed");
} finally {
  await browser?.close();
  vite.kill();
}

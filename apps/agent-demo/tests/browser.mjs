import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { chromium } from "playwright";

const executablePath = process.env.CHROMIUM_PATH || (existsSync("/usr/bin/chromium") ? "/usr/bin/chromium" : undefined);
const browser = await chromium.launch({ executablePath, args: ["--no-sandbox"] });
const demo = new URL("../dist/index.html", import.meta.url).href;
const errors = [];
const external = [];

async function open(options) {
  const page = await browser.newPage(options);
  page.on("pageerror", error => errors.push(error.message));
  page.on("request", request => {
    if (/^https?:/.test(request.url())) external.push(request.url());
  });
  await page.goto(demo);
  await page.getByRole("heading", { name: "波的干涉" }).waitFor();
  return page;
}

try {
  const desktop = await open({ viewport: { width: 1280, height: 900 }, reducedMotion: "no-preference" });
  const phase = desktop.getByRole("slider", { name: "相位差" });
  const result = desktop.locator(".ad-readout strong");
  const combined = desktop.locator('path[aria-label="合成波"]');
  assert.ok(await desktop.locator(".ad-axis .tick").count() > 4);
  assert.equal(await result.innerText(), "1.75");
  const before = await combined.getAttribute("d");
  await desktop.getByRole("button", { name: "反相抵消" }).click();
  await desktop.waitForFunction(() => {
    const phase = Number(document.querySelector('input[type="range"]').value);
    return phase > 0 && phase < 180;
  });
  await result.getByText("0.00", { exact: true }).waitFor();
  assert.notEqual(await combined.getAttribute("d"), before);
  await phase.press("ArrowLeft");
  assert.equal(await phase.getAttribute("aria-valuetext"), "179°");
  assert.equal(await result.innerText(), "0.02");
  assert.equal(await desktop.getByRole("button", { name: "反相抵消" }).getAttribute("aria-pressed"), "false");
  await desktop.getByRole("button", { name: "重置" }).click();
  assert.equal(await result.innerText(), "1.75");

  await desktop.getByRole("button", { name: "播放" }).click();
  await desktop.getByRole("button", { name: "错开四分之一周期", pressed: true }).waitFor();
  await desktop.getByRole("button", { name: "暂停" }).click();
  const paused = await phase.inputValue();
  await desktop.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.equal(await phase.inputValue(), paused, "pause leaves the current interpolation value in place");
  await desktop.getByRole("button", { name: "播放" }).click();
  await desktop.getByRole("button", { name: "反相抵消", pressed: true }).waitFor();
  await result.getByText("0.00", { exact: true }).waitFor();

  const mobile = await open({ viewport: { width: 360, height: 820 }, reducedMotion: "reduce" });
  assert.equal(await mobile.evaluate(() => document.documentElement.scrollWidth), 360);
  await mobile.getByRole("button", { name: "错开四分之一周期" }).click();
  assert.equal(await mobile.getByRole("slider", { name: "相位差" }).getAttribute("aria-valuetext"), "90°");
  assert.equal(await mobile.locator(".ad-readout strong").innerText(), "1.41");
  assert.deepEqual(errors, []);
  assert.deepEqual(external, [], "the standalone file loads no network dependencies");
  console.log("Agent Demo: offline HTML, D3 charts, sliders, animated steps, pause and reduced motion passed.");
} finally {
  await browser.close();
}

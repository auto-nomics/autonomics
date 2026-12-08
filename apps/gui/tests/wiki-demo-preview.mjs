import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "playwright";

const entry = new URL("../../../crates/runtime/", import.meta.url);
const script = await readFile(new URL("assets/wiki-demo-preview.js", entry), "utf8");
const shell = await readFile(new URL("assets/wiki-demo-preview.html", entry), "utf8");
const browser = await chromium.launch({
  executablePath: process.env.PDF_TEST_CHROMIUM || "/usr/bin/chromium",
  args: ["--no-sandbox"],
});
try {
  const page = await browser.newPage({ viewport: { width: 800, height: 600 } });
  const cdp = await page.context().newCDPSession(page);
  async function preview(source, delay = 0, actions = []) {
    await page.goto("about:blank");
    await page.setContent(shell);
    const { exceptionDetails, result } = await cdp.send("Runtime.evaluate", {
      expression: `(() => {
        ${script}
        window.demoPreviewState = { status: "loading", consoleErrors: [] };
        window.startWikiDemoPreview(${JSON.stringify(source)}, ${delay}, window.demoPreviewState, ${JSON.stringify(actions)});
        return true;
      })()`,
      returnByValue: true,
    });
    assert.equal(exceptionDetails, undefined);
    assert.equal(result.value, true);
    await page.waitForFunction(() => window.demoPreviewState.status !== "loading");
    return page.evaluate(() => window.demoPreviewState);
  }

  const ready = await preview(`
    import { Demo, Panel } from "@autonomics/agent-demo";
    import { useEffect, useState } from "react";
    export default function Example() {
      const [label, setLabel] = useState("First frame");
      useEffect(() => {
        const timer = setTimeout(() => setLabel("Later frame"), 100);
        return () => clearTimeout(timer);
      }, []);
      return <Demo title="Preview"><Panel>{label}</Panel></Demo>;
    }
  `, 250);
  assert.equal(ready.status, "ready");
  assert.equal(ready.interaction, null);
  assert.ok(ready.height > 0);
  assert.ok(await page.frameLocator('iframe[title="Demo preview"]').frameLocator('iframe[title="Demo document"]')
    .getByText("Later frame", { exact: true }).isVisible());
  assert.equal((await page.screenshot()).subarray(0, 8).toString("hex"), "89504e470d0a1a0a");

  assert.equal((await preview("export default function (")).status, "error");
  const runtimeError = await preview('export default function Demo() { throw new Error("render failure"); }');
  assert.equal(runtimeError.status, "error");
  assert.match(runtimeError.error, /render failure/);

  const waveSource = await readFile(new URL("../../agent-demo/src/examples/wave-interference.tsx", import.meta.url), "utf8");
  const wave = waveSource.replace('"../index"', '"@autonomics/agent-demo"') + "\nexport default WaveInterference;\n";
  const initial = await preview(wave);
  assert.deepEqual(initial.interaction.state, { phaseDegrees: 0, secondAmplitude: 0.75, step: 0, playing: false });
  assert.equal(initial.interaction.observations.resultantAmplitude, 1.75);
  assert.deepEqual(initial.interaction.actions.map(action => action.name), ["setPhase", "setAmplitude", "reset"]);

  const outOfPhase = [
    { name: "setPhase", input: 180 },
    { name: "setAmplitude", input: 1 },
  ];
  const cancelled = await preview(wave, 0, outOfPhase);
  assert.deepEqual(cancelled.interaction.state, { phaseDegrees: 180, secondAmplitude: 1, step: -1, playing: false });
  assert.ok(cancelled.interaction.observations.resultantAmplitude < 1e-12);
  const frame = page.frameLocator('iframe[title="Demo preview"]').frameLocator('iframe[title="Demo document"]');
  assert.equal(await frame.getByText("0.00", { exact: true }).count(), 1);
  assert.equal((await page.screenshot()).subarray(0, 8).toString("hex"), "89504e470d0a1a0a");

  const reset = await preview(wave, 0, [...outOfPhase, { name: "reset" }]);
  assert.deepEqual(reset.interaction.state, initial.interaction.state);
  const invalid = await preview(wave, 0, [{ name: "setPhase", input: 361 }]);
  assert.equal(invalid.status, "error");
  assert.match(invalid.error, /Phase must be a number/);
  const unknown = await preview(wave, 0, [{ name: "toString" }]);
  assert.match(unknown.error, /Unknown demo action/);
  console.log("Wiki demo preview: PNG, runtime diagnostics, wave state, actions and reset passed.");
} finally {
  await browser.close();
}

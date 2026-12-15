// Verifies adaptive width collapsing & vertical overflow list for the Wiki canvas creation dock.
// Run with: node tests/wiki-canvas-dock.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1453';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1453', '--strictPort', '--bypass-lock'],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

let output = '';
let browser;
const errors = [];
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });

try {
  for (let n = 0; !output.includes(origin); n++) {
    if (server.exitCode !== null || n > 1200) throw new Error(output);
    await new Promise((r) => setTimeout(r, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined),
    args: ['--no-sandbox'],
  });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(15000);
  page.setDefaultNavigationTimeout(60000);
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error('PAGE ERROR', e.stack);
  });

  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'zh');
  });

  const now = Math.floor(Date.now() / 1000);
  const entry = {
    id: '22222222-2222-4222-8222-222222222222',
    title: '自适应工具栏测试',
    alias: [],
    tags: [],
    content: '初始段落',
    ctime: now,
    mtime: 1,
    cells: [
      { id: 'c-md', position: 0, kind: 'md', body: '初始段落', stored: false, layout: { x: 0, y: 0, width: 420 } },
    ],
    edges: [],
  };
  let nextCellSeq = 1;

  await page.route(`${origin}/api/session`, (r) => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace(/^\/api\/v1/, '');
    const method = req.method();
    const body = req.postData() ? JSON.parse(req.postData()) : undefined;

    if (path === '/state') {
      return route.fulfill({
        json: {
          last_seq: 0,
          agents: [],
          contexts: {},
          display_settings: {
            collapse_thinking: false,
            collapse_tool_calls: false,
            collapse_tool_results: false,
          },
          model_catalog: { providers: [], models: [], groups: [], active_model: null },
        },
      });
    }
    if (path === '/status' || path === '/gateway/status') return route.fulfill({ json: { status: 'ok', running: true, version: 'test', uptime_secs: 1 } });
    if (path === '/agents' || path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/model-config') return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
    if (path === '/model-groups') return route.fulfill({ json: { groups: [] } });
    if (path === '/embedding-config') return route.fulfill({ json: { enabled: false, base_url: '', model: '', batch_size: 32, timeout_secs: 30 } });
    if (path === '/auth/chatgpt/status' || path === '/auth/gemini/status') return route.fulfill({ json: { logged_in: false } });
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 } });
    if (path === '/acp/presets' || path === '/acp/harnesses' || path === '/acp/sessions') return route.fulfill({ json: [] });
    if (path === '/wiki/entries' && method === 'GET') {
      return route.fulfill({
        json: { entries: [{ id: entry.id, title: entry.title, alias: [], tags: [], ctime: entry.ctime, mtime: entry.mtime }], total: 1 },
      });
    }
    if (path === '/wiki/graph') return route.fulfill({ json: { nodes: [], edges: [] } });
    if (path === `/wiki/entries/${entry.id}` && method === 'GET') return route.fulfill({ json: entry });
    if (path === `/wiki/entries/${entry.id}/cells`) {
      if (method === 'PUT') {
        entry.cells = (body.cells ?? []).map((cell, i) => ({
          ...cell,
          id: cell.id ?? `c-new-${nextCellSeq++}`,
          position: i,
          stored: Boolean(cell.stored),
          layout: cell.layout ?? {},
        }));
        if (body.edges) entry.edges = body.edges;
        entry.mtime += 1;
      }
      return route.fulfill({ json: { id: entry.id, mtime: entry.mtime, cells: entry.cells, edges: entry.edges } });
    }
    if (path === `/wiki/entries/${entry.id}/canvas` && method === 'PATCH') {
      return route.fulfill({ json: { id: entry.id, mtime: entry.mtime, edges: entry.edges } });
    }
    if (path === `/wiki/entries/${entry.id}/links`) return route.fulfill({ json: { in_links: [], out_links: [] } });
    if (path === `/wiki/entries/${entry.id}/mentions`) return route.fulfill({ json: { mentions: [] } });
    if (path === `/wiki/entries/${entry.id}/attachments`) return route.fulfill({ json: { attachments: [] } });
    if (path === `/wiki/entries/${entry.id}/versions`) return route.fulfill({ json: { versions: [] } });
    if (path === '/wiki/tasks') return route.fulfill({ json: { tasks: [] } });
    if (path === '/wiki/artifacts') return route.fulfill({ json: { artifacts: [] } });
    if (path === '/wiki/recycle') return route.fulfill({ json: { items: [] } });

    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  await page.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  await page.getByRole('button', { name: /自适应工具栏测试/ }).first().click();
  await page.getByRole('heading', { name: '自适应工具栏测试' }).first().waitFor();

  const dock = page.locator('.wiki-canvas-dock');
  const wrapper = page.locator('.wiki-canvas-wrapper');
  const trigger = dock.locator('[data-dock-overflow-trigger="true"]');
  const menu = dock.locator('[data-dock-overflow-menu="true"]');
  await dock.waitFor();

  const inspectDock = async () =>
    page.evaluate(() => {
      const w = document.querySelector('.wiki-canvas-wrapper');
      const d = document.querySelector('.wiki-canvas-dock');
      const directBtns = Array.from(d.querySelectorAll(':scope > button.wiki-canvas-dock-btn:not([data-dock-overflow-trigger])'));
      const trig = d.querySelector('[data-dock-overflow-trigger="true"]');
      const overflowMenu = d.querySelector('[data-dock-overflow-menu="true"]');
      const menuBtns = overflowMenu ? Array.from(overflowMenu.querySelectorAll('button.wiki-canvas-dock-overflow-item')) : [];
      const wRect = w.getBoundingClientRect();
      const dRect = d.getBoundingClientRect();
      const mRect = overflowMenu ? overflowMenu.getBoundingClientRect() : null;
      return {
        wrapperWidth: Math.round(wRect.width),
        wrapperLeft: Math.round(wRect.left),
        wrapperRight: Math.round(wRect.right),
        wrapperTop: Math.round(wRect.top),
        dockWidth: Math.round(dRect.width),
        dockHeight: Math.round(dRect.height),
        dockLeft: Math.round(dRect.left),
        dockRight: Math.round(dRect.right),
        directCount: directBtns.length,
        directLabels: directBtns.map((b) => b.textContent?.trim()),
        hasTrigger: Boolean(trig),
        menuOpen: Boolean(overflowMenu),
        menuFlexDir: overflowMenu ? getComputedStyle(overflowMenu).flexDirection : null,
        menuLabels: menuBtns.map((b) => b.textContent?.trim()),
        menuRect: mRect
          ? {
              left: Math.round(mRect.left),
              right: Math.round(mRect.right),
              top: Math.round(mRect.top),
              bottom: Math.round(mRect.bottom),
            }
          : null,
      };
    });

  // 1. Wide viewport: all 9 tools directly visible on one single row, no overflow trigger.
  const wide = await inspectDock();
  assert.equal(wide.directCount, 9, `expected all 9 tools on wide viewport, got ${JSON.stringify(wide)}`);
  assert.equal(wide.hasTrigger, false, 'wide viewport should not show overflow trigger');
  assert.ok(wide.dockHeight < 48, `expected single-line dock height < 48px, got ${wide.dockHeight}`);
  assert.ok(wide.dockLeft >= wide.wrapperLeft && wide.dockRight <= wide.wrapperRight, 'dock must fit inside wrapper');

  // Helper to resize canvas wrapper width directly (simulating split panes / narrower window).
  const setWrapperWidth = async (widthPx) => {
    await page.evaluate((w) => {
      const el = document.querySelector('.wiki-canvas-wrapper');
      el.style.flex = '0 0 auto';
      el.style.width = `${w}px`;
    }, widthPx);
    await page.waitForTimeout(80);
  };

  // 2. Medium width (~420px): fewer tools visible + overflow trigger present.
  await setWrapperWidth(420);
  const medium = await inspectDock();
  assert.ok(medium.directCount > 0 && medium.directCount < 9, `expected partial collapse at 420px, got ${JSON.stringify(medium)}`);
  assert.equal(medium.hasTrigger, true, 'expected overflow trigger at 420px');
  assert.ok(medium.dockHeight < 48, `expected single-line dock at 420px, got ${medium.dockHeight}`);
  assert.ok(medium.dockLeft >= medium.wrapperLeft && medium.dockRight <= medium.wrapperRight, `dock overflowed wrapper at 420px: ${JSON.stringify(medium)}`);

  // Open vertical overflow list and verify all hidden tools are stacked vertically inside wrapper bounds.
  await trigger.click();
  await menu.waitFor();
  const mediumOpen = await inspectDock();
  assert.equal(mediumOpen.menuOpen, true);
  assert.equal(mediumOpen.menuFlexDir, 'column');
  assert.equal(
    mediumOpen.directCount + mediumOpen.menuLabels.length,
    9,
    `direct + overflow must total 9, got ${JSON.stringify(mediumOpen)}`,
  );
  assert.ok(
    mediumOpen.menuRect.left >= mediumOpen.wrapperLeft &&
      mediumOpen.menuRect.right <= mediumOpen.wrapperRight &&
      mediumOpen.menuRect.top >= mediumOpen.wrapperTop,
    `overflow menu must stay inside wrapper bounds: ${JSON.stringify(mediumOpen)}`,
  );

  // Verify Escape closes the vertical overflow list.
  await page.keyboard.press('Escape');
  await menu.waitFor({ state: 'detached' });

  // 3. Click an item inside the vertical overflow list -> creates cell & closes menu.
  await trigger.click();
  await menu.waitFor();
  const prevCells = entry.cells.length;
  await menu.getByRole('button', { name: '添加ACP', exact: true }).click();
  await menu.waitFor({ state: 'detached' });
  await page.waitForFunction((expected) => document.querySelectorAll('.wiki-canvas-node').length >= expected, prevCells + 1);
  assert.ok(entry.cells.some((c) => c.kind === 'acp'), 'expected ACP cell to be created from vertical list click');

  // 4. Drag an item from the vertical overflow list onto the canvas -> closes menu during drag & creates cell.
  await trigger.click();
  await menu.waitFor();
  const agentBtn = menu.getByRole('button', { name: '添加Agent', exact: true });
  const btnBox = await agentBtn.boundingBox();
  const wrapBox = await wrapper.boundingBox();
  assert.ok(btnBox && wrapBox, 'expected bounding boxes for drag test');
  await page.mouse.move(btnBox.x + btnBox.width / 2, btnBox.y + btnBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(wrapBox.x + 120, wrapBox.y + 160, { steps: 6 });
  // Menu should automatically close once drag threshold is crossed.
  await menu.waitFor({ state: 'detached' });
  await page.mouse.up();
  await page.waitForFunction(() => document.querySelectorAll('.wiki-canvas-node').length >= 3);
  assert.ok(entry.cells.some((c) => c.kind === 'agent'), 'expected Agent cell to be created from vertical list drag');

  // 5. Very narrow width (~160px): collapses further (possibly down to 0-1 visible tools), centered menu stays in bounds.
  await setWrapperWidth(160);
  const narrow = await inspectDock();
  assert.ok(narrow.directCount <= 1, `expected <= 1 direct tool at 160px, got ${JSON.stringify(narrow)}`);
  assert.equal(narrow.hasTrigger, true);
  assert.ok(narrow.dockRight <= narrow.wrapperRight && narrow.dockLeft >= narrow.wrapperLeft, `dock overflowed at 160px: ${JSON.stringify(narrow)}`);
  await trigger.click();
  await menu.waitFor();
  const narrowOpen = await inspectDock();
  assert.equal(narrowOpen.directCount + narrowOpen.menuLabels.length, 9);
  assert.ok(
    narrowOpen.menuRect.left >= narrowOpen.wrapperLeft && narrowOpen.menuRect.right <= narrowOpen.wrapperRight,
    `centered overflow menu clipped at 160px: ${JSON.stringify(narrowOpen)}`,
  );

  // 6. Restore wide width -> all 9 tools come back, overflow trigger & menu disappear automatically.
  await page.evaluate(() => {
    const el = document.querySelector('.wiki-canvas-wrapper');
    el.style.flex = '';
    el.style.width = '';
  });
  await page.waitForTimeout(80);
  const restored = await inspectDock();
  assert.equal(restored.directCount, 9, `expected all 9 tools restored, got ${JSON.stringify(restored)}`);
  assert.equal(restored.hasTrigger, false);
  assert.equal(restored.menuOpen, false);

  assert.equal(errors.length, 0, `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: wiki-canvas-dock.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

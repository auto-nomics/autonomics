// Run with: node tests/wiki-canvas-maximize.mjs
// Covers Hyprland-style in-place window maximize (Ctrl+D) and hover-activated
// Ctrl+A / Ctrl+S / Ctrl+D shortcuts in both Free Canvas and Tiling views.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const origin = 'http://127.0.0.1:1441';
const screenshotDir = process.env.CANVAS_MAXIMIZE_SCREENSHOT_DIR || '';
if (screenshotDir) mkdirSync(screenshotDir, { recursive: true });

const ENTRY = {
  id: 'entry-maximize-1',
  title: 'Hyprland Maximize Canvas',
  alias: [],
  tags: ['test'],
  ctime: 1760000000,
  mtime: 1760000200,
  content: '',
};

const DEMO_ENTRY = {
  id: 'entry-demo-shortcuts',
  title: 'Demo Shortcut Canvas',
  alias: [],
  tags: ['test'],
  ctime: 1760000000,
  mtime: 1760000201,
  content: '',
};

const DEMO_SOURCE = `import { Demo, Panel } from "@autonomics/agent-demo";

export default function InteractiveDemo() {
  return (
    <Demo title="Interactive Demo">
      <Panel>
        <div style={{ display: "flex", flexDirection: "column", gap: "8px" }}>
          <button id="demo-action-btn" type="button">Trigger Demo Action</button>
          <input id="demo-slider" type="range" min="0" max="100" defaultValue="40" />
          <input id="demo-text-input" type="text" defaultValue="hello" />
        </div>
      </Panel>
    </Demo>
  );
}`;

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1441', '--strictPort', '--bypass-lock'],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);
let output = '';
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });

let browser;
try {
  const deadline = Date.now() + 30_000;
  for (;;) {
    if (server.exitCode !== null || Date.now() > deadline) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  const executablePath =
    process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const context = await browser.newContext({
    locale: 'zh-CN',
    colorScheme: 'dark',
    viewport: { width: 1280, height: 820 },
  });
  await context.addInitScript(() => {
    if (window !== window.top) return;
    localStorage.setItem('autonomics.theme', 'dark');
    localStorage.setItem('autonomics.language', 'zh');
  });

  const page = await context.newPage();
  const errors = [];
  const canvasPatches = [];
  page.on('pageerror', (err) => errors.push(err.message));

  const doc = {
    mtime: ENTRY.mtime,
    cells: [
      {
        id: 'cell-md-1',
        position: 0,
        kind: 'md',
        body: '# 线性代数核心直觉\n\n矩阵乘法可以理解为线性变换的复合。\n\n- 特征向量在变换下保持方向不变\n- 特征值表示沿该方向的伸缩因子\n- 奇异值分解将任意矩阵拆分为旋转、缩放与旋转',
        stored: false,
        layout: { x: 40, y: 80, width: 420, height: null, color: '5', z_index: 1, collapsed: false },
      },
      {
        id: 'cell-note-2',
        position: 1,
        kind: 'note',
        body: '## 补充批注\n\n右侧批注卡片，用于验证多卡片画布下的聚焦最大化与背景淡化。',
        stored: false,
        layout: { x: 640, y: 120, width: 340, height: null, color: '3', z_index: 2, collapsed: false },
      },
    ],
    edges: [
      {
        id: 'edge-1',
        from_cell_id: 'cell-md-1',
        from_side: 'right',
        from_end: 'none',
        to_cell_id: 'cell-note-2',
        to_side: 'left',
        to_end: 'arrow',
        color: '5',
        style: 'bezier',
        label: '批注关联',
      },
    ],
  };

  const demoDoc = {
    mtime: DEMO_ENTRY.mtime,
    cells: [
      {
        id: 'cell-demo-1',
        position: 0,
        kind: 'demo',
        body: { entry_id: DEMO_ENTRY.id, attachment_id: 'att-demo-1', filename: 'interactive.tsx' },
        stored: false,
        layout: { x: 40, y: 80, width: 440, height: null, color: '', z_index: 1, collapsed: false },
      },
      {
        id: 'cell-demo-note-2',
        position: 1,
        kind: 'note',
        body: '## 演示说明\n\n配合演示卡片测试快捷键。',
        stored: false,
        layout: { x: 640, y: 120, width: 320, height: null, color: '3', z_index: 2, collapsed: false },
      },
    ],
    edges: [],
  };

  await context.route('**/api/session', (route) =>
    route.fulfill({ status: 200, json: { authenticated: true, expires_in_secs: 43200 } }),
  );
  await context.route('**/api/v1/events', () => new Promise(() => {}));
  await context.route('**/api/v1/state', (route) =>
    route.fulfill({
      json: {
        last_seq: 0,
        agents: [],
        contexts: {},
        display_settings: {
          collapse_thinking: false,
          collapse_tool_calls: false,
          collapse_tool_results: false,
        },
      },
    }),
  );
  await context.route('**/api/v1/model-config', (route) => route.fulfill({ json: { groups: [], models: [] } }));
  await context.route('**/api/v1/storage/agents**', (route) => route.fulfill({ json: [] }));
  await context.route('**/api/v1/bib/**', (route) =>
    route.fulfill({ json: { collections: [], articles: [], total: 0 } }),
  );
  await context.route('**/api/v1/wiki/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      await route.fulfill({ json: { entries: [ENTRY, DEMO_ENTRY] } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}` && request.method() === 'GET') {
      await route.fulfill({ json: ENTRY });
      return;
    }
    if (path === `/api/v1/wiki/entries/${DEMO_ENTRY.id}` && request.method() === 'GET') {
      await route.fulfill({ json: DEMO_ENTRY });
      return;
    }
    if (path === `/api/v1/wiki/entries/${DEMO_ENTRY.id}/cells`) {
      await route.fulfill({ json: { id: DEMO_ENTRY.id, mtime: demoDoc.mtime, cells: demoDoc.cells, edges: demoDoc.edges } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${DEMO_ENTRY.id}/attachments/att-demo-1/demo`) {
      await route.fulfill({
        json: {
          attachment: { attachment_id: 'att-demo-1', filename: 'interactive.tsx' },
          source: DEMO_SOURCE,
          markdown: '',
        },
      });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/cells`) {
      if (request.method() === 'PUT') {
        const body = request.postDataJSON();
        doc.cells = body.cells.map((cell, index) => ({
          id: cell.id || `cell-${index}`,
          position: index,
          kind: cell.kind,
          body: cell.body,
          stored: Boolean(cell.stored),
          layout: cell.layout,
        }));
        doc.mtime += 1;
      }
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime, cells: doc.cells, edges: doc.edges } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/canvas`) {
      canvasPatches.push(request.postDataJSON());
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime, edges: doc.edges } });
      return;
    }
    if (path.endsWith('/links')) {
      await route.fulfill({ json: { entry: { id: ENTRY.id, title: ENTRY.title }, out_links: [], in_links: [] } });
      return;
    }
    if (path.endsWith('/mentions')) {
      await route.fulfill({ json: { count: 0, unlinked_mentions: [] } });
      return;
    }
    if (path.endsWith('/attachments')) {
      await route.fulfill({ json: { attachments: [] } });
      return;
    }
    if (path === '/api/v1/wiki/tasks') {
      await route.fulfill({ json: { tasks: [] } });
      return;
    }
    if (path === '/api/v1/wiki/artifacts') {
      await route.fulfill({ json: { artifacts: [] } });
      return;
    }
    await route.fulfill({ json: {} });
  });

  await page.goto(origin);
  await page.getByRole('button', { name: /知识库|Wiki/i }).first().click();
  await page.getByText(ENTRY.title, { exact: true }).first().click();

  const wrapper = page.locator('.wiki-canvas-wrapper');
  const node1 = page.locator('.wiki-canvas-node[data-cell-id="cell-md-1"]');
  const node2 = page.locator('.wiki-canvas-node[data-cell-id="cell-note-2"]');
  await node1.waitFor({ state: 'visible' });
  await node2.waitFor({ state: 'visible' });
  await page.waitForTimeout(300);

  // Capture initial geometry & mark DOM identity to guarantee zero unmount
  const wrapperBox = await wrapper.boundingBox();
  const initialBox = await node1.boundingBox();
  assert.ok(wrapperBox && initialBox, 'wrapper and node have bounding boxes');
  assert.ok(initialBox.width < wrapperBox.width * 0.7, `initial card is not maximized (${initialBox.width} vs ${wrapperBox.width})`);

  await node1.evaluate((el) => {
    el.__hyprIdentity = 'canvas-node-1';
  });

  // 0a. Hover-only Ctrl+S (without clicking the canvas or cell first!)
  const node2BoxBefore = await node2.boundingBox();
  assert.ok(node2BoxBefore, 'node2 has bounding box');
  await page.mouse.move(node2BoxBefore.x + node2BoxBefore.width / 2, node2BoxBefore.y + node2BoxBefore.height / 2);
  await page.waitForTimeout(100);
  await page.keyboard.press('Control+KeyS');
  await page.waitForTimeout(450);
  assert.ok(await node2.evaluate((el) => el.classList.contains('is-focused')), 'hover + Ctrl+S focuses hovered cell without clicking');

  // 0b. Hover-only Ctrl+A (fits all cells even without DOM focus inside canvas)
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  });
  const stageBeforeFitAll = await page.locator('.wiki-canvas-stage').evaluate((el) => el.style.transform);
  await page.mouse.move(wrapperBox.x + 24, wrapperBox.y + 24);
  await page.keyboard.press('Control+KeyA');
  await page.waitForTimeout(450);
  const stageAfterFitAll = await page.locator('.wiki-canvas-stage').evaluate((el) => el.style.transform);
  assert.notEqual(stageAfterFitAll, stageBeforeFitAll, 'hover + Ctrl+A fits all without clicking canvas');

  // 0c. Guard: pressing Ctrl+D / Ctrl+A in an external input while mouse hovers a cell must NOT hijack input
  const searchInput = page.getByPlaceholder(/搜索知识库/);
  await searchInput.click();
  await searchInput.fill('abc');
  const node1BoxForHover = await node1.boundingBox();
  assert.ok(node1BoxForHover, 'node1 box available');
  await page.mouse.move(node1BoxForHover.x + node1BoxForHover.width / 2, node1BoxForHover.y + node1BoxForHover.height / 2);
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(200);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), null, 'Ctrl+D does not hijack when typing in an input');
  await searchInput.fill('');
  await searchInput.blur();

  // 0d. Hover-only Ctrl+D on node1 (while node2 was previously selected and canvas is unfocused!)
  const node1BoxNow = await node1.boundingBox();
  assert.ok(node1BoxNow, 'node1 box after Ctrl+A');
  await page.mouse.move(node1BoxNow.x + node1BoxNow.width / 2, node1BoxNow.y + node1BoxNow.height / 2);
  await page.waitForTimeout(100);

  if (screenshotDir) {
    await page.screenshot({ path: join(screenshotDir, '01-canvas-focused.png') });
  }

  // 1. Press Ctrl+D while merely hovering node1 (no click needed!)
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(550);

  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), 'cell-md-1', 'hover + Ctrl+D maximizes hovered cell directly');
  assert.equal(await page.locator('.wiki-canvas-fullscreen').count(), 0, 'legacy overlay is gone');
  assert.equal(
    await node1.evaluate((el) => el.__hyprIdentity),
    'canvas-node-1',
    'same DOM node preserved without unmount',
  );
  assert.equal(await node1.getAttribute('data-maximized'), 'true', 'node marked maximized');

  const maxBox = await node1.boundingBox();
  assert.ok(maxBox, 'maximized node has bounding box');
  assert.ok(Math.abs(maxBox.x - (wrapperBox.x + 10)) <= 3, `left gap ~10px (got ${maxBox.x - wrapperBox.x})`);
  assert.ok(Math.abs(maxBox.y - (wrapperBox.y + 32)) <= 3, `top gap ~32px (got ${maxBox.y - wrapperBox.y})`);
  assert.ok(Math.abs(maxBox.width - (wrapperBox.width - 20)) <= 3, `width fills wrapper (${maxBox.width} vs ${wrapperBox.width - 20})`);
  assert.ok(Math.abs(maxBox.height - (wrapperBox.height - 42)) <= 3, `height fills wrapper (${maxBox.height} vs ${wrapperBox.height - 42})`);

  const labelBox = await node1.locator('.wiki-canvas-node-label').boundingBox();
  assert.ok(labelBox && labelBox.y >= wrapperBox.y, `label bar stays visible inside wrapper (y=${labelBox?.y} vs ${wrapperBox.y})`);
  assert.equal(canvasPatches.length, 0, 'maximizing does not mutate persisted layout');

  if (screenshotDir) {
    await page.screenshot({ path: join(screenshotDir, '02-canvas-maximized.png') });
  }

  // 1b. Enter edit mode on maximized Markdown cell -> verify Save/Cancel hang in top bar with unified style
  await node1.locator('.wiki-canvas-node-label').getByRole('button', { name: '编辑卡片' }).click();
  await page.waitForTimeout(300);
  const maxEditBar = node1.locator('.wiki-canvas-node-label [data-canvas-edit-actions]');
  await maxEditBar.waitFor({ state: 'visible' });
  const maxSaveBtn = maxEditBar.getByRole('button', { name: '保存' });
  const maxCancelBtn = maxEditBar.getByRole('button', { name: '取消' });
  assert.ok(await maxSaveBtn.isVisible(), 'maximized top hanging Save button visible');
  assert.ok(await maxCancelBtn.isVisible(), 'maximized top hanging Cancel button visible');
  const maxContainerBox = await node1.locator('.wiki-canvas-node-container').boundingBox();
  const maxSaveBox = await maxSaveBtn.boundingBox();
  assert.ok(maxContainerBox && maxSaveBox && maxSaveBox.y + maxSaveBox.height <= maxContainerBox.y + 1, 'Save/Cancel hang above top border of maximized card');
  if (screenshotDir) {
    await page.screenshot({ path: join(screenshotDir, '02b-canvas-maximized-editing.png') });
  }
  await maxCancelBtn.click();
  await page.waitForTimeout(150);

  // 2. Press Ctrl+D again to restore smoothly
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(550);

  // 2b. Enter edit mode on normal (non-maximized) Markdown cell -> verify Save/Cancel hang at top above card
  await node1.dblclick();
  await page.waitForTimeout(300);
  const normalEditBar = node1.locator('.wiki-canvas-node-label [data-canvas-edit-actions]');
  await normalEditBar.waitFor({ state: 'visible' });
  const normalSaveBtn = normalEditBar.getByRole('button', { name: '保存' });
  const normalCancelBtn = normalEditBar.getByRole('button', { name: '取消' });
  const normalContainerBox = await node1.locator('.wiki-canvas-node-container').boundingBox();
  const normalSaveBox = await normalSaveBtn.boundingBox();
  assert.ok(normalContainerBox && normalSaveBox && normalSaveBox.y + normalSaveBox.height <= normalContainerBox.y + 1, 'Save/Cancel hang above top border of normal card');
  if (screenshotDir) {
    await page.screenshot({ path: join(screenshotDir, '02c-canvas-normal-editing.png') });
  }
  await normalSaveBtn.click();
  await page.waitForTimeout(250);
  assert.equal(await normalEditBar.count(), 0, 'clicking top hanging Save closes edit mode');
  await wrapper.focus();

  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), null, 'wrapper clears maximized cell');
  assert.equal(
    await node1.evaluate((el) => el.__hyprIdentity),
    'canvas-node-1',
    'same DOM node preserved on restore',
  );
  const restoredBox = await node1.boundingBox();
  assert.ok(restoredBox, 'restored node has box');
  assert.ok(Math.abs(restoredBox.width - node1BoxNow.width) <= 4, `width restored (${restoredBox.width} vs ${node1BoxNow.width})`);
  assert.ok(Math.abs(restoredBox.height - node1BoxNow.height) <= 4, `height restored (${restoredBox.height} vs ${node1BoxNow.height})`);

  // 3. Re-maximize via Ctrl+D and exit via Escape
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), 'cell-md-1');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(450);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), null, 'Escape restores maximized cell');

  // 4. Re-maximize via Ctrl+D and exit by clicking dimmed backdrop margin
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), 'cell-md-1');
  await page.mouse.click(wrapperBox.x + 4, wrapperBox.y + wrapperBox.height / 2);
  await page.waitForTimeout(450);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), null, 'clicking backdrop restores maximized cell');

  // 4b. Ctrl+D while editing a maximized Markdown cell restores instead of triggering browser bookmark
  const node1BoxForEdit = await node1.boundingBox();
  assert.ok(node1BoxForEdit, 'node1 box available for edit-mode maximize test');
  await page.mouse.move(
    node1BoxForEdit.x + node1BoxForEdit.width / 2,
    node1BoxForEdit.y + node1BoxForEdit.height / 2,
  );
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), 'cell-md-1');
  await node1.locator('.wiki-canvas-node-label').getByRole('button', { name: '编辑卡片' }).click();
  await page.waitForTimeout(300);
  const cmContent = node1.locator('.wiki-md-editor .cm-content');
  await cmContent.click();
  assert.equal(
    await page.evaluate(() => Boolean(document.activeElement?.closest('.wiki-md-editor'))),
    true,
    'Markdown editor owns focus during maximize edit test',
  );
  await page.evaluate(() => {
    window.__ctrlDEvent = null;
    window.addEventListener(
      'keydown',
      (event) => {
        if (event.code === 'KeyD' && event.ctrlKey && !event.shiftKey && !event.altKey) {
          window.__ctrlDEvent = event;
        }
      },
      true,
    );
  });
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(
    await page.evaluate(() => window.__ctrlDEvent?.defaultPrevented),
    true,
    'Ctrl+D in maximized Markdown editor prevents browser bookmark default',
  );
  assert.equal(
    await wrapper.getAttribute('data-maximized-cell-id'),
    null,
    'Ctrl+D restores a maximized Markdown cell while it is being edited',
  );
  assert.ok(await node1.locator('.wiki-md-editor').isVisible(), 'cell stays in edit mode after restore');
  await node1
    .locator('.wiki-canvas-node-label [data-canvas-edit-actions]')
    .getByRole('button', { name: '取消' })
    .click();
  await page.waitForTimeout(150);
  await wrapper.focus();

  // 5. Switch to Tiling Mode and verify hover-only Hyprland pane maximize on pane 2
  await page.keyboard.press('t');
  const tilingStage = page.locator('.wiki-tiling-stage');
  const pane2 = page.locator('.wiki-tiling-pane[data-tiling-pane-id="cell-note-2"]');
  await pane2.waitFor({ state: 'visible' });
  await page.waitForTimeout(200);

  const stageBox = await tilingStage.boundingBox();
  const pane2InitialBox = await pane2.boundingBox();
  assert.ok(stageBox && pane2InitialBox, 'tiling stage and pane2 have boxes');
  assert.ok(pane2InitialBox.width < stageBox.width * 0.75, 'initial tiled pane shares width');

  await pane2.evaluate((el) => {
    el.__hyprPaneIdentity = 'tiling-pane-2';
  });

  // Hover pane2 without clicking it (pane1 is still focused) and press Ctrl+D
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  });
  await page.mouse.move(pane2InitialBox.x + pane2InitialBox.width / 2, pane2InitialBox.y + pane2InitialBox.height / 2);
  await page.waitForTimeout(100);
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(400);

  assert.equal(await pane2.getAttribute('data-maximized'), 'true', 'hover + Ctrl+D maximizes hovered tiling pane without clicking');
  assert.equal(
    await pane2.evaluate((el) => el.__hyprPaneIdentity),
    'tiling-pane-2',
    'tiling pane DOM preserved without unmount',
  );
  const paneMaxBox = await pane2.boundingBox();
  assert.ok(paneMaxBox, 'maximized tiling pane has box');
  assert.ok(Math.abs(paneMaxBox.width - (stageBox.width - 12)) <= 3, `tiling pane fills stage width (${paneMaxBox.width} vs ${stageBox.width - 12})`);
  assert.ok(Math.abs(paneMaxBox.height - (stageBox.height - 12)) <= 3, `tiling pane fills stage height (${paneMaxBox.height} vs ${stageBox.height - 12})`);
  assert.ok(await page.locator('.wiki-tiling-toolbar').isVisible(), 'tiling toolbar stays visible like Hyprland bar');

  if (screenshotDir) {
    await page.screenshot({ path: join(screenshotDir, '03-tiling-maximized.png') });
  }

  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(400);
  assert.equal(await pane2.getAttribute('data-maximized'), null, 'tiling pane restored');
  const paneRestoredBox = await pane2.boundingBox();
  assert.ok(paneRestoredBox && Math.abs(paneRestoredBox.width - pane2InitialBox.width) <= 4, 'tiling pane width restored');

  // 6. Demo cell iframe focus: clicking controls inside a selected demo iframe must keep Ctrl+A/S/D & Esc working
  await page.getByText(DEMO_ENTRY.title, { exact: true }).first().click();
  const demoWrapper = page.locator('.wiki-canvas-wrapper').last();
  const demoNode = page.locator('.wiki-canvas-node[data-cell-id="cell-demo-1"]');
  await demoNode.waitFor({ state: 'visible' });
  const outerFrame = demoNode.frameLocator('iframe');
  const innerFrame = outerFrame.frameLocator('iframe');
  const demoBtn = innerFrame.locator('#demo-action-btn');
  const demoSlider = innerFrame.locator('#demo-slider');
  const demoTextInput = innerFrame.locator('#demo-text-input');
  await demoBtn.waitFor({ state: 'visible' });
  await page.waitForTimeout(250);

  // Select demo cell first, then click interactive button inside the nested sandboxed iframe
  const demoBox = await demoNode.boundingBox();
  assert.ok(demoBox, 'demo node has bounding box');
  await page.mouse.click(demoBox.x + demoBox.width / 2, demoBox.y + demoBox.height / 2);
  await page.waitForTimeout(150);
  await demoBtn.click();
  await page.waitForTimeout(100);
  assert.equal(
    await page.evaluate(() => document.activeElement?.tagName),
    'IFRAME',
    'clicking button inside demo moves focus into the demo iframe',
  );

  // Ctrl+S focuses the demo cell even while focus is inside its iframe
  const stageBeforeDemoS = await demoWrapper.locator('.wiki-canvas-stage').evaluate((el) => el.style.transform);
  await page.keyboard.press('Control+KeyS');
  await page.waitForTimeout(400);
  const stageAfterDemoS = await demoWrapper.locator('.wiki-canvas-stage').evaluate((el) => el.style.transform);
  assert.notEqual(stageAfterDemoS, stageBeforeDemoS, 'Ctrl+S works while focus is inside demo iframe');

  // Ctrl+A fits all cells even while focus is inside demo iframe
  await page.keyboard.press('Control+KeyA');
  await page.waitForTimeout(400);
  const stageAfterDemoA = await demoWrapper.locator('.wiki-canvas-stage').evaluate((el) => el.style.transform);
  assert.notEqual(stageAfterDemoA, stageAfterDemoS, 'Ctrl+A works while focus is inside demo iframe');

  // Ctrl+D maximizes demo cell while focus is inside demo iframe
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(
    await demoWrapper.getAttribute('data-maximized-cell-id'),
    'cell-demo-1',
    'Ctrl+D maximizes demo cell while focus is inside demo iframe',
  );

  // Clicking a range slider inside the maximized demo iframe must still allow Ctrl+D to restore
  await demoSlider.click();
  await page.waitForTimeout(100);
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(
    await demoWrapper.getAttribute('data-maximized-cell-id'),
    null,
    'Ctrl+D restores maximized demo cell while slider inside iframe is focused',
  );

  // Re-maximize, focus button inside iframe, and verify Escape restores
  await demoBtn.click();
  await page.waitForTimeout(100);
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(450);
  assert.equal(await demoWrapper.getAttribute('data-maximized-cell-id'), 'cell-demo-1');
  await demoBtn.click();
  await page.waitForTimeout(100);
  await page.keyboard.press('Escape');
  await page.waitForTimeout(450);
  assert.equal(
    await demoWrapper.getAttribute('data-maximized-cell-id'),
    null,
    'Escape restores maximized demo cell while focus is inside demo iframe',
  );

  // Guard: typing inside a text input in the demo iframe must NOT be hijacked by Ctrl+D
  await demoTextInput.click();
  await page.waitForTimeout(100);
  await page.keyboard.press('Control+KeyD');
  await page.waitForTimeout(250);
  assert.equal(
    await demoWrapper.getAttribute('data-maximized-cell-id'),
    null,
    'Ctrl+D does not hijack when a text input inside demo iframe is focused',
  );

  assert.equal(errors.length, 0, `no uncaught page errors: ${errors.join('; ')}`);
  console.log('PASS: Hyprland-style canvas & tiling Ctrl+A/S/D verified');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

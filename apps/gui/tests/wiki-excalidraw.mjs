// Run with: node tests/wiki-excalidraw.mjs
// Covers the Excalidraw drawing cell on the Wiki canvas: a static vector
// preview, editing at 1:1 inside an auto-maximized card, saving a revision
// back into the cell, agent-written skeletons, and offline fonts.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const origin = 'http://127.0.0.1:1449';
const screenshotDir = process.env.EXCALIDRAW_SCREENSHOT_DIR || '';
if (screenshotDir) mkdirSync(screenshotDir, { recursive: true });
const shot = (page, name) => screenshotDir
  ? page.screenshot({ path: join(screenshotDir, name) })
  : Promise.resolve();

const ENTRY_ID = 'a16c9f2e-6f3f-4d0e-9a51-0c2f7d9e4b10';
const ENTRY = { id: ENTRY_ID, title: 'Excalidraw 绘图', alias: [], tags: [], ctime: 1760000000, mtime: 1760000200, content: '' };
const FIRST = 'b16c9f2e-6f3f-4d0e-9a51-0c2f7d9e4b10';

// What an agent writes: shapes and an arrow that names what it joins.
const SKELETON = {
  type: 'excalidraw',
  elements: [
    { type: 'rectangle', id: 'a', x: 0, y: 0, width: 180, height: 70, backgroundColor: '#a5d8ff' },
    { type: 'text', id: 'label-a', x: 30, y: 22, text: '样本测序', fontSize: 20 },
    { type: 'diamond', id: 'b', x: 360, y: -10, width: 180, height: 90 },
    { type: 'arrow', startBinding: { id: 'a' }, endBinding: { id: 'b' } },
  ],
  appState: {},
  files: {},
};

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1449', '--strictPort', '--bypass-lock'],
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
    viewport: { width: 1400, height: 900 },
    acceptDownloads: true,
  });
  await context.addInitScript(() => {
    localStorage.setItem('autonomics.theme', 'dark');
    localStorage.setItem('autonomics.language', 'zh');
  });

  const page = await context.newPage();
  page.setDefaultTimeout(20_000);
  const errors = [];
  const fontRequests = [];
  const foreign = [];
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => {
    if (message.type() === 'error') {
      errors.push(message.text());
    }
    if (process.env.EXCALIDRAW_DEBUG) {
      console.log(`[browser:${message.type()}]`, message.text().slice(0, 600));
    }
  });
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (url.pathname.startsWith('/excalidraw/fonts/')) fontRequests.push(url.pathname);
    if (url.hostname !== '127.0.0.1') foreign.push(request.url());
  });

  const doc = {
    mtime: ENTRY.mtime,
    cells: [
      {
        id: 'cell-draw-1', position: 0, kind: 'excalidraw',
        body: { entry_id: ENTRY_ID, attachment_id: FIRST, filename: 'pipeline.excalidraw' },
        stored: false,
        layout: { x: 60, y: 80, width: 768, height: 480, color: '', z_index: 1, collapsed: false },
      },
      {
        id: 'cell-md-2', position: 1, kind: 'md', body: '# 分析流程\n\n下面的图画出了整个流程。',
        stored: false,
        layout: { x: 60, y: 600, width: 420, height: null, color: '', z_index: 2, collapsed: false },
      },
    ],
    edges: [],
  };

  // The attachment store: every save is a new immutable revision.
  const scenes = new Map([[FIRST, { filename: 'pipeline.excalidraw', source: JSON.stringify(SKELETON) }]]);
  let nextId = 0;
  const saves = [];
  const attachment = (id, filename) => ({
    attachment_id: id, id, entry_id: ENTRY_ID, filename, mime: 'application/vnd.excalidraw+json',
    size: 0, sha256: '', created_at: 0,
  });

  await context.route('**/api/session', (route) =>
    route.fulfill({ status: 200, json: { authenticated: true, expires_in_secs: 43200 } }));
  await context.route('**/api/v1/events', () => new Promise(() => {}));
  await context.route('**/api/v1/state', (route) =>
    route.fulfill({
      json: {
        last_seq: 0, agents: [], contexts: {},
        display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
      },
    }));
  await context.route('**/api/v1/model-config', (route) => route.fulfill({ json: { groups: [], models: [] } }));
  await context.route('**/api/v1/storage/agents**', (route) => route.fulfill({ json: [] }));
  await context.route('**/api/v1/bib/**', (route) =>
    route.fulfill({ json: { collections: [], articles: [], total: 0 } }));
  await context.route('**/api/v1/wiki/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const base = `/api/v1/wiki/entries/${ENTRY_ID}`;
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      await route.fulfill({ json: { entries: [ENTRY] } });
      return;
    }
    if (path === base && request.method() === 'GET') {
      await route.fulfill({ json: ENTRY });
      return;
    }
    if (path === `${base}/cells`) {
      if (request.method() === 'PUT') {
        const body = request.postDataJSON();
        doc.cells = body.cells.map((cell, index) => ({
          id: cell.id || `cell-${index}`, position: index, kind: cell.kind, body: cell.body,
          stored: Boolean(cell.stored), layout: cell.layout,
        }));
        doc.mtime += 1;
      }
      await route.fulfill({ json: { id: ENTRY_ID, mtime: doc.mtime, cells: doc.cells, edges: doc.edges } });
      return;
    }
    if (path === `${base}/canvas`) {
      await route.fulfill({ json: { id: ENTRY_ID, mtime: doc.mtime, edges: doc.edges } });
      return;
    }
    if (path === `${base}/excalidraw` && request.method() === 'POST') {
      const body = request.postDataJSON();
      const id = `c16c9f2e-6f3f-4d0e-9a51-${String(++nextId).padStart(12, '0')}`;
      scenes.set(id, { filename: body.filename, source: body.source });
      saves.push({ ...body, id });
      await route.fulfill({ status: 201, json: { attachment: attachment(id, body.filename), markdown: '' } });
      return;
    }
    const read = /\/attachments\/([0-9a-f-]{36})\/excalidraw$/.exec(path);
    if (read && request.method() === 'GET') {
      const scene = scenes.get(read[1]);
      if (!scene) return route.fulfill({ status: 404, json: { error: 'not found' } });
      await route.fulfill({ json: { attachment: attachment(read[1], scene.filename), source: scene.source, markdown: '' } });
      return;
    }
    if (path.endsWith('/links')) {
      await route.fulfill({ json: { entry: { id: ENTRY_ID, title: ENTRY.title }, out_links: [], in_links: [] } });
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
    if (path === '/api/v1/wiki/tasks') return route.fulfill({ json: { tasks: [] } });
    if (path === '/api/v1/wiki/artifacts') return route.fulfill({ json: { artifacts: [] } });
    await route.fulfill({ json: {} });
  });

  await page.goto(origin);
  await page.getByRole('button', { name: /知识库|Wiki/i }).first().click();
  await page.getByText(ENTRY.title, { exact: true }).first().click();

  const wrapper = page.locator('.wiki-canvas-wrapper');
  const node = page.locator('.wiki-canvas-node[data-cell-id="cell-draw-1"]');
  const editor = page.locator('[data-wiki-excalidraw-editor]');
  await node.waitFor({ state: 'visible' });

  // 1. The card shows a static preview and no editor.
  const image = node.locator('[data-wiki-excalidraw-view] img');
  await page.waitForFunction(
    () => {
      const img = document.querySelector('[data-wiki-excalidraw-view] img');
      return img && img.complete && img.naturalWidth > 100 && img.naturalHeight > 50;
    },
    null,
    { timeout: 30_000 },
  );
  assert.equal(await page.locator('.excalidraw').count(), 0, 'the editor is not mounted for a preview');
  assert.match(await image.getAttribute('src'), /^blob:/, 'the preview is a local vector image');
  await shot(page, '01-preview.png');

  // 2. An agent's skeleton becomes a complete, bound scene.
  const completed = await page.evaluate(async (skeleton) => {
    const { loadScene, sceneText, serializeScene } = await import('/src/features/wiki/excalidraw-scene.ts');
    const scene = await loadScene(JSON.stringify(skeleton));
    const byId = new Map(scene.elements.map((element) => [element.id, element]));
    const arrow = scene.elements.find((element) => element.type === 'arrow');
    const text = scene.elements.find((element) => element.type === 'text');
    const round = (value) => Math.round(value);
    const first = arrow?.points?.[0];
    const last = arrow?.points?.[arrow.points.length - 1];
    return {
      count: scene.elements.length,
      complete: scene.elements.every((element) =>
        element.id && element.version !== undefined && element.seed !== undefined) && Array.isArray(arrow?.points) && arrow.points.length >= 2,
      bound: [arrow.startBinding?.elementId, arrow.endBinding?.elementId],
      arrowStart: first && [round(arrow.x + first[0]), round(arrow.y + first[1])],
      arrowEnd: last && [round(arrow.x + last[0]), round(arrow.y + last[1])],
      rectangleCenter: [round(byId.get('a').x + byId.get('a').width / 2), round(byId.get('a').y + byId.get('a').height / 2)],
      diamondCenter: [round(byId.get('b').x + byId.get('b').width / 2), round(byId.get('b').y + byId.get('b').height / 2)],
      textWidth: text.width,
      words: sceneText(scene.elements),
      serialized: JSON.parse(serializeScene(scene)),
    };
  }, SKELETON);
  assert.equal(completed.count, 4, 'no element is dropped');
  assert.ok(completed.complete, 'every element has an id, a version, a seed and points');
  assert.deepEqual(completed.bound, ['a', 'b'], 'the arrow is bound to the shapes it names');
  assert.ok(completed.arrowStart && completed.arrowEnd, 'the arrow has both ends');
  // repairBinding moves the ends to where the arrow leaves and enters the shapes.
  const [sx, sy] = completed.arrowStart;
  const [ex, ey] = completed.arrowEnd;
  const [rx, ry] = completed.rectangleCenter;
  const [dx, dy] = completed.diamondCenter;
  assert.ok(Math.abs(sy - ry) <= 1 && Math.abs(ey - dy) <= 1, `the arrow joins the shapes horizontally (${completed.arrowStart} → ${completed.arrowEnd})`);
  assert.ok(sx <= rx + 1 && ex >= dx - 1, 'it starts on the rectangle and ends on the diamond');
  assert.ok(completed.textWidth > 50, `the Chinese label is measured (${completed.textWidth})`);
  assert.deepEqual(completed.words, ['样本测序'], 'the text of the drawing is extracted once');
  assert.equal(completed.serialized.appState.theme, 'light', 'a scene without a paper is light');
  assert.ok(fontRequests.some((path) => path.startsWith('/excalidraw/fonts/')), 'fonts come from the local asset path');
  assert.deepEqual(foreign, [], 'nothing is requested from a CDN');

  // 3. Focusing the card reveals its tools; clicking edit opens the editor at 1:1 and maximizes in place.
  await node.click();
  await node.locator('[data-wiki-excalidraw-tools]').getByRole('button', { name: '编辑绘图' }).click();
  await editor.waitFor({ state: 'visible' });
  await page.locator('.excalidraw').first().waitFor({ state: 'visible' });
  await page.waitForFunction(
    () => document.querySelector('.wiki-canvas-wrapper')?.getAttribute('data-maximized-cell-id') === 'cell-draw-1',
  );
  await page.waitForTimeout(600);
  const stage = page.locator('.wiki-canvas-stage');
  assert.match(
    await stage.evaluate((el) => el.style.transform),
    /\bscale\(1\)/,
    'the maximized card is not scaled',
  );
  const canvas = page.locator('.excalidraw__canvas.interactive');
  const canvasBox = await canvas.boundingBox();
  const wrapperBox = await wrapper.boundingBox();
  assert.ok(canvasBox && canvasBox.width > wrapperBox.width * 0.6, 'the editor fills the maximized card');
  await shot(page, '02-editing.png');

  // 4. A drag on the editor's canvas lands where the pointer is: one new
  //    rectangle, drawn between two points of the page.
  const selectRectangle = page.locator('label:has([data-testid="toolbar-rectangle"])').first();
  await selectRectangle.click();
  const inside = (fx, fy) => ({ x: canvasBox.x + canvasBox.width * fx, y: canvasBox.y + canvasBox.height * fy });
  const from = inside(0.25, 0.72);
  const to = inside(0.45, 0.82);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 8 });
  await page.mouse.up();
  await page.getByText('未保存', { exact: true }).waitFor({ state: 'visible' });

  // 5. Ctrl+S saves a revision and writes it into the cell.
  const title = editor.getByLabel('绘图标题');
  await title.fill('分析流程图');
  await page.keyboard.press('Control+KeyS');
  await editor.waitFor({ state: 'detached' });
  assert.equal(saves.length, 1, 'one revision was saved');
  assert.equal(saves[0].filename, '分析流程图.excalidraw', 'the title names the file');
  assert.equal(saves[0].previous_attachment_id, FIRST, 'the revision names the drawing it replaces');
  const saved = JSON.parse(saves[0].source);
  assert.equal(saved.type, 'excalidraw');
  assert.equal(saved.elements.length, 5, 'the four completed elements and the drawn rectangle');
  const drawn = saved.elements.find((element) => !['a', 'label-a', 'b'].includes(element.id) && element.type === 'rectangle' && element.id !== 'a');
  assert.ok(drawn, 'the rectangle drawn on the canvas is in the scene');
  const expectedWidth = to.x - from.x;
  assert.ok(
    Math.abs(drawn.width - expectedWidth) <= 4 && Math.abs(drawn.height - (to.y - from.y)) <= 4,
    `the rectangle has the size of the drag (${drawn.width}x${drawn.height} vs ${expectedWidth}x${to.y - from.y})`,
  );
  assert.ok(saved.elements.every((element) => element.id && element.version !== undefined), 'the saved scene is whole');
  const cell = doc.cells.find((candidate) => candidate.id === 'cell-draw-1');
  assert.deepEqual(cell.body, { entry_id: ENTRY_ID, attachment_id: saves[0].id, filename: '分析流程图.excalidraw' });
  assert.equal(await wrapper.getAttribute('data-maximized-cell-id'), null, 'closing the editor restores the viewport');
  await page.waitForFunction(
    () => {
      const img = document.querySelector('[data-wiki-excalidraw-view] img');
      return img && img.alt === '分析流程图' && img.complete && img.naturalWidth > 100;
    },
    null,
    { timeout: 30_000 },
  );
  await shot(page, '03-saved-preview.png');

  // 6. An untouched editor closes without asking.
  await node.click();
  await node.locator('[data-wiki-excalidraw-tools]').getByRole('button', { name: '编辑绘图' }).click();
  await page.locator('.excalidraw').first().waitFor({ state: 'visible' });
  await page.waitForTimeout(400);
  assert.equal(await editor.getByText('未保存', { exact: true }).count(), 0, 'opening a drawing does not dirty it');
  await editor.getByRole('button', { name: '取消', exact: true }).click();
  await editor.waitFor({ state: 'detached' });
  assert.equal(saves.length, 1, 'cancelling saves nothing');

  // 7. A changed drawing asks before it is thrown away.
  await node.click();
  await node.locator('[data-wiki-excalidraw-tools]').getByRole('button', { name: '编辑绘图' }).click();
  await page.locator('.excalidraw__canvas.interactive').waitFor({ state: 'visible' });
  await page.waitForTimeout(400);
  await editor.getByRole('button', { name: '从 Mermaid 生成', exact: true }).click();
  await editor.getByLabel('Mermaid 源码').fill('flowchart LR\n  X[原始数据] --> Y[质控]\n  Y --> Z[差异分析]');
  await editor.getByRole('button', { name: '生成图形', exact: true }).click();
  await editor.getByText('未保存', { exact: true }).waitFor({ state: 'visible' });
  await editor.getByRole('button', { name: '取消', exact: true }).click();
  await editor.getByRole('button', { name: '放弃', exact: true }).waitFor({ state: 'visible' });
  await shot(page, '04-mermaid-import.png');
  await editor.getByRole('button', { name: '放弃', exact: true }).click();
  await editor.waitFor({ state: 'detached' });
  assert.equal(saves.length, 1, 'discarding saves nothing');
  assert.deepEqual(
    doc.cells.find((candidate) => candidate.id === 'cell-draw-1').body.attachment_id,
    saves[0].id,
    'the cell keeps the saved drawing',
  );

  // 8. A new drawing from the dock opens its editor straight away and saves a first revision.
  await page.getByRole('button', { name: '添加绘图', exact: true }).click();
  await editor.waitFor({ state: 'visible' });
  await page.waitForTimeout(400);
  await editor.getByLabel('绘图标题').fill('新图');
  await editor.getByRole('button', { name: '保存绘图', exact: true }).click();
  await editor.waitFor({ state: 'detached' });
  assert.equal(saves.length, 2, 'the new drawing was saved');
  assert.equal(saves[1].filename, '新图.excalidraw');
  assert.equal(saves[1].previous_attachment_id, undefined, 'a first revision replaces nothing');
  const created = doc.cells.find((candidate) => candidate.kind === 'excalidraw' && candidate.id !== 'cell-draw-1');
  assert.ok(created, 'the new cell is on the canvas');
  assert.equal(created.body.attachment_id, saves[1].id);
  assert.equal(created.layout.height, 480, 'a drawing card has a fixed height');

  // 9. Export hands over the scene file itself.
  await node.locator('.wiki-canvas-node-label').click();
  await node.locator('[data-wiki-excalidraw-tools]').getByRole('button', { name: '编辑绘图' }).click();
  await page.locator('.excalidraw__canvas.interactive').waitFor({ state: 'visible' });
  await editor.getByRole('button', { name: '导出', exact: true }).click();
  const downloading = page.waitForEvent('download');
  await editor.getByRole('button', { name: '.excalidraw', exact: true }).click();
  const download = await downloading;
  assert.equal(download.suggestedFilename(), '分析流程图.excalidraw');
  const stream = await download.createReadStream();
  const chunks = [];
  for await (const chunk of stream) chunks.push(chunk);
  const exported = JSON.parse(Buffer.concat(chunks).toString('utf8'));
  assert.equal(exported.elements.length, 5, 'the export is the saved scene');
  await editor.getByRole('button', { name: '取消', exact: true }).click();
  await editor.waitFor({ state: 'detached' });

  // 10. In the tiling view a pane is never scaled, so the editor opens in place.
  await page.keyboard.press('t');
  const pane = page.locator('.wiki-tiling-pane[data-tiling-pane-id="cell-draw-1"]');
  await pane.waitFor({ state: 'visible' });
  await pane.locator('[data-wiki-excalidraw-tools]').getByRole('button', { name: '编辑绘图' }).click();
  await page.locator('[data-tiling-pane-id="cell-draw-1"] .excalidraw').waitFor({ state: 'visible' });
  const paneBox = await pane.boundingBox();
  const paneCanvas = await pane.locator('.excalidraw__canvas.interactive').boundingBox();
  assert.ok(paneCanvas && paneCanvas.height > paneBox.height * 0.5, 'the editor fills its pane');
  await shot(page, '05-tiling-editing.png');
  await pane.getByRole('button', { name: '取消', exact: true }).click();
  await page.locator('[data-tiling-pane-id="cell-draw-1"] .excalidraw').waitFor({ state: 'detached' });

  assert.deepEqual(errors, [], `no uncaught page errors: ${errors.join('; ')}`);
  console.log('PASS: Excalidraw drawing cell (preview, 1:1 editing, revisions, skeletons, Mermaid, export) verified');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

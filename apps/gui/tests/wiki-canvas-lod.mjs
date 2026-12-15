// Run with: node tests/wiki-canvas-lod.mjs
// Verifies that zoomed-out LOD placeholders preserve the exact shape and size
// of auto-height (agent-generated) cells across zoom-out, reload, and zoom-in.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1442';

const ENTRY = {
  id: 'entry-lod-1',
  title: 'Canvas LOD Geometry Consistency',
  alias: [],
  tags: ['test'],
  ctime: 1760000000,
  mtime: 1760000200,
  content: '',
};

const TALL_MD = [
  '# 待补全文与立项文献索引',
  '',
  '本索引对应多卡片画布下的长表格 Markdown 卡片（`layout.height = null`，由 Agent 自动生成）。',
  '',
  '## 核心待精读 Methods 清单',
  '',
  '| 编码/角色 | 文献标题与引用 | 作者/期刊 | 标识符 | 摘要 |',
  '| --- | --- | --- | --- | --- |',
  ...Array.from({ length: 14 }, (_, i) => `| M${i + 1} | Allelic series study #${i + 1} with long description text | Author et al. 202${i % 6} | DOI 10.1000/test.${i + 1} | Detailed methods summary row ${i + 1} for height testing |`),
].join('\n');

const MEDIUM_MD = [
  '# 编码与非编码统一基因剂量曲线推断',
  '',
  '## 定位与状态',
  '',
  '- 研究定位：以基因为推断单位，将人群中编码变异与非编码变异纳入统一模型。',
  '- 当前状态：立项阶段，先补齐核心文献并搭建最小可行基准。',
  '- 关键背景：基于多源功能注释与群体队列进行基因级剂量效应验证。',
  '',
  '## 核心科学问题',
  '',
  '1. 现有 allelic series 检验局限于编码区窄范围。',
  '2. 常规非编码罕见变异聚合检验缺乏梯度单调性与内部尺度锚点。',
  '3. 编码 pLoF 可作为非编码序列数据的天然方向与尺度锚点。',
].join('\n');

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1442', '--strictPort', '--bypass-lock'],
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
    localStorage.setItem('autonomics.theme', 'dark');
    localStorage.setItem('autonomics.language', 'zh');
  });

  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (err) => errors.push(err.message));

  const doc = {
    mtime: ENTRY.mtime,
    cells: [
      {
        id: 'cell-md-tall',
        position: 0,
        kind: 'md',
        body: TALL_MD,
        stored: false,
        layout: { x: 0, y: 0, width: 768, height: null, color: '', z_index: 1, collapsed: false },
      },
      {
        id: 'cell-md-med',
        position: 1,
        kind: 'md',
        body: MEDIUM_MD,
        stored: false,
        layout: { x: 840, y: 0, width: 768, height: null, color: '', z_index: 2, collapsed: false },
      },
      {
        id: 'cell-plan-1',
        position: 2,
        kind: 'plan',
        body: {
          steps: [
            { title: '补齐并精读 COAST、COAST-SS 全文 Methods', targets: [] },
            { title: '完成统一剂量曲线检验的精确数学推导', targets: [] },
            { title: '搭建模拟基准验证边界', targets: [] },
          ],
          notes: '本计划对应立项准备与最小可行基准（MVP）的落地闭环。',
        },
        stored: false,
        layout: { x: 0, y: 740, width: 768, height: null, color: '', z_index: 3, collapsed: false },
      },
      {
        id: 'cell-note-short',
        position: 3,
        kind: 'note',
        body: '短批注',
        stored: false,
        layout: { x: 840, y: 740, width: 340, height: null, color: '3', z_index: 4, collapsed: false },
      },
    ],
    edges: [
      {
        id: 'edge-plan-to-md',
        from_cell_id: 'cell-plan-1',
        from_side: 'top',
        from_end: 'none',
        to_cell_id: 'cell-md-tall',
        to_side: 'bottom',
        to_end: 'arrow',
        color: '',
        style: 'bezier',
        label: '步骤 1 文献索引与待补全文清单',
      },
    ],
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
      await route.fulfill({ json: { entries: [ENTRY] } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}` && request.method() === 'GET') {
      await route.fulfill({ json: ENTRY });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/cells`) {
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime, cells: doc.cells, edges: doc.edges } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/canvas`) {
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

  const openEntry = async () => {
    await page.goto(origin);
    await page.getByRole('button', { name: /知识库|Wiki/i }).first().click();
    await page.getByText(ENTRY.title, { exact: true }).first().click();
    await page.locator('.wiki-canvas-node[data-cell-id="cell-md-tall"]').waitFor({ state: 'visible' });
    await page.waitForTimeout(450);
  };

  const readNodeSizes = () =>
    page.evaluate(() => {
      const out = {};
      for (const el of document.querySelectorAll('.wiki-canvas-node')) {
        const id = el.getAttribute('data-cell-id');
        if (!id) continue;
        const placeholder = el.querySelector('.wiki-canvas-node-placeholder');
        out[id] = {
          width: el.offsetWidth,
          height: el.offsetHeight,
          hasPlaceholder: Boolean(placeholder),
        };
      }
      const wrapper = document.querySelector('.wiki-canvas-wrapper');
      const edgePath = document.querySelector('.wiki-canvas-edge-line')?.getAttribute('d') ?? '';
      return {
        zoomedOut: Boolean(wrapper?.classList.contains('mod-zoomed-out')),
        nodes: out,
        edgePath,
      };
    });

  await openEntry();
  const zoomedIn = await readNodeSizes();
  assert.equal(zoomedIn.zoomedOut, false, 'starts zoomed in');
  assert.ok(zoomedIn.nodes['cell-md-tall'].height > 500, `tall md renders > 500px (got ${zoomedIn.nodes['cell-md-tall'].height})`);
  assert.ok(zoomedIn.nodes['cell-md-med'].height > 250, `med md renders > 250px (got ${zoomedIn.nodes['cell-md-med'].height})`);
  assert.ok(zoomedIn.nodes['cell-plan-1'].height > 130, `plan renders > 130px (got ${zoomedIn.nodes['cell-plan-1'].height})`);
  assert.ok(zoomedIn.nodes['cell-note-short'].height < 120, `short note renders < 120px (got ${zoomedIn.nodes['cell-note-short'].height})`);

  // Zoom out past ZOOM_BREAKPOINT (-1.7) using Ctrl+Wheel
  const wrapperBox = await page.locator('.wiki-canvas-wrapper').boundingBox();
  assert.ok(wrapperBox, 'wrapper has bounding box');
  await page.mouse.move(wrapperBox.x + wrapperBox.width / 2, wrapperBox.y + wrapperBox.height / 2);
  await page.keyboard.down('Control');
  for (let i = 0; i < 10; i++) {
    await page.mouse.wheel(0, 120);
    await page.waitForTimeout(30);
  }
  await page.keyboard.up('Control');
  await page.waitForTimeout(600);

  const zoomedOut = await readNodeSizes();
  assert.equal(zoomedOut.zoomedOut, true, 'entered mod-zoomed-out state');
  for (const id of ['cell-md-tall', 'cell-md-med', 'cell-plan-1', 'cell-note-short']) {
    assert.equal(zoomedOut.nodes[id].hasPlaceholder, true, `${id} shows LOD placeholder when zoomed out`);
    assert.ok(
      Math.abs(zoomedOut.nodes[id].width - zoomedIn.nodes[id].width) <= 2,
      `${id} width unchanged in LOD (${zoomedOut.nodes[id].width} vs ${zoomedIn.nodes[id].width})`,
    );
    assert.ok(
      Math.abs(zoomedOut.nodes[id].height - zoomedIn.nodes[id].height) <= 2,
      `${id} height unchanged in LOD (${zoomedOut.nodes[id].height} vs ${zoomedIn.nodes[id].height})`,
    );
  }
  assert.equal(zoomedOut.edgePath, zoomedIn.edgePath, 'edge geometry stays identical in LOD mode');

  // Reload while saved viewport is zoomed out -> verify persisted measured heights keep identical shape
  await openEntry();
  const reloadedZoomedOut = await readNodeSizes();
  assert.equal(reloadedZoomedOut.zoomedOut, true, 'reload restores zoomed-out viewport');
  for (const id of ['cell-md-tall', 'cell-md-med', 'cell-plan-1', 'cell-note-short']) {
    assert.equal(reloadedZoomedOut.nodes[id].hasPlaceholder, true, `${id} renders LOD placeholder after reload`);
    assert.ok(
      Math.abs(reloadedZoomedOut.nodes[id].height - zoomedIn.nodes[id].height) <= 2,
      `${id} height preserved across reload (${reloadedZoomedOut.nodes[id].height} vs ${zoomedIn.nodes[id].height})`,
    );
  }

  // Zoom back in -> verify heights stay consistent with no flicker/regression
  await page.mouse.move(wrapperBox.x + wrapperBox.width / 2, wrapperBox.y + wrapperBox.height / 2);
  await page.keyboard.down('Control');
  for (let i = 0; i < 10; i++) {
    await page.mouse.wheel(0, -120);
    await page.waitForTimeout(30);
  }
  await page.keyboard.up('Control');
  await page.waitForTimeout(600);

  const zoomedBackIn = await readNodeSizes();
  assert.equal(zoomedBackIn.zoomedOut, false, 'returned to zoomed-in state');
  for (const id of ['cell-md-tall', 'cell-md-med', 'cell-plan-1', 'cell-note-short']) {
    assert.equal(zoomedBackIn.nodes[id].hasPlaceholder, false, `${id} exits LOD placeholder`);
    assert.ok(
      Math.abs(zoomedBackIn.nodes[id].height - zoomedIn.nodes[id].height) <= 2,
      `${id} height preserved after zooming back in (${zoomedBackIn.nodes[id].height} vs ${zoomedIn.nodes[id].height})`,
    );
  }

  assert.equal(errors.length, 0, `no uncaught page errors: ${errors.join('; ')}`);
  console.log('PASS: Canvas LOD placeholder preserves exact shape & size for auto-height cells');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

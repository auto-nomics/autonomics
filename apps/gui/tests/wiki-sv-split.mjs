import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import assert from 'node:assert/strict';
import { cellsRoute, openCellEditor } from './wiki-cell-helpers.mjs';

const origin = 'http://127.0.0.1:1442';
const owner = 'a2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const entry = { id: owner, title: '双列拖拽', content: '# 标题\n\n第一段。\n\n第二段。', alias: [], tags: [], ctime: 1, mtime: 1 };
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1442', '--strictPort', '--bypass-lock']);
let output = '', browser, page;
vite.stdout.on('data', data => output += data);
vite.stderr.on('data', data => output += data);
const errors = [];
const first = () => page.locator('[data-wiki-pane="first"]');
const pane = () => first().locator('.wiki-vditor-body');
// Position of the divider's centre as a fraction of the row, plus the pane boxes.
const layout = () => pane().evaluate(body => {
  const box = selector => { const r = body.querySelector(selector).getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; };
  const row = body.getBoundingClientRect(), handle = box('.wiki-sv-split-handle');
  return { row: { x: row.x, w: row.width }, handle, source: box('.vditor-sv'), preview: box('.vditor-preview'), ratio: (handle.x + handle.w / 2 - row.x) / row.width };
});
const near = (actual, expected, what) => assert.ok(Math.abs(actual - expected) < 0.02, `${what}: expected ${expected}, got ${actual}`);
const drag = async to => {
  const from = await layout();
  const y = from.handle.y + from.handle.h / 2;
  const x = from.handle.x + from.handle.w / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  for (let step = 1; step <= 8; step++) {
    await page.mouse.move(x + (to - x) * step / 8, y);
    await page.evaluate(() => new Promise(requestAnimationFrame));
  }
  await page.mouse.up();
  return layout();
};
try {
  const deadline = Date.now() + 30000;
  while (!output.includes(origin)) {
    assert.equal(vite.exitCode, null, output); assert.ok(Date.now() < deadline, output);
    await new Promise(resolve => setTimeout(resolve, 30));
  }
  browser = await chromium.launch({ executablePath: process.env.PDF_TEST_CHROMIUM || '/usr/bin/chromium', args: ['--no-sandbox'] });
  page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1500, height: 1000 } });
  page.setDefaultTimeout(20000);
  page.on('pageerror', error => errors.push(error.message));
  await page.route(origin + '/', route => route.fulfill({ contentType: 'text/html', body: '<html><body></body></html>' }));
  await page.route('**/api/v1/**', async route => {
    if (await cellsRoute(entry, route)) return;
    if (route.request().method() === 'GET' && new URL(route.request().url()).pathname.endsWith(owner)) {
      await route.fulfill({ json: entry });
      return;
    }
    await route.fulfill({ json: { entries: [], attachments: [], in_links: [], out_links: [], unlinked_mentions: [], versions: [] } });
  });
  await page.goto(origin);
  await page.evaluate(async owner => {
    await import('/src/app.css');
    const { default: refresh } = await import('/@react-refresh');
    refresh.injectIntoGlobalHook(window); window.$RefreshReg$ = () => {}; window.$RefreshSig$ = () => value => value;
    window.__vite_plugin_react_preamble_installed__ = true;
    const { mount } = await import('/tests/wiki-images-mount.tsx'); mount(owner);
  }, owner);
  // The entry opens as cells; its Markdown cell is edited on its own.
  await openCellEditor(first());
  await first().locator('.vditor-ir [contenteditable="true"]').waitFor();
  await first().getByRole('group', { name: 'Wiki 编辑方式' }).getByRole('button', { name: '双列编辑', exact: true }).click();
  await first().locator('.vditor-preview h1').waitFor();
  // The divider is appended by the layout pass that follows the mode switch.
  await first().locator('.wiki-sv-split-handle').waitFor({ state: 'visible' });

  // Equal columns by default, and a divider tall enough to grab.
  const initial = await layout();
  near(initial.ratio, 0.5, "default split");
  assert.ok(initial.source.w > 100 && initial.preview.w > 100, JSON.stringify(initial));
  assert.ok(initial.handle.h >= initial.source.h, `divider spans the source column: ${JSON.stringify(initial)}`);

  // Dragging the divider moves it where the pointer goes, in both directions.
  const wide = await drag(initial.row.x + initial.row.w * 0.75);
  near(wide.ratio, 0.75, 'after dragging right');
  const narrow = await drag(initial.row.x + initial.row.w * 0.25);
  near(narrow.ratio, 0.25, 'after dragging left');
  assert.ok(Math.abs(narrow.preview.w - initial.row.w * 0.75) < 12, `preview takes the remainder: ${JSON.stringify(narrow)}`);

  // Far drags clamp instead of collapsing either column.
  const clamped = await drag(initial.row.x + initial.row.w * 2);
  near(clamped.ratio, 0.8, 'clamped upper bound');
  const floor = await drag(initial.row.x - initial.row.w);
  near(floor.ratio, 0.2, 'clamped lower bound');
  assert.ok(floor.source.w > 50 && floor.preview.w > 50, JSON.stringify(floor));

  // The auto-height column keeps its height in sync, and typing still works.
  assert.ok(floor.source.h >= 260, JSON.stringify(floor));
  const before = await first().locator('.vditor-sv').inputValue();
  await first().locator('.vditor-sv').press('Control+End');
  await page.keyboard.type('拖拽后编辑');
  assert.equal(await first().locator('.vditor-sv').inputValue(), `${before}拖拽后编辑`);
  await first().locator('.vditor-preview').getByText('拖拽后编辑', { exact: false }).waitFor();
  // The cell's own save is what writes the entry.
  await first().getByRole('button', { name: '保存 cell', exact: true }).click();
  await first().locator('.wiki-vditor').waitFor({ state: 'detached' });
  assert.ok(entry.content.includes('拖拽后编辑'), entry.content);
  assert.equal(entry.cells.length, 1, 'the body was saved as one Markdown cell');

  // The divider only exists in split mode. (Checked before saving above.)
  await openCellEditor(first());
  await first().getByRole('group', { name: 'Wiki 编辑方式' }).getByRole('button', { name: '实时渲染', exact: true }).click();
  await first().locator('.wiki-sv-split-handle').waitFor({ state: 'hidden' });

  assert.deepEqual(errors, []);
  console.log('Wiki split divider: equal default, two-way drag, clamping, auto-height and typing passed');
} catch (error) {
  if (page) await page.screenshot({ path: '/tmp/wiki-sv-split-failure.png' }).catch(() => {});
  throw error;
} finally { await browser?.close(); vite.kill(); }

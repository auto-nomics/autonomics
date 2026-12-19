import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import assert from 'node:assert/strict';
import { cellDraft, cellsRoute, openCellEditor, saveCell, shownMode, switchMode } from './wiki-cell-helpers.mjs';

const origin = 'http://127.0.0.1:1441';
const owner = 'a2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const image = 'b2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const demoId = 'd2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const savedDemoId = 'e2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const revisedDemoId = 'f2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const target = { id: 'c2666ff7-a305-456e-8f4e-a7733b7bc2f0', title: '相关词条', content: '关联说明', alias: [], tags: [], ctime: 1, mtime: 1 };
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNQaHjwHwAExAKAc00zmAAAAABJRU5ErkJggg==', 'base64');
const demoFence = (id, title) => ['```wiki-demo', 'wiki-demo://' + owner + '/' + id, 'title ' + title, '```'].join('\n');
const demoSource = [
  'import { useDemo, Demo, Plot, Readout } from "@autonomics/agent-demo";',
  'export default function Example() {',
  '  const demo = useDemo({ n: 2 }, [{ title: "原值", values: { n: 2 } }, { title: "翻倍", values: { n: 4 }, duration: 0 }]);',
  '  return <Demo title="演示里的图"><Plot label="参数演示" xDomain={[0, 1]} yDomain={[0, 5]} series={[{label: "曲线", sample: x => demo.values.n * x}]} /><Readout label="结果">{demo.values.n}</Readout></Demo>;',
  '}',
].join('\n');
const demoMeta = (id, filename) => ({ entry_id: owner, attachment_id: id, filename,
  mime: 'application/vnd.autonomics.demo+tsx', size: demoSource.length, sha256: 'demo' });
const demos = new Map([[demoId, { attachment: demoMeta(demoId, '原始演示.tsx'), source: demoSource, markdown: demoFence(demoId, '原始演示') }]]);
const initial = [
  '# 编辑器迁移', '', '第一段 **粗体**，[[相关词条]] 与 [[相关词条|别名显示]]，[[未建立]]。`[[代码字面量]]`', '',
  '- [ ] 待办事项', '- [x] 已完成事项', '',
  '| 列一 | 列二 |', '| --- | --- |', '| A | B |', '| C | D |', '',
  '行内公式 $E=mc^2$。', '', '$$', '\\int_0^1 x^2 dx', '$$', '',
  '括号公式 \\(a^2+b^2=c^2\\)。`\\(literal\\)`', '', '\\[', '\\sum_{i=1}^n i', '\\]', '',
  '```typescript', 'const answer = 42;', '// [[代码块字面量]]', '```', '',
  '```mermaid', 'graph LR', '  A-->B', '```', '',
  '试着拖动切点。', '', demoFence(demoId, '原始演示'), '', '组件之后的正文。', '',
  `![原有图片](wiki-attach://${owner}/${image})`, '', '最后一段', '',
].join('\n');
const entry = { id: owner, title: '编辑器迁移', content: initial, alias: [], tags: [], ctime: 1, mtime: 1 };
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1441', '--strictPort', '--bypass-lock']);
let output = '', browser, page;
vite.stdout.on('data', data => output += data);
vite.stderr.on('data', data => output += data);
const errors = [], external = [], missing = [];
const draft = () => cellDraft(page, owner);
const first = () => page.locator('[data-wiki-pane="first"]');
const editor = () => first().locator('.wiki-md-editor .cm-content');
const mode = async name => switchMode(first(), { source: '源码', ir: '实时渲染' }[name]);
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
  page.on('request', request => { if (/^https?:/.test(request.url()) && !request.url().startsWith(origin)) external.push(request.url()); });
  page.on('response', response => { if (response.status() >= 400) missing.push(`${response.status()} ${response.url()}`); });
  await page.route(origin + '/', route => route.fulfill({ contentType: 'text/html', body: '<html><body></body></html>' }));
  await page.route('**/api/v1/**', async route => {
    const url = new URL(route.request().url());
    const path = url.pathname;
    if (path.endsWith('/demo')) return route.fulfill({ json: demos.get(path.split('/').at(-2)) });
    if (path.endsWith('/demos') && route.request().method() === 'POST') {
      const body = route.request().postDataJSON();
      const id = body.previous_attachment_id ? revisedDemoId : savedDemoId;
      const payload = { attachment: demoMeta(id, body.filename), markdown: demoFence(id, body.filename.replace(/\.tsx$/, '')) };
      demos.set(id, { ...payload, source: body.source });
      return route.fulfill({ status: 201, json: payload });
    }
    if (path.endsWith('/attachments')) return route.fulfill({ json: { attachments: [...demos.values()].map(value => value.attachment) } });
    if (path.endsWith('/raw')) return route.fulfill({ contentType: 'image/png', body: png });
    // The entry is written through its cells.
    if (await cellsRoute(entry, route)) return;
    if (path.endsWith('/search')) return route.fulfill({ json: { results: [{ entry_id: target.id, score: 1 }] } });
    if (path.endsWith(target.id)) return route.fulfill({ json: target });
    if (path.endsWith(owner)) return route.fulfill({ json: entry });
    if (path.endsWith('/entries')) return route.fulfill({ json: { entries: url.searchParams.get('title') === '未建立' ? [] : [target] } });
    return route.fulfill({ json: { entries: [target], attachments: [], in_links: [], out_links: [], unlinked_mentions: [], versions: [] } });
  });
  await page.goto(origin);
  await page.evaluate(async owner => {
    await import('/src/app.css');
    const { default: refresh } = await import('/@react-refresh');
    refresh.injectIntoGlobalHook(window); window.$RefreshReg$ = () => {}; window.$RefreshSig$ = () => value => value;
    window.__vite_plugin_react_preamble_installed__ = true;
    window.wikiNavigations = [];
    const wiki = await import('/src/features/wiki/wiki-state.ts');
    wiki.registerWikiOpener((id, options) => window.wikiNavigations.push({ id, options }));
    const { mount } = await import('/tests/wiki-images-mount.tsx'); mount(owner, true);
  }, owner);
  // The entry is a cell document; its Markdown cell is edited in place.
  await openCellEditor(first());
  await editor().waitFor();
  await first().locator('.wiki-md-editor .cm-content strong').waitFor();
  await first().locator('.wiki-md-editor .cm-content table').waitFor();
  // Optional: the editor's own rendering, to compare with the page theme.
  if (process.env.WIKI_EDIT_SCREENSHOT) await page.screenshot({ path: process.env.WIKI_EDIT_SCREENSHOT });
  await first().locator('.wiki-md-editor .cm-content .katex').first().waitFor();
  await first().locator('.wiki-md-editor .cm-content .language-mermaid svg').waitFor();
  await page.waitForFunction(() => document.querySelector('[data-wiki-pane="first"] .wiki-md-editor .cm-md-image-wrap img')?.naturalWidth > 0);
  assert.equal(await draft(), initial, 'opening the editor must not normalize the stored document');
  for (const name of ['source', 'ir']) await mode(name);
  assert.equal(await draft(), initial, 'switching modes alone must not change the draft');
  await editor().locator('[data-wikilink="相关词条"]').filter({ hasText: '别名显示' }).waitFor();
  await editor().locator('[data-wikilink="未建立"].md-wikilink--missing').waitFor();
  // Verify pixel-identical wikilink styles between editing mode (left pane) and preview mode (right pane)
  const previewPane = page.locator('[data-wiki-pane="second"]');
  await previewPane.locator('.wiki-md [data-wikilink="相关词条"].md-wikilink--resolved').first().waitFor();
  await previewPane.locator('.wiki-md [data-wikilink="未建立"].md-wikilink--missing').first().waitFor();
  const readLinkStyle = async (locator) => locator.evaluate(el => {
    const cs = getComputedStyle(el);
    return {
      color: cs.color,
      textDecorationLine: cs.textDecorationLine,
      borderBottomStyle: cs.borderBottomStyle,
      borderBottomColor: cs.borderBottomColor,
      cursor: cs.cursor,
    };
  });
  assert.deepEqual(
    await readLinkStyle(editor().locator('[data-wikilink="相关词条"]').first()),
    await readLinkStyle(previewPane.locator('.wiki-md [data-wikilink="相关词条"]').first()),
    'resolved wikilink style in edit mode matches preview mode exactly',
  );
  assert.deepEqual(
    await readLinkStyle(editor().locator('[data-wikilink="未建立"].md-wikilink--missing').first()),
    await readLinkStyle(previewPane.locator('.wiki-md [data-wikilink="未建立"].md-wikilink--missing').first()),
    'missing wikilink style in edit mode matches preview mode exactly',
  );
  assert.equal(await editor().locator('[data-wikilink="代码字面量"], [data-wikilink="代码块字面量"]').count(), 0, 'code stays literal');
  await editor().locator('[data-wikilink="相关词条"]').first().click({ modifiers: ['Control'] });
  await page.waitForFunction(() => window.wikiNavigations.length === 1);
  assert.equal(await page.evaluate(() => window.wikiNavigations[0].id), target.id);
  await editor().locator('[data-wikilink="相关词条"]').filter({ hasText: '别名显示' }).click();
  assert.ok(await editor().locator('.cm-line').filter({ hasText: '相关词条|别名显示' }).first().evaluate(element => element.textContent.includes('[[相关词条|别名显示]]')), 'clicking a link exposes editable source');
  await editor().locator('.cm-line').filter({ hasText: '最后一段' }).click();
  await editor().locator('[data-wikilink="相关词条"]').filter({ hasText: '别名显示' }).waitFor();
  const gutter = await editor().locator('.cm-md-h1').evaluate(heading => ({
    left: heading.getBoundingClientRect().left - 24,
    viewport: heading.closest('.wiki-md-editor-document').getBoundingClientRect().left,
  }));
  assert.ok(gutter.left >= gutter.viewport + 8, 'heading labels have an unclipped gutter');
  // Inside a cell the editor is as tall as its content: the page scrolls, not
  // the cell, so the whole-document editor's internal scrolling is gone.
  const sizing = await first().locator('.wiki-md-editor-document').evaluate(element => ({
    scroll: element.scrollHeight - element.clientHeight, position: getComputedStyle(element).position,
  }));
  assert.equal(sizing.scroll, 0, `the cell editor does not scroll on its own: ${JSON.stringify(sizing)}`);

  await editor().press('Control+End');
  await page.keyboard.type('即时编辑内容');
  // Save immediately, before Vditor's normal undo/input debounce.
  await saveCell(first());
  await first().locator('.wiki-md').getByText('即时编辑内容', { exact: false }).waitFor();
  assert.equal(entry.cells.length, 1, 'the body was saved as one Markdown cell');
  assert.ok(entry.content.includes('即时编辑内容'), entry.content);
  assert.ok(entry.content.includes('[[相关词条]]') && entry.content.includes('[[相关词条|别名显示]]'), entry.content);
  assert.ok(entry.content.includes(`wiki-attach://${owner}/${image}`), entry.content);
  assert.ok(!entry.content.includes('blob:') && !entry.content.includes('/attachments/'), entry.content);
  assert.ok(entry.content.includes(demoFence(demoId, '原始演示')), 'the demo block survives a save from rich editing');
  await first().locator('.wiki-md').getByText('组件之后的正文。', { exact: true }).waitFor();
  // Optional: what a demo looks like in the flow of an entry.
  if (process.env.WIKI_SCREENSHOT) await page.screenshot({ path: process.env.WIKI_SCREENSHOT });
  const demo = first().locator('.wiki-md').getByRole('region', { name: '原始演示' });
  // Demos start automatically when the entry is opened.
  await demo.frameLocator('iframe').frameLocator('iframe').locator('.ad-demo').waitFor();
  const frame = demo.frameLocator('iframe').frameLocator('iframe');
  // The attachment's title is the only title: the demo's own heading is not shown.
  assert.equal(await frame.locator('.ad-heading h1').evaluate(heading => getComputedStyle(heading).display), 'none');
  assert.equal(await frame.locator('.ad-readout strong').innerText(), '2');
  // Focus the canvas card so its inner interactive demo controls are clickable.
  const blocker = first().locator('[data-cell-kind="md"] .wiki-canvas-content-blocker');
  if (await blocker.count()) await blocker.first().click({ position: { x: 10, y: 10 } });
  await demo.getByRole('combobox', { name: '跳到步骤' }).click();
  // The select popup is portaled to the body, outside the demo region.
  await page.locator('[data-slot=select-content]').getByRole('option').nth(1).click(); // step index 1
  await frame.locator('.ad-readout strong').getByText('4', { exact: true }).waitFor();
  assert.equal(await frame.locator('body').evaluate(() => {
    try { return !!parent.document; } catch { return false; }
  }), false);
  const networkProbe = 'https://wiki-demo.invalid/blocked';
  assert.equal(await frame.locator('body').evaluate(async (_, url) => {
    try { await fetch(url); return true; } catch { return false; }
  }, networkProbe), false);
  const blockedNavigation = page.waitForEvent('framenavigated', { predicate: frame => frame.url().startsWith('chrome-error:') });
  await frame.locator('body').evaluate((_, url) => {
    setTimeout(() => { location.href = url; }, 0);
  }, networkProbe);
  await blockedNavigation;
  assert.ok(!external.includes(networkProbe), 'the sandbox blocks both fetch and frame navigation');
  await demo.getByRole('button', { name: '重启演示' }).click();
  await frame.locator('.ad-readout strong').getByText('2', { exact: true }).waitFor();
  await demo.getByRole('button', { name: '停止演示' }).click();
  assert.equal(await demo.locator('iframe').count(), 0);

  await openCellEditor(first());
  await editor().waitFor();
  // Source mode is the Markdown itself in a plain text editor, with no
  // preview beside it.
  await mode('source');
  const sourceEditor = first().locator('.wiki-md-editor[data-wiki-editor-mode="sv"] .cm-content');
  await sourceEditor.waitFor({ state: 'visible' });
  // Optional: what source mode looks like.
  if (process.env.WIKI_SOURCE_SCREENSHOT) await page.screenshot({ path: process.env.WIKI_SOURCE_SCREENSHOT });
  assert.equal(await first().locator('.wiki-md-editor .cm-md-table-wrap').count(), 0, 'no live preview in source mode');
  await sourceEditor.click();
  await sourceEditor.press('Control+End');
  await page.keyboard.type('源码编辑验证');
  assert.ok((await draft()).includes('源码编辑验证'));
  await page.keyboard.type(' 源码【【相关词条】】 保留【单括号】\n```\n【【代码块】】\n```\n\n源码尾段');
  const sourceVal = await draft();
  assert.ok(sourceVal.includes('源码[[相关词条]]'), `source mode converts 【【/】】 to [[/]]: ${sourceVal}`);
  assert.ok(sourceVal.includes('保留【单括号】'), `single Chinese brackets stay untouched: ${sourceVal}`);
  assert.ok(sourceVal.includes('【【代码块】】'), `fenced code stays untouched in source mode: ${sourceVal}`);
  // Switching modes carries the text along: what was typed as source is
  // still there in instant-render mode.
  await mode('ir');
  await editor().waitFor();
  assert.ok((await draft()).includes('源码编辑验证'), (await draft()));
  await editor().press('Control+End');
  await page.keyboard.type('模式切换后继续编辑');
  await saveCell(first());
  await first().getByRole('heading', { name: entry.title, exact: true }).waitFor();
  assert.ok(entry.content.includes('模式切换后继续编辑'), entry.content);
  assert.ok(entry.content.includes('源码编辑验证'), entry.content);
  assert.ok(entry.content.includes('[[相关词条]]'), entry.content);
  assert.ok(entry.content.includes(`wiki-attach://${owner}/${image}`), entry.content);
  assert.ok(entry.content.includes('E=mc^2') && entry.content.includes('\\int_0^1 x^2 dx'), entry.content);
  assert.ok(entry.content.includes('\\(a^2+b^2=c^2\\)') && entry.content.includes('\\sum_{i=1}^n i'), entry.content);
  assert.ok(entry.content.includes('`\\(literal\\)`'), 'math-like code stays literal');
  assert.ok(entry.content.includes(demoFence(demoId, '原始演示')));

  await openCellEditor(first());
  await editor().click();
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  const previousLinks = (await draft()).split('[[相关词条]]').length;
  await page.keyboard.type('[[');
  await first().locator('[data-wiki-hint] button').filter({ hasText: target.title }).click();
  await page.waitForFunction(async ({ owner, previousLinks }) => (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(owner).split('[[相关词条]]').length > previousLinks, { owner, previousLinks });

  // Chinese IME double brackets `【【` convert to `[[` and open the wikilink hint
  // even right after Chinese text without a space; `】】` closes an open `[[`.
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('参见【【');
  await first().locator('[data-wiki-hint] button').filter({ hasText: target.title }).click();
  await page.waitForFunction(async ({ owner }) => (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(owner).includes('参见[[相关词条]]'), { owner });
  // Typing immediately after picking a hint must land to the right of the link.
  await page.keyboard.type('之后');
  assert.ok((await draft()).includes('参见[[相关词条]] 之后') || (await draft()).includes('参见[[相关词条]]之后'), `caret must sit to the right of inserted wikilink: ${await draft()}`);
  await page.keyboard.type('又见【【手工词条】】保留【单括号】 `【【行内代码】】`');
  const irChineseDraft = await draft();
  assert.ok(irChineseDraft.includes('又见[[手工词条]]'), `IR mode converts 【【/】】 to [[/]]: ${irChineseDraft}`);
  assert.ok(irChineseDraft.includes('保留【单括号】'), `IR mode keeps single 【】: ${irChineseDraft}`);
  assert.ok(irChineseDraft.includes('`【【行内代码】】`'), `IR mode skips inline code: ${irChineseDraft}`);

  // Auto-pairing Chinese IME (`【【|】】`) converts to `[[|]]` and hint selection
  // consumes the auto-paired `]]` without leaving `]]]]`.
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('成对【【】】');
  await page.keyboard.press('ArrowLeft');
  await page.keyboard.press('ArrowLeft');
  await page.evaluate(() => {
    const cm = document.querySelector('[data-wiki-pane="first"] .wiki-md-editor .cm-content');
    cm.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true, data: '【' }));
  });
  await first().locator('[data-wiki-hint] button').filter({ hasText: target.title }).click();
  await page.waitForFunction(async ({ owner }) => (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(owner).includes('成对[[相关词条]]'), { owner });
  assert.ok(!(await draft()).includes('成对[[相关词条]]]]'), `auto-paired ]] must not duplicate: ${await draft()}`);

  // The other pane is not editing this cell. It follows the entry once the
  // cell is saved, and reopening the cell continues from the saved text.
  const second = page.locator('[data-wiki-pane="second"]');
  await editor().press('Control+End');
  await page.keyboard.type('另一分屏编辑');
  await saveCell(first());
  await second.locator('.wiki-md').getByText('另一分屏编辑', { exact: false }).waitFor();
  assert.equal(entry.cells.length, 1, 'the other pane saved nothing of its own');
  await openCellEditor(first());
  assert.ok((await draft()).includes('另一分屏编辑'), 'the saved text is the draft when the cell reopens');
  await editor().click();
  await editor().press('Control+End');
  await editor().getByText('另一分屏编辑', { exact: false }).waitFor();
  await editor().press('Control+Home');
  await page.evaluate(async () => { const theme = await import('/src/lib/theme.ts'); theme.setThemeMode('light'); });
  await page.waitForFunction(() => document.querySelector('[data-wiki-pane="first"] .wiki-md-editor')?.getAttribute('data-wiki-theme') === 'light');
  const tableColors = () => first().locator('.wiki-md-editor .cm-content table').evaluate(table => {
    const sample = document.createElement('span');
    sample.style.color = 'var(--foreground)';
    sample.style.backgroundColor = 'var(--muted)';
    sample.style.borderColor = 'var(--border)';
    table.append(sample);
    const expected = getComputedStyle(sample);
    const actual = getComputedStyle(table.querySelector('th'));
    const result = { color: actual.color, background: actual.backgroundColor, border: actual.borderColor, expectedColor: expected.color, expectedBackground: expected.backgroundColor, expectedBorder: expected.borderColor };
    sample.remove();
    return result;
  });
  const light = await tableColors();
  assert.equal(light.color, light.expectedColor);
  assert.equal(light.background, light.expectedBackground);
  assert.equal(light.border, light.expectedBorder);
  await page.evaluate(async () => { const theme = await import('/src/lib/theme.ts'); theme.setThemeMode('dark'); });
  await first().locator('.wiki-md-editor[data-wiki-theme="dark"]').waitFor();
  // Optional: the editor under the dark theme, with its table.
  if (process.env.WIKI_EDIT_SCREENSHOT) await page.screenshot({ path: process.env.WIKI_EDIT_SCREENSHOT });
  const dark = await tableColors();
  assert.equal(dark.color, dark.expectedColor);
  assert.equal(dark.background, dark.expectedBackground);
  assert.equal(dark.border, dark.expectedBorder);
  assert.notEqual(dark.background, light.background, 'table follows the active theme');
  assert.ok(!(await draft()).includes('aliases'), 'metadata must not be serialized into Markdown');

  // Native keyboard commands and the visible selector share the current mode.
  await editor().click();
  await editor().press('Control+End');
  await page.keyboard.press('Alt+Control+9');
  await first().getByRole('button', { name: 'Wiki 编辑方式', exact: true }).and(first().locator('[data-wiki-mode="sv"]')).waitFor();
  assert.equal(await page.evaluate(() => localStorage.getItem('autonomics.wiki.editingMode')), 'sv');
  await page.evaluate(async owner => {
    const fixture = await import('/tests/wiki-images-mount.tsx');
    fixture.unmount(); fixture.mount(owner, true);
  }, owner);
  await openCellEditor(first());
  await first().locator('.wiki-md-editor[data-wiki-editor-mode="sv"]').waitFor({ state: 'visible' });
  assert.equal(await shownMode(first()), 'sv', 'the selected mode survives reopening');

  await saveCell(first());
  await first().getByRole('heading', { name: entry.title, exact: true }).waitFor();
  // A demo is added directly as an empty cell, then authored in place on double-click.
  await first().locator('.wiki-canvas-dock').getByRole('button', { name: '添加演示', exact: true }).click();
  const demoCellEl = first().locator('[data-cell-kind="demo"]');
  await demoCellEl.waitFor();
  assert.equal(await page.getByRole('dialog').count(), 0, 'adding a demo cell opens no dialog');
  assert.equal(entry.cells.length, 2, 'the empty demo became a cell of its own');
  await demoCellEl.locator('.wiki-canvas-node-label').dblclick({ force: true });
  await demoCellEl.getByLabel('文件名').fill('新演示.tsx');
  await demoCellEl.getByLabel('TSX 源码').fill(demoSource);
  const exported = page.waitForEvent('download');
  await demoCellEl.getByRole('button', { name: '导出独立 HTML' }).click();
  const download = await exported;
  assert.equal(download.suggestedFilename(), '新演示.html');
  const offline = await browser.newContext({ offline: true });
  try {
    const demoPage = await offline.newPage();
    await demoPage.setContent(await readFile(await download.path(), 'utf8'));
    await demoPage.frameLocator('iframe').locator('.ad-demo').waitFor();
    assert.equal(await demoPage.title(), '新演示', 'the exported file is titled by the attachment');
  } finally {
    await offline.close();
  }
  const saveDemoCells = page.waitForResponse(response => response.url().endsWith(`/entries/${owner}/cells`) && response.request().method() === 'PUT');
  await demoCellEl.getByRole('button', { name: '保存 cell', exact: true }).click();
  await saveDemoCells;
  // The cell owns the new attachment; its Markdown projection is the demo block.
  const demoCell = entry.cells.at(-1);
  assert.equal(demoCell.kind, 'demo', JSON.stringify(entry.cells));
  assert.equal(demoCell.body.attachment_id, savedDemoId);
  assert.equal(entry.cells.length, 2, 'saving updated the existing demo cell in place');
  assert.ok(entry.content.includes(demoFence(savedDemoId, '新演示')), entry.content);
  const newDemo = demoCellEl.getByRole('region', { name: '新演示' });
  await newDemo.waitFor();
  // Double-clicking the demo header edits its source in place too (no dialog).
  await demoCellEl.locator('.wiki-canvas-node-label').dblclick({ force: true });
  assert.equal(await page.getByRole('dialog').count(), 0, 'editing a demo opens no dialog');
  const editSource = demoCellEl.getByLabel('TSX 源码');
  await editSource.waitFor();
  assert.equal(await editSource.inputValue(), demoSource);
  const revisedSource = demoSource.replace('演示里的图', '新版本里的图');
  await editSource.fill(revisedSource);
  const revisionPost = page.waitForRequest(request => request.method() === 'POST' && request.url().endsWith('/demos'));
  const reviseCells = page.waitForResponse(response => response.url().endsWith(`/entries/${owner}/cells`) && response.request().method() === 'PUT');
  await demoCellEl.getByRole('button', { name: '保存 cell', exact: true }).click();
  assert.equal((await revisionPost).postDataJSON().previous_attachment_id, savedDemoId);
  await reviseCells;
  assert.equal(demos.get(revisedDemoId).source, revisedSource);
  assert.equal(entry.cells.at(-1).body.attachment_id, revisedDemoId, 'the demo cell points at the new revision');
  const revisedDemo = demoCellEl.getByRole('region', { name: '新演示' });
  await revisedDemo.frameLocator('iframe').frameLocator('iframe').locator('.ad-demo').waitFor();
  const demoBlocker = demoCellEl.locator('.wiki-canvas-content-blocker');
  if (await demoBlocker.count()) await demoBlocker.first().click({ position: { x: 10, y: 10 } });
  await revisedDemo.getByRole('button', { name: '停止演示' }).click();

  assert.deepEqual(errors, []);
  assert.deepEqual(external, [], 'editing must work without a CDN');
  assert.deepEqual(missing, [], 'all runtime assets must be bundled');
  console.log('Vditor (cell editing): Markdown, mode switching, images, interactive demo playback and authoring passed');
} catch (error) {
  if (page) {
    console.error('page errors:', errors, 'missing:', missing);
    console.error('draft:', await draft().catch(() => 'unavailable'));
    await page.screenshot({ path: '/tmp/wiki-vditor-failure.png', fullPage: true }).catch(() => {});
  }
  throw error;
} finally { await browser?.close(); vite.kill(); }

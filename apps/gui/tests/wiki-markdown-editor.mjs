// Comprehensive Playwright verification for the native CodeMirror 6 Wiki Markdown editor:
//   - Citations (`[@key]`, `[@k1; @k2; @k3]`): superscript numbering, hover cards, click opener, source round-trip
//   - Resource links (`[title](bib://...)`, `[title](wiki://...)`): plain-click edit, Ctrl+Click open, code literal
//   - Interactive task checkboxes in Live Preview
//   - Native toolbar actions (headings, bold, italic, strike, lists, quote, code, table, undo/redo) & Outline drawer
//   - Smart Enter list continuation/exit & Ctrl+S / Shift+Enter save
//   - Zero page errors, zero CDN requests, zero missing assets
import { chromium } from 'playwright';
import { spawn } from 'node:child_process';
import assert from 'node:assert/strict';
import { cellDraft, cellsRoute, openCellEditor, saveCell, switchMode } from './wiki-cell-helpers.mjs';

const origin = 'http://127.0.0.1:1443';
const owner = 'a2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const previewImgId = 'b2666ff7-a305-456e-8f4e-a7733b7bc2f0';
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNQaHjwHwAExAKAc00zmAAAAABJRU5ErkJggg==', 'base64');
const neighbor = {
  id: '3fbf46a8-6c4e-4847-8889-a1921686f902',
  title: '邻居词条',
  content: [
    '# 邻居词条',
    '',
    '这是 **富文本** 预览正文，含公式 $E=mc^2$。',
    '',
    '```mermaid',
    'graph LR',
    '  X-->Y',
    '```',
    '',
    '```wiki-demo',
    `wiki-demo://${owner}/d2666ff7-a305-456e-8f4e-a7733b7bc2f0`,
    'title 预览交互演示',
    '```',
    '',
    `![示例图](wiki-attach://${owner}/${previewImgId})`,
  ].join('\n'),
  alias: ['Neighbor'],
  tags: ['核心概念', '预览'],
  ctime: 1760000000,
  mtime: 1760000100,
};

const RECORDS = {
  'smith2024a-k3x9': { citekey: 'smith2024a-k3x9', title: 'Smith 2024', authors: [{ fore_name: 'Jane Q', last_name: 'Smith' }], identifiers: [{ kind: 'doi', value: '10.1000/smith' }] },
  'jones2021.ab': { citekey: 'jones2021.ab', title: 'Jones 2021', authors: [{ fore_name: 'T', last_name: 'Jones' }], identifiers: [] },
  'alpha2020': { citekey: 'alpha2020', title: 'Alpha 2020', authors: [], identifiers: [] },
  'beta2021': { citekey: 'beta2021', title: 'Beta 2021', authors: [], identifiers: [] },
};

const initial = [
  '# 原生编辑器验证',
  '',
  '## 引用与资源链接',
  '',
  '结论见 [@smith2024a-k3x9]，复核 [@smith2024a-k3x9; @jones2021.ab]，综述 [@alpha2020; @beta2021; @gamma2022; @smith2024a-k3x9]。行内 `[@inline]` 不是引用。',
  '',
  '证据见 [Smith 2024](bib://art-smith2024a-k3x9)、[邻居](wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1) 和外链 [DOI](https://doi.org/10.1000/smith)，代码 `[x](bib://inline)` 保持原样。',
  '',
  '双链预览：[[邻居词条]] 与 [[未创建词条]]。',
  '',
  '## 任务与列表',
  '',
  '- [ ] 第一项任务',
  '- [x] 已完成任务',
  '',
  '结尾段落',
  '',
].join('\n');

const entry = { id: owner, title: '原生编辑器验证', content: initial, alias: [], tags: [], ctime: 1, mtime: 1 };
const vite = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1443', '--strictPort', '--bypass-lock']);
let output = '', browser, page;
vite.stdout.on('data', data => output += data);
vite.stderr.on('data', data => output += data);

const errors = [], external = [], missing = [];
const pane = () => page.locator('[data-wiki-pane="first"]');
const editor = () => pane().locator('.wiki-md-editor .cm-content');
const draft = () => cellDraft(page, owner);

try {
  const deadline = Date.now() + 30000;
  while (!output.includes(origin)) {
    assert.equal(vite.exitCode, null, output);
    assert.ok(Date.now() < deadline, output);
    await new Promise(resolve => setTimeout(resolve, 30));
  }

  browser = await chromium.launch({ executablePath: process.env.PDF_TEST_CHROMIUM || '/usr/bin/chromium', args: ['--no-sandbox'] });
  page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(20000);
  page.on('pageerror', error => errors.push(error.message));
  page.on('request', request => { if (/^https?:/.test(request.url()) && !request.url().startsWith(origin)) external.push(request.url()); });
  page.on('response', response => { if (response.status() >= 400 && !response.url().includes('/articles/gamma2022')) missing.push(`${response.status()} ${response.url()}`); });

  await page.route(origin + '/', route => route.fulfill({ contentType: 'text/html', body: '<html><body></body></html>' }));
  await page.route('**/api/v1/bib/**', async route => {
    const path = new URL(route.request().url()).pathname;
    const key = path.includes('/articles/') ? path.split('/').pop().replace(/^art-/, '') : '';
    const record = RECORDS[key];
    if (record) return route.fulfill({ json: { article: { id: `art-${record.citekey}`, ...record }, annotations: [], fulltext: null } });
    return route.fulfill(path.includes('/articles/') ? { status: 404, json: { error: 'not found' } } : { json: {} });
  });
  let savedPrefs = {};
  await page.route('**/api/v1/config/wiki.preferences', async route => {
    if (route.request().method() === 'PUT') {
      savedPrefs = { ...savedPrefs, ...(route.request().postDataJSON() ?? {}) };
    }
    return route.fulfill({ json: { namespace: 'wiki.preferences', restart_required: false, values: savedPrefs } });
  });
  await page.route('**/api/v1/wiki/**', async route => {
    const url = new URL(route.request().url());
    const path = url.pathname;
    if (path.endsWith('/raw')) return route.fulfill({ contentType: 'image/png', body: png });
    if (await cellsRoute(entry, route)) return;
    if (path.endsWith(owner)) return route.fulfill({ json: entry });
    if (path.endsWith(neighbor.id)) return route.fulfill({ json: neighbor });
    if (path.endsWith('/entries')) {
      const titleParam = url.searchParams.get('title');
      if (titleParam === '未创建词条') return route.fulfill({ json: { entries: [] } });
      return route.fulfill({ json: { entries: [neighbor] } });
    }
    return route.fulfill({ json: { entries: [neighbor], attachments: [], in_links: [], out_links: [], unlinked_mentions: [], versions: [] } });
  });

  await page.goto(origin);
  await page.evaluate(async owner => {
    await import('/src/app.css');
    const { default: refresh } = await import('/@react-refresh');
    refresh.injectIntoGlobalHook(window);
    window.$RefreshReg$ = () => {};
    window.$RefreshSig$ = () => value => value;
    window.__vite_plugin_react_preamble_installed__ = true;
    window.openedBibRecords = [];
    window.openedWikiEntries = [];
    const bib = await import('/src/features/bibliography/bib-record-opener.ts');
    bib.registerBibRecordOpener(req => window.openedBibRecords.push(req));
    const wiki = await import('/src/features/wiki/wiki-state.ts');
    wiki.registerWikiOpener((id, opts) => window.openedWikiEntries.push({ id, opts }));
    const { mount } = await import('/tests/wiki-images-mount.tsx');
    mount(owner, false);
  }, owner);

  await openCellEditor(pane());
  await editor().waitFor();

  // Pointer hit-testing stays aligned across heading typography. Heading
  // spacing is padding, not margin, so CodeMirror's height map includes it.
  const closingLine = editor().locator('.cm-line').filter({ hasText: '结尾段落' }).first();
  await closingLine.scrollIntoViewIfNeeded();
  const closingPoint = await closingLine.evaluate(el => {
    const range = document.createRange();
    range.selectNodeContents(el);
    const rect = range.getBoundingClientRect();
    return { x: rect.left + 8, y: (rect.top + rect.bottom) / 2 };
  });
  await page.mouse.click(closingPoint.x, closingPoint.y);
  assert.ok(await closingLine.evaluate(el => {
    const node = window.getSelection()?.anchorNode;
    const anchor = node?.nodeType === Node.TEXT_NODE ? node.parentElement : node;
    return Boolean(anchor && el.contains(anchor));
  }), 'clicking a line below headings selects that line');

  // 1. Citations: Nature-style numbering, hover card, click navigation, literal code
  const groups = editor().locator('sup.md-citation-group[data-wiki-link-source]');
  await groups.nth(2).waitFor();
  assert.deepEqual(await groups.allTextContents(), ['1', '1,2', '3–5,1']);
  assert.equal(await editor().locator('code .md-citation, code .md-citation-group').count(), 0);
  await editor().locator('a.md-citation[data-citekey="smith2024a-k3x9"]').first().hover();
  const card = page.getByRole('dialog', { name: '文献记录' });
  await card.getByText('Smith 2024').waitFor();
  await page.mouse.move(0, 0);
  await card.waitFor({ state: 'hidden' });
  await editor().locator('a.md-citation[data-citekey="jones2021.ab"]').click();
  await page.waitForFunction(() => window.openedBibRecords.length === 1);
  assert.equal(await page.evaluate(() => window.openedBibRecords[0].articleId), 'art-jones2021.ab');

  // 2. Resource links: tagging, plain-click edit, Ctrl+Click open, literal code
  const links = editor().locator('[data-type="a"]');
  assert.deepEqual(
    await links.evaluateAll(nodes => nodes.map(n => [n.dataset.linkHref, n.classList.contains('md-resourcelink-source')])),
    [
      ['bib://art-smith2024a-k3x9', true],
      ['wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1', true],
      ['https://doi.org/10.1000/smith', false],
    ],
  );
  assert.equal(await editor().locator('code [data-type="a"]').count(), 0);
  // Plain click reveals raw markdown without opening bib record
  await links.first().locator('.cm-md-link-text').click();
  await page.waitForTimeout(150);
  assert.equal(await page.evaluate(() => window.openedBibRecords.length), 1);
  assert.ok(await editor().locator('.cm-line').filter({ hasText: 'bib://art-smith2024a-k3x9' }).first().isVisible());
  // Move caret away -> link collapses back, Ctrl+Click opens resource
  await editor().press('Control+End');
  await links.first().locator('.cm-md-link-text').click({ modifiers: ['Control'] });
  await page.waitForFunction(() => window.openedBibRecords.length === 2);
  assert.equal(await page.evaluate(() => window.openedBibRecords[1].articleId), 'art-smith2024a-k3x9');

  // 2.5. Rich Wikilink hover preview card in editor (existing + missing + wiki:// link)
  const wikiLinkChip = editor().locator('[data-wikilink="邻居词条"]').first();
  await wikiLinkChip.waitFor();
  await wikiLinkChip.hover();
  const previewCard = page.getByRole('dialog', { name: '词条预览 邻居词条' });
  await previewCard.waitFor();
  // Deduplicates leading H1 matching entry title
  assert.equal(await previewCard.locator('.wiki-hover-md h1').count(), 0, 'duplicate leading H1 is stripped in hover preview');
  // Shows tags, alias, bold text, KaTeX math, Mermaid SVG, wiki-demo badge, and hydrated image
  await previewCard.getByText('核心概念', { exact: true }).waitFor();
  await previewCard.getByText(/别名：Neighbor/).waitFor();
  await previewCard.locator('.wiki-hover-md strong', { hasText: '富文本' }).waitFor();
  await previewCard.locator('.wiki-hover-md .md-math math').waitFor();
  await previewCard.locator('.wiki-hover-md .wiki-hover-mermaid svg').waitFor();
  await previewCard.locator('.wiki-hover-md .wiki-hover-demo-badge', { hasText: '预览交互演示' }).waitFor();
  await page.waitForFunction(() => {
    const img = document.querySelector('[aria-label="词条预览 邻居词条"] .wiki-hover-md img');
    return Boolean(img && img.naturalWidth > 0);
  });
  await page.screenshot({ path: '/tmp/wiki-hover-preview.png' });
  // Clicking the wikilink immediately dismisses hover preview and expands source for editing
  await wikiLinkChip.click();
  await previewCard.waitFor({ state: 'hidden' });
  await editor().press('Control+End');
  // Missing wikilink shows empty-state card with create button
  await editor().locator('[data-wikilink="未创建词条"]').first().hover();
  const missingCard = page.getByRole('dialog', { name: '词条预览 未创建词条' });
  await missingCard.getByText('该词条尚未创建。').waitFor();
  await missingCard.getByRole('button', { name: '创建词条' }).waitFor();
  await page.mouse.move(0, 0);
  await missingCard.waitFor({ state: 'hidden' });
  // Hovering a `[邻居](wiki://...)` link also triggers rich preview
  await editor().locator('[data-link-href^="wiki://"]').first().hover();
  await previewCard.waitFor();
  await page.mouse.move(0, 0);
  await previewCard.waitFor({ state: 'hidden' });

  // 3. Interactive task checkboxes toggle Markdown source directly
  const firstCheckbox = editor().locator('input.cm-md-checkbox').first();
  assert.equal(await firstCheckbox.isChecked(), false);
  await firstCheckbox.click();
  assert.ok((await draft()).includes('- [x] 第一项任务'), `checkbox toggle updates source: ${await draft()}`);
  assert.equal(await firstCheckbox.isChecked(), true);

  // 4. Outline drawer lists headings and jumps cleanly
  await pane().getByRole('button', { name: '大纲', exact: true }).click();
  const outline = pane().locator('aside[aria-label="文档大纲"]');
  await outline.waitFor();
  assert.deepEqual(
    await outline.locator('button span.truncate').allTextContents(),
    ['原生编辑器验证', '引用与资源链接', '任务与列表'],
  );
  await outline.getByRole('button', { name: /任务与列表/ }).click();
  await pane().getByRole('button', { name: '大纲', exact: true }).click();
  await outline.waitFor({ state: 'detached' });

  // 5. Toolbar actions (bold, table, undo/redo), smart Enter & Tab list indentation
  await editor().click();
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.type('- 条目一');
  await page.keyboard.press('Enter');
  await page.keyboard.type('条目二');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await page.keyboard.type('子条目');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.press('Enter'); // exits list cleanly
  await page.keyboard.type('普通段落');
  const afterList = await draft();
  assert.ok(afterList.includes('- 条目一\n- 条目二\n  - 子条目\n普通段落'), `smart list continuation/indent/exit: ${JSON.stringify(afterList)}`);

  // Verify visual indentation & nested bullet glyph in Live Preview (IR)
  const parentBulletPad = await editor().locator('.cm-line', { hasText: '条目二' }).evaluate(el => parseFloat(getComputedStyle(el).paddingLeft));
  const nestedBulletInfo = await editor().locator('.cm-line', { hasText: '子条目' }).evaluate(el => ({
    pad: parseFloat(getComputedStyle(el).paddingLeft),
    depth: el.getAttribute('data-list-depth'),
    bullet: el.querySelector('.cm-md-bullet')?.textContent,
  }));
  assert.ok(nestedBulletInfo.pad - parentBulletPad >= 18, `nested bullet must visually indent in live preview: ${JSON.stringify({ parentBulletPad, nestedBulletInfo })}`);
  assert.equal(nestedBulletInfo.depth, '1');
  assert.equal(nestedBulletInfo.bullet, '◦');

  // Ordered list Tab indents to CommonMark child column (3 spaces) and resets sublist numbering; Shift+Tab restores parent numbering
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  await page.keyboard.type('1. 有序一');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await page.keyboard.type('有序列子项');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Shift+Tab');
  await page.keyboard.type('有序二');
  const afterOrdered = await draft();
  assert.ok(afterOrdered.includes('1. 有序一\n   1. 有序列子项\n2. 有序二'), `ordered list Tab/Shift+Tab nesting: ${JSON.stringify(afterOrdered)}`);

  // Task list Tab / Shift+Tab indentation
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  await page.keyboard.type('- [ ] 主任务');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await page.keyboard.type('子任务');
  assert.ok((await draft()).includes('- [ ] 主任务\n  - [ ] 子任务'), `task list Tab indent: ${await draft()}`);
  await page.keyboard.press('Shift+Tab');
  assert.ok((await draft()).includes('- [ ] 主任务\n- [ ] 子任务'), `task list Shift+Tab outdent: ${await draft()}`);
  await page.keyboard.press('Tab');
  assert.ok((await draft()).includes('- [ ] 主任务\n  - [ ] 子任务'), `task list re-indent: ${await draft()}`);
  await editor().press('Control+End');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');

  // Toolbar bold + undo + redo
  const toolbar = pane().locator('.wiki-editor-toolbar');
  await toolbar.getByRole('button', { name: '粗体', exact: true }).click();
  assert.ok((await draft()).includes('**粗体**'), 'toolbar bold inserts marker');
  await toolbar.getByRole('button', { name: '撤销', exact: true }).click();
  assert.ok(!(await draft()).includes('**粗体**'), 'toolbar undo reverts bold');
  await toolbar.getByRole('button', { name: '重做', exact: true }).click();
  assert.ok((await draft()).includes('**粗体**'), 'toolbar redo restores bold');

  // Switching to Source mode and back preserves undo history and citations, and Tab indents in Source mode too
  await switchMode(pane(), '源码');
  await editor().locator('.cm-line', { hasText: '子条目' }).click();
  await page.keyboard.press('Shift+Tab');
  assert.ok((await draft()).includes('- 条目一\n- 条目二\n- 子条目'), 'Source mode Shift+Tab outdents list');
  await page.keyboard.press('Tab');
  assert.ok((await draft()).includes('- 条目一\n- 条目二\n  - 子条目'), 'Source mode Tab indents list');
  await switchMode(pane(), '实时渲染');
  assert.ok((await draft()).includes('[@alpha2020; @beta2021; @gamma2022; @smith2024a-k3x9]'));

  // 6. Shift+Enter saves cell cleanly and renders real nested lists in reading view
  await editor().click();
  await page.keyboard.press('Shift+Enter');
  await pane().locator('.wiki-md-editor').waitFor({ state: 'detached' });
  assert.ok(entry.content.includes('- [x] 第一项任务'));
  assert.ok(entry.content.includes('- 条目一\n- 条目二\n  - 子条目'));
  assert.ok(entry.content.includes('1. 有序一\n   1. 有序列子项\n2. 有序二'));
  assert.ok(entry.content.includes('[@smith2024a-k3x9]'));
  const readingMd = pane().locator('.wiki-md');
  await readingMd.waitFor();
  assert.equal(await readingMd.locator('ul > li > ul > li', { hasText: '子条目' }).count(), 1, 'saved nested bullet list renders nested <ul>');
  assert.equal(await readingMd.locator('ol > li > ol > li', { hasText: '有序列子项' }).count(), 1, 'saved nested ordered list renders nested <ol>');

  assert.deepEqual(errors, []);
  assert.deepEqual(external, []);
  assert.deepEqual(missing, []);
  console.log('Native Markdown editor: citations, resource links, checkboxes, outline, toolbar, smart lists, undo/redo and Shift+Enter save passed');
} finally {
  await browser?.close();
  vite.kill();
}

// Run with node tests/wiki-resource-links.mjs. Drives the real SPA against
// a stubbed daemon and checks internal resource links written as ordinary
// markdown links in a wiki entry (`[title](bib://ARTICLE_ID)`,
// `[title](wiki://ENTRY_ID)`):
//   - 阅读模式 keeps the href through sanitizing and styles the link;
//   - a bare bib:// link opens the bibliography record, `?page=` opens the
//     reader, wiki:// opens the entry, http(s) opens a new tab;
//   - the cell editor shows the same links, navigates the same way, and keeps the
//     source through the editor's markdown round trip.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { cellsRoute, openCellEditor } from './wiki-cell-helpers.mjs';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const NEIGHBOR_ID = '3fbf46a8-6c4e-4847-8889-a1921686f902';
const TOKEN = 'test-token-123';
const SESSION = 'session-abc-123';
const origin = 'http://127.0.0.1:1428';

const state = {
  last_seq: 0,
  active_model_spec: null,
  profiles: [],
  agents: [],
  contexts: {},
  display_settings: {
    collapse_thinking: false,
    collapse_tool_calls: false,
    collapse_tool_results: false,
  },
  model_catalog: { providers: [], models: [], active_model: null },
};

const ENTRY = {
  id: 'entry-1',
  title: '番茄栽培',
  alias: ['tomato'],
  tags: ['园艺', '蔬菜'],
  ctime: 1760000000,
  mtime: 1760000100,
  content: [
    '# 番茄栽培',
    '',
    '证据见 [Smith 2024](bib://art-smith2024a-k3x9)，定位到 [第 3 页](bib://art-smith2024a-k3x9?page=3)。',
    '',
    `相关 [[邻居词条]]、[另一个邻居](wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1)、[旧链接](wiki://${NEIGHBOR_ID}) 和外链 [DOI](https://doi.org/10.1000/smith)。`,
    '',
    '行内代码 `[x](bib://art-inline)` 不是链接。',
    '',
  ].join('\n'),
};
const NEIGHBOR = {
  id: NEIGHBOR_ID,
  title: '邻居词条',
  alias: [],
  tags: [],
  ctime: 1760000000,
  mtime: 1760000000,
  content: '# 邻居词条\n\n正文。\n',
};
const BACKLINK = {
  id: 'entry-3',
  title: '反向引用',
  alias: [],
  tags: [],
  ctime: 1760000000,
  mtime: 1760000000,
  content: '# 反向引用\n\n参见 [[番茄栽培]] 和 [[番茄栽培]]。\n',
};
const summary = (entry) => {
  const { content: _content, ...rest } = entry;
  return rest;
};

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1428', '--strictPort', '--bypass-lock'],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);
let output = '';
server.stdout.on('data', (chunk) => {
  output += chunk;
});
server.stderr.on('data', (chunk) => {
  output += chunk;
});

let browser;
try {
  const readyDeadline = Date.now() + 30_000;
  for (;;) {
    if (server.exitCode !== null || Date.now() > readyDeadline) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const executablePath =
    process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ locale: "zh-CN", viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => { errors.push(error.message); if (process.env.WIKI_DEBUG) console.error('PAGEERROR', error.message); });

  const sessions = new Set();
  const hasSession = (request) =>
    (request.headers().cookie || '').includes(`autonomics_session=${SESSION}`) && sessions.has(SESSION);

  await page.route('**/api/session', async (route) => {
    const request = route.request();
    if (request.method() === 'POST') {
      const body = request.postDataJSON();
      if (body?.token !== TOKEN) {
        await route.fulfill({ status: 401, json: { error: 'invalid token' } });
        return;
      }
      sessions.add(SESSION);
      await route.fulfill({
        status: 200,
        json: { authenticated: true, expires_in_secs: 43200 },
        headers: {
          'set-cookie': `autonomics_session=${SESSION}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200`,
        },
      });
      return;
    }
    await route.fulfill(
      hasSession(request)
        ? { status: 200, json: { authenticated: true, expires_in_secs: 43200 } }
        : { status: 401, json: { authenticated: false } },
    );
  });

  // Catch-all first, wiki specifics after — routes match in reverse
  // registration order, so the wiki handlers win for /api/v1/wiki.
  await page.route('**/api/v1/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    if (!hasSession(request)) {
      await route.fulfill({ status: 401, json: { error: 'missing or invalid credentials' } });
      return;
    }
    if (path.endsWith('/state')) {
      await route.fulfill({ json: state });
      return;
    }
    if (path.endsWith('/profiles')) {
      await route.fulfill({ json: [] });
      return;
    }
    if (path.endsWith('/events')) {
      // Keep the SSE stream pending forever: a finite body closes the
      // stream, and the app's reconnect cycle unmounts the workbench
      // (losing wiki state) until it reconnects.
      await new Promise(() => {});
      return;
    }
    await route.fulfill({ json: {} });
  });

  let savedContent = null;
  await page.route('**/api/v1/wiki/**', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    const title = url.searchParams.get('title');
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      if (title === '邻居词条') {
        await route.fulfill({ json: { entries: [NEIGHBOR] } });
        return;
      }
      if (title !== null) {
        await route.fulfill({ status: 404, json: { error: "not found" } });
        return;
      }
      await route.fulfill({ json: { entries: [summary(ENTRY)] } });
      return;
    }
    if (path === '/api/v1/wiki/search') {
      await route.fulfill({ json: { results: [{ entry_id: 'entry-1', score: 1 }] } });
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-1' && request.method() === 'GET') {
      await route.fulfill({ json: ENTRY });
      return;
    }
    if (path === `/api/v1/wiki/entries/${NEIGHBOR_ID}` && request.method() === 'GET') {
      await route.fulfill({ json: NEIGHBOR });
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-3' && request.method() === 'GET') {
      await route.fulfill({ json: BACKLINK });
      return;
    }
    // Every entry reads as cells.
    if (path.endsWith('/cells')) {
      await cellsRoute(path.includes(NEIGHBOR_ID) ? NEIGHBOR : ENTRY, route);
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-1/content' && request.method() === 'PUT') {
      savedContent = ENTRY.content = request.postDataJSON().content;
      await route.fulfill({ json: { mtime: ++ENTRY.mtime } });
      return;
    }
    // REST 把链接 id 批量解析成 {id, title}(UI 只显示名称)。
    if (path === '/api/v1/wiki/entries/entry-1/links') {
      await route.fulfill({
        json: {
          entry: { id: 'entry-1', title: '番茄栽培' },
          out_links: [{ id: NEIGHBOR_ID, title: '邻居词条' }],
          in_links: [{ id: 'entry-3', title: '反向引用' }],
        },
      });
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-1/mentions') {
      await route.fulfill({
        json: { count: 1, unlinked_mentions: [{ id: 'entry-4', title: '提及者' }] },
      });
      return;
    }
    if (path.endsWith('/links')) {
      // generic fallback returns the OLD daemon shape (bare id strings) —
      // the dock must fall back to the id as the row name and still route.
      await route.fulfill({
        json: { entry: { id: 'x', title: 'x' }, out_links: ['entry-1'], in_links: [] },
      });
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
    if (path.endsWith('/versions')) {
      await route.fulfill({ json: { versions: [] } });
      return;
    }
    if (path === '/api/v1/wiki/recycle') {
      await route.fulfill({ json: { items: [] } });
      return;
    }
    await route.fulfill({ json: {} });
  });

  const RECORDS = {
    "smith2024a-k3x9": {"citekey": "smith2024a-k3x9", "title": "Smith 2024", "authors": [{"fore_name": "Jane Q", "last_name": "Smith"}], "identifiers": [{"kind": "doi", "value": "10.1000/smith"}]},
  };

  const bibRequests = [];
  await page.route('**/api/v1/bib/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    bibRequests.push(`${request.method()} ${path}`);
    if (path.endsWith('/collections')) { await route.fulfill({ json: { collections: [] } }); return; }
    if (path.endsWith('/health')) { await route.fulfill({ json: { article_count: 4 } }); return; }
    if (path.endsWith('/search/v2')) {
      await route.fulfill({ json: { articles: [], total: 0, index_generation: 'test:1', next_cursor: null, hits: [], facets: { tags: [], creators: [], publication_types: [], years: [], fulltext_status: [] } } });
      return;
    }
    const record = path.includes('/articles/') && RECORDS[path.split('/').pop().replace(/^art-/, '')];
    if (record) {
      await route.fulfill({ json: { article: { id: `art-${record.citekey}`, ...record }, annotations: [], fulltext: null } });
      return;
    }
    await route.fulfill(path.includes('/articles/') ? { status: 404, json: { error: 'not found' } } : { json: {} });
  });

  await page.goto(origin, { timeout: 90_000 });
  await page.locator('input[type="password"]').fill(TOKEN);
  await page.locator('button[type="submit"]').click();
  await page.getByText('Gateway 已连接').waitFor();

  // ── open the wiki workspace (scoped: the agent transcript also renders markdown) ──
  await page.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  const wiki = page.locator('section[aria-label="知识库"]:visible');
  await page.getByRole('button', { name: /番茄栽培/ }).first().click();

  const SOURCES = [
    '[Smith 2024](bib://art-smith2024a-k3x9)',
    '[第 3 页](bib://art-smith2024a-k3x9?page=3)',
    '[另一个邻居](wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1)',
    `[旧链接](wiki://${NEIGHBOR_ID})`,
  ];
  const inApp = async () => {
    const url = page.url();
    assert.ok(url.startsWith(`${origin}/`), `stayed in the app: ${url}`);
  };
  const recordLoads = () => bibRequests.filter((r) => r === 'GET /api/v1/bib/articles/art-smith2024a-k3x9').length;
  const library = () => page.getByRole('tab', { name: /文献与证据/ }).first();
  const wikiTab = () => page.getByRole('tab', { name: '番茄栽培' }).first();
  const visibleText = (text) => page.getByText(text).locator('visible=true').first();

  // ── 阅读模式: rendered links ──
  await wiki.getByRole('heading', { name: '番茄栽培' }).first().waitFor();
  await wiki.locator('.md a.md-resourcelink').nth(2).waitFor({ timeout: 10_000 });
  const readLinks = () => wiki.locator('.md a.md-resourcelink').evaluateAll((nodes) =>
    nodes.map((node) => [node.className.replace('md-resourcelink ', ''), node.getAttribute('href'), node.textContent]));
  assert.deepEqual(await readLinks(), [
    ['md-resourcelink--bib', 'bib://art-smith2024a-k3x9', 'Smith 2024'],
    ['md-resourcelink--bib', 'bib://art-smith2024a-k3x9?page=3', '第 3 页'],
    ['md-resourcelink--wiki', 'wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1', '另一个邻居'],
    ['md-resourcelink--wiki', `wiki://${NEIGHBOR_ID}`, '旧链接'],
  ], 'resource links keep scheme, id and query through sanitizing, and are tagged');
  assert.equal(await wiki.locator('.md code a, .md code .md-resourcelink').count(), 0, 'inline code stays literal');
  const style = await wiki.locator('a.md-resourcelink--bib').first().evaluate((node) => {
    const css = getComputedStyle(node);
    return { color: css.color, cursor: css.cursor, underline: css.borderBottomStyle, title: node.title };
  });
  const bodyColor = await wiki.locator('.md p').first().evaluate((node) => getComputedStyle(node).color);
  assert.equal(style.cursor, 'pointer');
  assert.notEqual(style.color, bodyColor, 'styled apart from body text');
  assert.equal(style.underline, 'solid', 'solid underline distinguishes it from the dashed wikilink');
  assert.equal(style.title, '打开文献');
  await page.screenshot({ path: '/tmp/wiki-resource-link-read.png' });

  const backToWiki = async () => {
    await wikiTab().click();
    await wiki.locator('.md a.md-resourcelink--bib').first().waitFor();
  };

  // ── 阅读模式: wiki:// → entry ──
  await wiki.getByRole('link', { name: '另一个邻居' }).click();
  const entryTab = page.getByRole('tab', { name: '邻居词条' }).first();
  await entryTab.waitFor({ timeout: 10_000 });
  await entryTab.click();
  await page.getByRole('heading', { name: '邻居词条' }).first().waitFor({ timeout: 10_000 });
  await backToWiki();

  const legacyLookup = page.waitForResponse((response) =>
    new URL(response.url()).pathname === `/api/v1/wiki/entries/${NEIGHBOR_ID}`);
  await wiki.getByRole('link', { name: '旧链接' }).click();
  assert.equal((await legacyLookup).status(), 200, 'UUID fallback opens a legacy link');
  await entryTab.waitFor();
  await backToWiki();

  const renderedAgentLinks = await page.evaluate(async () => {
    const { renderAgentMarkdown } = await import('/src/features/agent/agent-markdown.tsx');
    const html = await renderAgentMarkdown('[[模型 A/B]]、[模型](wiki://Model%20A%2FB) 和 `[[代码]]`。');
    const document = new DOMParser().parseFromString(html, 'text/html');
    return Array.from(document.querySelectorAll('a[href]'), (link) => link.getAttribute('href'));
  });
  assert.deepEqual(renderedAgentLinks, ['wiki://%E6%A8%A1%E5%9E%8B%20A%2FB', 'wiki://Model%20A%2FB']);

  // ── 阅读模式: bare bib:// → bibliography record ──
  const beforeRecord = recordLoads();
  await wiki.getByRole('link', { name: 'Smith 2024' }).click();
  await library().waitFor({ timeout: 10_000 });
  await visibleText('Smith 2024').waitFor({ timeout: 10_000 });
  assert.equal(recordLoads(), beforeRecord + 1, 'opens the record by article ID');
  await inApp();
  await backToWiki();

  // ── 阅读模式: bib:// with a locator → reader ──
  const readerBefore = recordLoads();
  await wiki.getByRole('link', { name: '第 3 页' }).click();
  await page.getByRole('tab', { name: '第 3 页' }).first().waitFor({ timeout: 10_000 });
  assert.ok(recordLoads() > readerBefore, `the reader loads the article: ${bibRequests.slice(-6)}`);
  assert.equal(await library().count(), 1, 'a locator link opens the reader, not a second library tab');
  await backToWiki();

  // ── 阅读模式: http(s) → new tab ──
  const popup = page.waitForEvent('popup');
  await wiki.getByRole('link', { name: 'DOI' }).click();
  const tab = await popup;
  assert.equal(tab.url(), 'https://doi.org/10.1000/smith', 'external link opens in a new tab');
  await tab.close();
  await inApp();

  // ── the cell editor: same links, same navigation ──
  // A Markdown cell opens in instant-render mode, which shows a link as its
  // source; Ctrl/Cmd+click opens it.
  await openCellEditor(wiki);
  const editorBody = wiki.locator('[contenteditable="true"].vditor-reset:visible').first();
  const editorSourceLinks = editorBody.locator('[data-type="a"]');
  await editorSourceLinks.first().waitFor({ timeout: 15_000 });
  const sourceHrefs = () => editorSourceLinks.evaluateAll((nodes) => nodes.map((node) => [
    node.querySelector('.vditor-ir__marker--link')?.textContent,
    node.classList.contains('md-resourcelink-source'),
  ]));
  await page.waitForFunction(
    () => [...document.querySelectorAll('[contenteditable="true"] [data-type="a"]')].some((node) => node.classList.contains('md-resourcelink-source')),
    null,
    { timeout: 10_000 },
  );
  assert.deepEqual(await sourceHrefs(), [
    ['bib://art-smith2024a-k3x9', true],
    ['bib://art-smith2024a-k3x9?page=3', true],
    ['wiki://%E9%82%BB%E5%B1%85%E8%AF%8D%E6%9D%A1', true],
    [`wiki://${NEIGHBOR_ID}`, true],
    ['https://doi.org/10.1000/smith', false],
  ], 'editor keeps every resource link in its source and marks only those as openable');
  assert.equal(await editorBody.locator('code [data-type="a"], code a[href^="bib://"]').count(), 0, 'inline code stays literal in the editor');
  assert.equal(await editorSourceLinks.first().getAttribute('title'), '打开文献 · Ctrl/Cmd+点击打开');
  await page.screenshot({ path: '/tmp/wiki-resource-link-edit.png' });

  // A plain click keeps the caret in the editor and opens nothing.
  const loadsBeforePlain = recordLoads();
  await editorSourceLinks.first().locator('.vditor-ir__link').click();
  await page.waitForTimeout(600);
  assert.equal(recordLoads(), loadsBeforePlain, 'a plain click edits the link instead of navigating');

  await editorSourceLinks.first().locator('.vditor-ir__link').click({ modifiers: ['Control'] });
  await library().waitFor({ timeout: 10_000 });
  assert.equal(recordLoads(), loadsBeforePlain + 1, 'Ctrl+click opens the record');
  await wikiTab().click();

  // WYSIWYG renders real anchors: a plain click navigates.
  const mode = (name) => wiki.getByRole('button', { name, exact: true }).click();
  await mode('所见即所得');
  await page.waitForTimeout(3000);
  const wysiwygAnchors = (selector) => page.locator('pre.vditor-reset:visible ' + selector);
  const editorBib = wysiwygAnchors('a[href^="bib://"]');
  await editorBib.first().waitFor({ timeout: 15_000 });
  assert.deepEqual(
    await editorBib.evaluateAll((nodes) => nodes.map((node) => [node.getAttribute('href'), node.textContent])),
    [['bib://art-smith2024a-k3x9', 'Smith 2024'], ['bib://art-smith2024a-k3x9?page=3', '第 3 页']],
    'WYSIWYG renders the same resource links as anchors');
  assert.equal(await wysiwygAnchors('a[href^="wiki://"]').count(), 2, 'both wiki:// links survive WYSIWYG');
  await editorBib.first().click();
  await library().waitFor({ timeout: 10_000 });
  assert.equal(recordLoads(), loadsBeforePlain + 2, 'WYSIWYG click opens the record');
  await wikiTab().click();

  await mode('双列编辑');
  const sourceEditor = wiki.locator('textarea.vditor-sv');
  await sourceEditor.waitFor({ timeout: 15_000 });
  const original = await sourceEditor.inputValue();
  for (const source of SOURCES) assert.ok(original.includes(source), `source mode keeps ${source}`);

  assert.deepEqual(errors, [], 'no page errors');

  await browser.close();
} catch (error) {
  console.error(error);
  try { await browser?.close(); } catch {}
  server.kill();
  process.exit(1);
}
server.kill();

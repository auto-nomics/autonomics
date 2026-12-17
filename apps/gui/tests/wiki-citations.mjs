// Run with node tests/wiki-citations.mjs. Drives the real SPA against a
// stubbed daemon and checks wiki citations (`[@citekey]`, `[@k1; @k2]`):
//   - 阅读模式 renders Nature-style reference marks: superscript numbers
//     by first appearance, `,` / `–` inside a group, code untouched;
//   - hovering / focusing a mark opens a hover card with the bib record
//     (resolved by citekey; a missing record says so);
//   - clicking a mark (or the card's action) opens the bibliography
//     library on that record;
//   - the cell editor shows the same marks, keeps the source through the
//     editor's markdown round trip, and navigates the same way;
//   - typing `[@` in the cell editor searches the library and completes a
//     citekey (Enter / Tab / click), also as a further key in a group.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { cellDraft, cellsRoute, mdCell, openCellEditor } from './wiki-cell-helpers.mjs';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { switchMode } from './wiki-cell-helpers.mjs';

const TOKEN = 'test-token-123';
const SESSION = 'session-abc-123';
const origin = 'http://127.0.0.1:1428';

const state = {
  last_seq: 0,
  active_model_spec: null,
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
    '结论见 [@smith2024a-k3x9],另有 [@smith2024a-k3x9; @jones2021.ab] 复核。',
    '',
    '综述 [@alpha2020; @beta2021; @gamma2022; @smith2024a-k3x9]，其中 [@beta2021]。',
    '',
    '```text',
    '[@incode]',
    '```',
    '',
    '行内 `[@inline]` 与普通 [a@b] [@ bad] [@] 不是引用。',
    '',
  ].join('\n'),
};
const NEIGHBOR = {
  id: 'entry-2',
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
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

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
    // The shell reads account usage on startup and crashes without a reply.
    if (path.endsWith('/acp/usage')) {
      await route.fulfill({ json: { preferences: { status_bar_mode: 'compact', pinned_providers: [], enabled_providers: {} }, providers: {} } });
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
        await route.fulfill({ json: { entries: [] } });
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
    if (path === '/api/v1/wiki/entries/entry-2' && request.method() === 'GET') {
      await route.fulfill({ json: NEIGHBOR });
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-3' && request.method() === 'GET') {
      await route.fulfill({ json: BACKLINK });
      return;
    }
    // The entry is written through its cells; the body becomes their projection.
    if (path === '/api/v1/wiki/entries/entry-1/cells') {
      const writing = request.method() === 'PUT';
      await cellsRoute(ENTRY, route);
      if (writing) savedContent = ENTRY.content;
      return;
    }
    // REST 把链接 id 批量解析成 {id, title}(UI 只显示名称)。
    if (path === '/api/v1/wiki/entries/entry-1/links') {
      await route.fulfill({
        json: {
          entry: { id: 'entry-1', title: '番茄栽培' },
          out_links: [{ id: 'entry-2', title: '邻居词条' }],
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

  // Record lookup accepts citekeys and IDs. The workbench selects by ID.
  // `gamma2022` is missing (404).
  const RECORDS = {
    "smith2024a-k3x9": {"citekey": "smith2024a-k3x9", "title": "Smith 2024", "authors": [{"fore_name": "Jane Q", "last_name": "Smith"}], "identifiers": [{"kind": "doi", "value": "10.1000/smith"}]},
    "jones2021.ab": {"citekey": "jones2021.ab", "title": "Jones 2021", "authors": [{"fore_name": "T", "last_name": "Jones"}, {"fore_name": "A", "last_name": "Lee"}], "identifiers": [{"kind": "doi", "value": "10.1000/jones"}]},
    "alpha2020": {"citekey": "alpha2020", "title": "Alpha 2020", "authors": [], "identifiers": []},
    "beta2021": {"citekey": "beta2021", "title": "Beta 2021", "authors": [], "identifiers": []},
  };
  const bibRequests = [];
  // `[@` completion searches the library metadata. The local index matches
  // whole tokens, so `dee` finds nothing and the newest records are filtered
  // instead.
  const LIBRARY = [
    ...Object.values(RECORDS).map(record => ({ id: `art-${record.citekey}`, ...record, keywords: [] })),
    { id: 'art-xu', citekey: 'xu2024deep', title: 'Deep learning of regulatory sequences', authors: [{ fore_name: 'H', last_name: 'Xu' }], year: 2024, keywords: [] },
    { id: 'art-zhang', citekey: 'zhang2019', title: 'A single-cell atlas', authors: [{ fore_name: 'Q', last_name: 'Zhang' }, { fore_name: 'R', last_name: 'Wang' }], year: 2019, keywords: [] },
    { id: 'art-nokey', title: 'Deep clue without a citekey', authors: [], keywords: [] },
  ];
  const searchBodies = [];
  const citationSearchPage = (body) => {
    searchBodies.push(body);
    const tokens = (body.expression?.op === 'and' ? body.expression.clauses : body.expression ? [body.expression] : []).map(clause => clause.value);
    const words = item => `${item.title} ${item.citekey ?? ''}`.toLowerCase().split(/\W+/);
    const whole = item => tokens.every(token => words(item).some(word => word.startsWith(token.toLowerCase())));
    // A word still being typed (`dee`) finds nothing, as in the real index.
    const hits = tokens.some(token => !LIBRARY.some(item => words(item).includes(token.toLowerCase())))
      ? []
      : tokens.length ? LIBRARY.filter(whole) : LIBRARY;
    const articles = hits.map(({ id, citekey, title, authors, year, identifiers }) => ({ id, citekey, title, authors, year, identifiers: identifiers ?? [], journal: null, keywords: [] }));
    return { articles, total: hits.length, index_generation: 'test:1', next_cursor: null, hits: hits.map(item => ({ article_id: item.id, title: item.title, score: 1, snippet: '', highlight_ranges: [] })) };
  };
  await page.route('**/api/v1/bib/**', async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    bibRequests.push(`${request.method()} ${path}`);
    if (path.endsWith('/collections')) { await route.fulfill({ json: { collections: [] } }); return; }
    if (path.endsWith('/health')) { await route.fulfill({ json: { article_count: 4 } }); return; }
    if (path.endsWith('/search/v2')) {
      await route.fulfill({ json: citationSearchPage(request.postDataJSON()) });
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
  const wiki = page.getByRole('region', { name: '知识库', exact: true });
  await page.getByRole('button', { name: /番茄栽培/ }).first().click();

  const GROUPS = ['1', '1,2', '3–5,1', '4'];
  const SOURCES = ['[@smith2024a-k3x9]', '[@smith2024a-k3x9; @jones2021.ab]', '[@alpha2020; @beta2021; @gamma2022; @smith2024a-k3x9]', '[@beta2021]'];
  const MARKS = [
    ['smith2024a-k3x9', '1'], ['smith2024a-k3x9', '1'], ['jones2021.ab', '2'],
    ['alpha2020 beta2021 gamma2022', '3–5'], ['smith2024a-k3x9', '1'], ['beta2021', '4'],
  ];
  const readMarks = (scope) => scope.locator('.md-citation').evaluateAll((nodes) =>
    nodes.map((node) => [node.dataset.citekeys ?? node.dataset.citekey, node.textContent]));
  const card = () => page.getByRole('dialog', { name: '文献记录' });
  const recordLoads = (key) => bibRequests.filter((r) => r === `GET /api/v1/bib/articles/${key}`).length;
  // The opened record is named by its ID in the detail pane. Wait on the
  // rendered text: Playwright's visibility check does not settle on the
  // workbench's virtual list.
  const recordShown = (id) => page.waitForFunction(text => document.body.innerText.includes(text), id);
  const backToWiki = async () => {
    await page.mouse.move(0, 0);
    await page.getByRole('tab', { name: '番茄栽培' }).click();
  };

  // ── 阅读模式: reference marks ──
  await wiki.getByRole('heading', { name: '番茄栽培' }).first().waitFor();
  await wiki.locator('sup.md-citation-group').nth(2).waitFor({ timeout: 10_000 });
  assert.deepEqual(await wiki.locator('sup.md-citation-group').allTextContents(), GROUPS, 'superscript group labels: number by first appearance, `,` and `–` glue');
  assert.deepEqual(await readMarks(wiki), MARKS, 'single marks and ranges carry their citekeys and labels');
  assert.deepEqual(
    await wiki.locator('a.md-citation').evaluateAll((nodes) => nodes.map((node) => node.dataset.citeNumber)),
    ['1', '1', '2', '3', '1', '4'], 'each mark carries its first record number');
  assert.equal(await wiki.locator('code .md-citation, code .md-citation-group').count(), 0, 'code stays literal');

  const markStyle = await wiki.locator('a.md-citation[data-citekey="jones2021.ab"]').evaluate((node) => {
    const css = getComputedStyle(node);
    return { color: css.color, cursor: css.cursor, fontSize: parseFloat(css.fontSize), width: node.getBoundingClientRect().width, tag: node.tagName };
  });
  const bodyStyle = await wiki.locator('.md p').first().evaluate((node) => ({ color: getComputedStyle(node).color, fontSize: parseFloat(getComputedStyle(node).fontSize) }));
  assert.equal(markStyle.tag, 'A', 'each reference is a link element');
  assert.notEqual(markStyle.color, bodyStyle.color, 'styled apart from body text');
  assert.equal(markStyle.cursor, 'pointer');
  assert.ok(markStyle.fontSize < bodyStyle.fontSize, 'superscript: smaller than body text');
  assert.ok(markStyle.width > 0, 'visible');

  await page.screenshot({ path: '/tmp/wiki-citation-read.png' });

  // ── 阅读模式: hover card ──
  // On the canvas a card's content takes pointers only once the card is
  // focused; the first click is consumed by that.
  await mdCell(wiki).click({ position: { x: 8, y: 8 } });
  await wiki.locator('a.md-citation[data-citekey="smith2024a-k3x9"]').first().hover();
  await card().waitFor({ timeout: 10_000 });
  await card().getByText('Smith 2024').waitFor();
  await card().getByText('Smith JQ').waitFor({ timeout: 5_000 });
  const cardText = await card().innerText();
  assert.ok(cardText.includes('DOI 10.1000/smith'), `card lists identifiers: ${cardText}`);
  assert.ok(cardText.includes('@smith2024a-k3x9'), `card shows the citekey: ${cardText}`);
  await card().getByRole('button', { name: /打开文献记录.*Smith 2024/ }).waitFor();
  await page.screenshot({ path: '/tmp/wiki-citation-hover.png' });
  await page.mouse.move(0, 0);
  await card().waitFor({ state: 'hidden', timeout: 10_000 });

  // A collapsed range previews every reference, including its middle one.
  const range = wiki.locator('[data-citekeys]').first();
  const before = recordLoads('gamma2022');
  await range.hover();
  await card().getByText(/文献库中没有/).waitFor({ timeout: 10_000 });
  assert.equal(recordLoads('gamma2022'), before + 1, 'resolved through the bib record endpoint');
  const middle = card().getByRole('button', { name: /打开文献记录 4.*Beta 2021/ });
  await middle.hover();
  await page.waitForTimeout(250);
  await middle.click();
  await page.getByRole('tab', { name: /文献与证据/ }).first().waitFor({ timeout: 10_000 });
  await recordShown('art-beta2021');
  assert.equal(recordLoads('art-beta2021'), 1, 'card opens the middle reference by its record ID');
  await backToWiki();

  await range.focus();
  await page.keyboard.press('Enter');
  await card().waitFor({ timeout: 10_000 });
  await card().getByRole('button', { name: /打开文献记录 3.*Alpha 2020/ }).waitFor();
  await page.keyboard.press('Tab');
  assert.match(await page.evaluate(() => document.activeElement.getAttribute('aria-label')), /Alpha 2020/);
  await page.keyboard.press('Escape');
  await card().waitFor({ state: 'hidden', timeout: 10_000 });

  // ── 阅读模式: navigation ──
  await wiki.locator('a.md-citation[data-citekey="jones2021.ab"]').click();
  await page.getByRole('tab', { name: /文献与证据/ }).first().waitFor({ timeout: 10_000 });
  await recordShown('art-jones2021.ab');
  assert.equal(recordLoads('art-jones2021.ab'), 1, 'mark opens the corresponding record ID');
  await card().waitFor({ state: 'hidden' });
  await backToWiki();

  // Keyboard: a focused mark opens its record on Enter.
  await wiki.locator('a.md-citation[data-citekey="jones2021.ab"]').focus();
  await card().waitFor({ timeout: 10_000 });
  await page.keyboard.press('Enter');
  await page.getByRole('tab', { name: /文献与证据/ }).first().waitFor({ timeout: 10_000 });
  await recordShown('art-jones2021.ab');
  await backToWiki();

  // ── the cell editor: same marks, source preserved, same navigation ──
  await openCellEditor(wiki);
  const editorBody = wiki.locator('.wiki-md-editor .cm-content').first();
  const editorGroups = editorBody.locator('sup.md-citation-group[data-wiki-link-source]');
  await editorGroups.nth(2).waitFor({ timeout: 15_000 });
  assert.deepEqual(await editorGroups.allTextContents(), GROUPS, 'editor shows the same reference marks');
  assert.deepEqual(
    await editorGroups.evaluateAll((nodes) => nodes.map((node) => node.dataset.wikiLinkSource)),
    SOURCES, 'each group keeps its original source for Lute');
  assert.deepEqual(await readMarks(editorBody), MARKS, 'editor marks are keyed and labelled like the reader');
  assert.equal(await editorBody.locator('code .md-citation, code .md-citation-group').count(), 0, 'code stays literal in the editor');
  await page.screenshot({ path: '/tmp/wiki-citation-edit.png' });

  const mode = (name) => switchMode(wiki, name);
  // The Markdown behind the marks keeps every citekey.
  const source = await cellDraft(page, 'entry-1');
  for (const citation of SOURCES) assert.ok(source.includes(citation), `the Markdown keeps ${citation}`);
  await editorGroups.nth(3).waitFor();

  // Typing and converting back to Markdown keeps every original citekey.
  await editorBody.click();
  await editorBody.press('Control+End');
  await page.keyboard.type(' 引文校对。');
  const draft = await page.waitForFunction(async owner => {
    const content = (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(owner);
    return content?.includes('引文校对。') && content;
  }, 'entry-1').then(handle => handle.jsonValue());
  for (const source of SOURCES) assert.ok(draft.includes(source), `citation source survives editing: ${JSON.stringify(draft)}`);

  // ── the cell editor: typing `[@` searches the library and completes a key ──
  const citationHint = wiki.getByRole('listbox', { name: '文献建议' });
  const citationOptions = () => citationHint.getByRole('option').allTextContents();
  const drafts = () => cellDraft(page, 'entry-1');
  const typeIn = async (text) => {
    await editorBody.focus();
    await page.keyboard.type(text, { delay: 20 });
  };
  searchBodies.length = 0;
  // The pointer left over from the last click would sit on a popup row and
  // select it by hover as the list changes.
  await page.mouse.move(0, 0);
  await typeIn(' [@');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length > 0);
  assert.deepEqual(
    (await citationOptions()).map(text => text.match(/@(\S+)$/)[1]),
    ['smith2024a-k3x9', 'jones2021.ab', 'alpha2020', 'beta2021', 'xu2024deep', 'zhang2019'],
    'empty query lists the newest records, dropping the one without a citekey');
  assert.ok(searchBodies.every(body => !body.default_fields.includes('attachment_content') && body.mode === 'lexical'), 'metadata-only lexical lookup');
  await page.screenshot({ path: '/tmp/wiki-citation-suggest.png' });

  await typeIn('dee');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length === 1);
  assert.deepEqual(await citationOptions(), ['Deep learning of regulatory sequencesXu H · 2024@xu2024deep'], 'a word still being typed matches by prefix; the record without a citekey is dropped');
  await page.keyboard.press('Enter');
  await citationHint.waitFor({ state: 'hidden' });
  assert.ok((await drafts()).endsWith(' [@xu2024deep]'), `Enter inserts a closed citation: ${JSON.stringify(await drafts())}`);

  // Arrow keys move the choice; Tab completes too.
  await typeIn(' [@zhang2019; @');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length > 0);
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Tab');
  await citationHint.waitFor({ state: 'hidden' });
  assert.ok((await drafts()).endsWith(' [@zhang2019; @jones2021.ab]'), `a second key joins the open group, closed: ${JSON.stringify(await drafts())}`);

  // The key itself can be typed.
  await typeIn(' [@zhan');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length === 1);
  await citationHint.getByRole('option').first().click();
  await citationHint.waitFor({ state: 'hidden' });
  assert.ok((await drafts()).endsWith(' [@zhang2019]'), 'clicking a suggestion inserts it');

  // An unmatched key closes the popup once the lookup comes back empty.
  await typeIn(' [@qqqq]');
  await citationHint.waitFor({ state: 'hidden', timeout: 10_000 });
  // `[@ bad]` is not a citation: no popup once the space is typed.
  await typeIn(' [@ bad]');
  await citationHint.waitFor({ state: 'hidden', timeout: 10_000 });
  for (let i = 0; i < ' [@qqqq] [@ bad]'.length; i++) await page.keyboard.press('Backspace');

  // Same in source mode.
  await mode('源码');
  await typeIn(' [@xu');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length > 0);
  await page.keyboard.press('Enter');
  await citationHint.waitFor({ state: 'hidden' });
  assert.ok((await drafts()).endsWith(' [@xu2024deep]'), 'source mode completes too');

  // In source mode the caret can sit before a group's `]` (in live render a
  // finished group is one atomic widget): `; @` then adds a key to it.
  await editorBody.focus();
  await page.keyboard.press('ArrowLeft');
  await typeIn('; @dee');
  await page.waitForFunction(() => document.querySelectorAll('[data-wiki-citation-hint] [role="option"]').length === 1);
  await page.keyboard.press('Enter');
  await citationHint.waitFor({ state: 'hidden' });
  assert.ok((await drafts()).endsWith('[@xu2024deep; @xu2024deep]'), `a third key extends a closed group: ${JSON.stringify(await drafts())}`);
  await mode('实时渲染');

  // Hover and click work on the editor marks too.
  await editorBody.locator('[data-citekeys]').hover();
  await card().getByText('Alpha 2020').waitFor({ timeout: 10_000 });
  await page.mouse.move(0, 0);
  await card().waitFor({ state: 'hidden', timeout: 10_000 });
  await editorBody.locator('[data-citekey="beta2021"]').click();
  await page.getByRole('tab', { name: /文献与证据/ }).first().waitFor({ timeout: 10_000 });
  await recordShown('art-beta2021');

  await backToWiki();

  const saveResponse = page.waitForResponse(response => response.url().endsWith('/entries/entry-1/cells') && response.request().method() === 'PUT');
  await wiki.locator('button[title="保存 (Shift+Enter)"]').click();
  await saveResponse;
  for (const source of SOURCES) assert.ok(savedContent.includes(source), `saved Markdown keeps ${source}`);
  assert.ok(savedContent.includes('引文校对。'));
  assert.deepEqual(errors, [], 'no page errors');

  await browser.close();
} catch (error) {
  console.error(error);
  try { await browser?.close(); } catch {}
  server.kill();
  process.exit(1);
}
server.kill();

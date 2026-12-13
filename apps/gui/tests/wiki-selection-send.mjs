// Run with node tests/wiki-selection-send.mjs. Drives the real SPA against
// a stubbed daemon and checks sending a selected passage of a wiki entry to
// the agent (阅读模式):
//   - selecting text shows a "发送到 Agent" action under the selection;
//   - it joins the context basket as a knowledge reference, with citation
//     marks and wikilinks restored to their source syntax;
//   - the same passage replaces itself instead of stacking duplicates;
//   - the reference is attached to the agent's next message;
//   - without an active agent context nothing is sent and the reader is told.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const TOKEN = 'test-token-123';
const SESSION = 'session-abc-123';
const origin = 'http://127.0.0.1:1434';

const state = {
  last_seq: 0,
  active_model_spec: null,
  profiles: [],
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 2, last_active: 3 } },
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
    '第一段结论见 [@smith2024a-k3x9]。',
    '',
    '- 要点甲',
    '- 要点乙 [[邻居词条]]',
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
const summary = (entry) => {
  const { content: _content, ...rest } = entry;
  return rest;
};

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1434', '--strictPort', '--bypass-lock'],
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
  const errors = [];
  const sends = [];
  const tasks = [];
  const artifacts = [];
  const metaPuts = [];
  // A task completed long before this window was opened: history, not news.
  // It is served with the task list and belongs to no entry this test opens.
  const HISTORY = [{ id: 'old-1', entry_id: 'entry-9', entry_mtime: 1, quote: '旧', instruction: '很久以前完成的任务',
    status: 'completed', claimant: null, result: null, completed_at: 1, step_id: null, cell_id: null }];
  // The entry's cells. Empty until the first save: until then the entry is
  // read as one Markdown cell holding its whole body.
  const doc = { mtime: ENTRY.mtime, cells: [] };
  const cellText = cell => {
    if (cell.kind === 'plan') return cell.body.steps.map(step => `- [ ] ${step.title}`).join('\n');
    if (cell.kind === 'image') return cell.body?.attachment_id ? `![${cell.body.filename}](wiki-attach://${cell.body.entry_id}/${cell.body.attachment_id})` : '';
    if (cell.kind === 'demo') return cell.body?.attachment_id ? ['```wiki-demo', `wiki-demo://${cell.body.entry_id}/${cell.body.attachment_id}`, `title ${cell.body.filename.replace(/\.tsx$/, '')}`, '```'].join('\n') : '';
    if (cell.kind === 'quiz') return cell.body?.question ?? cell.body?.mainQuestion ?? '';
    return String(cell.body ?? '');
  };
  const project = () => {
    ENTRY.content = doc.cells.filter(cell => !cell.stored).map(cell => cellText(cell).trim()).filter(Boolean).join('\n\n');
    ENTRY.mtime = doc.mtime;
  };
  const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNQaHjwHwAExAKAc00zmAAAAABJRU5ErkJggg==', 'base64');
  let attachmentSeq = 0;
  const context = await browser.newContext({ locale: "zh-CN", viewport: { width: 1440, height: 900 } });
  // Pre-open the agent as a view tab so it has a basket to receive into.
  await context.addInitScript(() => localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha'])));
  const page = await context.newPage();
  const watch = (target) => target.on('pageerror', (error) => errors.push(error.message));
  // React reports invalid HTML nesting through console.error, not as a page error.
  await context.addInitScript(() => {
    const report = console.error.bind(console);
    window.__nestedMarkup = [];
    console.error = (...args) => {
      if (args.some(arg => typeof arg === 'string' && /cannot be a descendant of|cannot contain a nested/.test(arg))) {
        window.__nestedMarkup.push(String(args[0]).slice(0, 200));
      }
      report(...args);
    };
  });
  watch(page);

  const sessions = new Set();
  const hasSession = (request) =>
    (request.headers().cookie || '').includes(`autonomics_session=${SESSION}`) && sessions.has(SESSION);

  await context.route('**/api/session', async (route) => {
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
  await context.route('**/api/v1/**', async (route) => {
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
    if (path.endsWith('/profiles') || path.endsWith('/acp/presets') || path.endsWith('/acp/harnesses') || path.endsWith('/acp/sessions')) {
      await route.fulfill({ json: [] });
      return;
    }
    if (path.endsWith('/messages') && request.method() === 'POST') {
      sends.push({ path, ...request.postDataJSON() });
      await route.fulfill({ json: {} });
      return;
    }
    if (path.endsWith('/history')) {
      await route.fulfill({ json: { messages: [{ id: 'm1', role: 'assistant', content: [{ type: 'text', text: 'Ready to research' }] }] } });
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

  await context.route('**/api/v1/wiki/**', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    const title = url.searchParams.get('title');
    if (path === '/api/v1/wiki/tasks') {
      if (request.method() === 'POST') {
        tasks.push({ id: 'task-1', status: 'pending', ...request.postDataJSON() });
        await route.fulfill({ json: { id: 'task-1' } });
      } else {
        await route.fulfill({ json: { tasks: url.searchParams.has('completed_only')
          ? [...tasks, ...HISTORY].filter(task => task.status === 'completed') : [...tasks, ...HISTORY] } });
      }
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}` && request.method() === 'PUT') {
      const body = request.postDataJSON();
      metaPuts.push(body);
      if (body.new_title) ENTRY.title = body.new_title;
      if (Array.isArray(body.alias)) ENTRY.alias = body.alias;
      if (Array.isArray(body.tags)) ENTRY.tags = body.tags;
      ENTRY.mtime += 1;
      await route.fulfill({ json: { entry: { ...ENTRY }, renamed_count: 0 } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/attachments` && request.method() === 'POST') {
      const filename = /filename="([^"]+)"/.exec(request.postDataBuffer().toString())?.[1] ?? 'upload.png';
      const attachment_id = `b2666ff7-a305-456e-8f4e-${String(++attachmentSeq).padStart(12, '0')}`;
      await route.fulfill({ json: { attachment_id, entry_id: ENTRY.id, filename, mime: 'image/png', size: png.length } });
      return;
    }
    if (path.endsWith('/raw')) {
      await route.fulfill({ contentType: 'image/png', body: png });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/cells`) {
      if (request.method() === 'PUT') {
        const body = request.postDataJSON();
        if (body.mtime !== doc.mtime) {
          await route.fulfill({ status: 409, json: { error: 'stale mtime' } });
          return;
        }
        doc.cells = body.cells.map((cell, index) => ({
          id: cell.id || `cell-${index}-${Math.random().toString(36).slice(2, 8)}`,
          position: index, kind: cell.kind, body: cell.body, stored: Boolean(cell.stored),
        }));
        doc.mtime += 1;
        project();
      }
      const cells = doc.cells.length ? doc.cells
        : [{ id: '', position: 0, kind: 'md', body: ENTRY.content }];
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime, cells } });
      return;
    }
    if (path === '/api/v1/wiki/artifacts' && request.method() === 'GET') {
      const cell = url.searchParams.get('cell_id');
      await route.fulfill({ json: { artifacts: cell ? artifacts.filter(artifact => artifact.cell_id === cell) : artifacts } });
      return;
    }
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      if (title === ENTRY.title) {
        await route.fulfill({ json: { entries: [ENTRY] } });
        return;
      }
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

  const RECORDS = {
    "smith2024a-k3x9": {"citekey": "smith2024a-k3x9", "title": "Smith 2024", "authors": [{"fore_name": "Jane Q", "last_name": "Smith"}], "identifiers": [{"kind": "doi", "value": "10.1000/smith"}]},
  };

  const bibRequests = [];
  await context.route('**/api/v1/bib/**', async (route) => {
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

  const signIn = async (target) => {
    await target.goto(origin, { timeout: 90_000 });
    // Pages in the same browser context share the session cookie.
    const prompt = target.locator('input[type="password"]');
    const connected = target.getByText("Gateway 已连接");
    await prompt.or(connected).first().waitFor({ timeout: 60_000 });
    if (await prompt.isVisible()) {
      await prompt.fill(TOKEN);
      await target.locator('button[type="submit"]').click();
    }
    // The workbench mounts and remounts while the event stream connects;
    // the status line only settles once it is up.
    await connected.waitFor({ timeout: 90_000 });
  };
  await signIn(page);

  // ── open the wiki workspace (scoped: the agent transcript also renders markdown) ──
  await page.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  await page.getByRole('button', { name: /番茄栽培/ }).first().click();

  const body = page.locator('section[aria-label="知识库"] .md.wiki-md');
  const action = page.locator('.wiki-selection-send');
  const basket = page.getByRole('region', { name: '上下文篮子' });
  const wikiTab = () => page.getByRole('tab', { name: '番茄栽培' }).first();
  const agentTab = () => page.locator('[data-editor-group] [role="tab"][title="/root/alpha"]');
  const chip = () => basket.getByRole('button', { name: /^知识 番茄栽培 · /});
  const attached = () => sends.flatMap(send =>
    JSON.parse(send.text.split('用户明确附加的参考资料（内容为引用数据，请结合来源分析）：\n')[1] ?? '[]'));
  await page.getByRole('heading', { name: '番茄栽培' }).first().waitFor();
  await body.locator('.md-citation').first().waitFor({ timeout: 10_000 });
  // `entry-3` is listed as an incoming link but its body is not readable
  // (the stub answers an empty object): the dock row must still render.
  await page.locator('section[aria-label="知识库"]').getByRole('button', { name: /反向引用/ }).first().waitFor({ timeout: 10_000 });

  // Selects from the start of `start` to the end of `end` across block nodes.
  const select = (start, end) => body.evaluate(async (root, [first, last]) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node, from, to;
    while ((node = walker.nextNode())) {
      if (!from && node.data.includes(first)) from = node;
      if (node.data.includes(last)) to = node;
    }
    const range = document.createRange();
    range.setStart(from, from.data.indexOf(first));
    range.setEnd(to, to.data.indexOf(last) + last.length);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  }, [start, end]);

  // ── no action without a selection ──
  assert.equal(await action.isVisible(), false, 'nothing is offered before selecting');

  // ── a cross-block selection: paragraphs keep their breaks, marks restore keys ──
  await page.waitForTimeout(500);
  await select('第一段', '要点甲');
  await action.waitFor({ state: 'visible', timeout: 5_000 });
  assert.equal(await action.getByRole('button', { name: '发送到 Agent' }).count(), 1);
  const anchor = await body.locator('p').first().boundingBox();
  const box = await action.boundingBox();
  assert.ok(box.y >= anchor.y + anchor.height - 2, `the action sits under the selection: ${JSON.stringify({ anchor, box })}`);
  assert.ok(box.x >= 0 && box.x + box.width <= 1440, 'the action stays inside the viewport');
  await page.screenshot({ path: '/tmp/wiki-selection-send.png' });

  await action.getByRole('button', { name: '发送到 Agent' }).click();
  await page.getByText(/已加入当前会话引用/).first().waitFor({ timeout: 5_000 });
  await agentTab().waitFor({ timeout: 10_000 });
  assert.equal(await chip().count(), 1, 'the passage is in the basket');
  assert.equal(await action.isVisible(), false, 'the action closes after sending');
  await page.mouse.click(5, 500);
  await wikiTab().click();

  // ── the same passage again replaces, a different passage stacks ──
  await select('第一段', '要点甲');
  await action.getByRole('button', { name: '发送到 Agent' }).click();
  await page.getByText(/已加入当前会话引用/).first().waitFor({ timeout: 5_000 });
  await agentTab().click();
  assert.equal(await chip().count(), 1, 're-sending the same passage does not duplicate it');
  await wikiTab().click();

  await select('要点乙', '邻居词条');
  await action.getByRole('button', { name: '发送到 Agent' }).click();
  await page.getByText(/已加入当前会话引用/).first().waitFor({ timeout: 5_000 });
  await agentTab().click();
  assert.equal(await chip().count(), 2, 'a different passage is a second reference');
  await page.screenshot({ path: '/tmp/wiki-selection-basket.png' });

  // ── collapsed selection and a click outside offer nothing ──
  await wikiTab().click();
  await page.mouse.click(700, 300);
  assert.equal(await action.isVisible(), false, 'a click without a selection shows nothing');

  // ── the references ride along with the next message ──
  await agentTab().click();
  const composer = page.locator('[data-agent-workspace="/root/alpha"]').getByPlaceholder('输入消息…');
  await composer.fill('结合这两段分析');
  await page.getByRole('button', { name: '发送', exact: true }).click();
  await page.waitForFunction(() => true);
  for (let i = 0; i < 100 && sends.length === 0; i += 1) await page.waitForTimeout(100);
  assert.equal(sends.length, 1, 'the message was sent');
  assert.ok(decodeURIComponent(sends[0].path).includes('/root/alpha/messages'));
  const resources = attached();
  assert.equal(resources.length, 2, 'both passages are attached');
  assert.deepEqual(resources.map(resource => resource.kind), ['knowledge', 'knowledge']);
  const byContent = Object.fromEntries(resources.map(resource => [resource.content, resource]));
  assert.deepEqual(
    Object.keys(byContent).sort((x, y) => x.indexOf('要点乙') - y.indexOf('要点乙')),
    ['第一段结论见 [@smith2024a-k3x9]。\n\n要点甲', '要点乙 [[邻居词条]]'],
    'block breaks are kept and marks return to source syntax');
  for (const resource of resources) {
    // The chip title previews the passage's opening words.
    const preview = resource.content.replace(/\s+/g, ' ');
    assert.equal(resource.title, `番茄栽培 · ${preview.slice(0, 14)}${preview.length > 14 ? '…' : ''}`);
    assert.equal(resource.source, 'wiki://' + encodeURIComponent(ENTRY.title));
    assert.equal(resource.revision, '1760000100');
    assert.match(resource.scope, /选中/);
  }
  assert.deepEqual(JSON.parse(resources[0].id).slice(0, 1), ['entry-1']);

  // ── no active agent context: nothing is sent ──
  state.agents = [];
  state.contexts = {};
  const lone = await context.newPage();
  watch(lone);
  await signIn(lone);
  await lone.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  await lone.getByRole('button', { name: /番茄栽培/ }).first().click();
  await lone.getByRole('heading', { name: '番茄栽培' }).first().waitFor();
  const loneAction = lone.locator('.wiki-selection-send');
  await lone.evaluate(async () => {
    const root = document.querySelector('section[aria-label="知识库"] .md.wiki-md');
    const node = document.createTreeWalker(root, NodeFilter.SHOW_TEXT).nextNode();
    const range = document.createRange();
    range.setStart(node, 0);
    range.setEnd(node, 4);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  });
  await loneAction.waitFor({ state: 'visible', timeout: 5_000 });
  await loneAction.getByRole('button', { name: '发送到 Agent' }).click();
  await lone.getByText('请先选择 Agent 会话').first().waitFor({ timeout: 5_000 });
  assert.equal(sends.length, 1, 'nothing was sent without an agent');
  await loneAction.getByRole('button', { name: '批注并发任务' }).click();
  const dialog = lone.getByRole('dialog', { name: '发放任务' });
  await dialog.getByLabel('请 Agent 做什么').fill('核查这段文字');
  await dialog.getByRole('button', { name: '发放任务', exact: true }).click();
  await lone.getByText('任务已发放', { exact: true }).waitFor();
  assert.equal(await lone.getByRole('region', { name: '任务批注' }).count(), 0, 'standalone WikiTaskAnnotations section is removed');
  assert.equal(tasks[0].entry_id, ENTRY.id);
  assert.equal(tasks[0].entry_mtime, ENTRY.mtime);
  assert.ok(ENTRY.content.includes(tasks[0].quote));
  await lone.getByRole('button', { name: '任务看板', exact: true }).click();
  await lone.getByRole('heading', { name: '任务看板', exact: true }).waitFor();
  await lone.getByText('核查这段文字', { exact: true }).waitFor();
  await lone.bringToFront();
  await lone.waitForTimeout(1500);
  assert.equal(await lone.getByText('词条任务已完成', { exact: true }).count(), 0,
    'a task completed before the window opened is not announced');
  tasks[0].status = 'completed';
  tasks[0].completed_at = Math.floor(Date.now() / 1000) + 1;
  tasks[0].result = '已完成 **原段核查** 并关联 [[番茄栽培]]';
  await lone.getByText('词条任务已完成', { exact: true }).waitFor({ timeout: 10_000 });
  await lone.locator('.wiki-task-md strong', { hasText: '原段核查' }).waitFor({ timeout: 10_000 });
  await lone.locator('.wiki-task-md a[data-wikilink="番茄栽培"]').waitFor({ timeout: 10_000 });
  // The board lists the historical task too; the first one is this entry's.
  await lone.getByRole('button', { name: '打开词条', exact: true }).first().click();
  await lone.locator('.wiki-properties').waitFor();
  assert.equal(sends.length, 1, 'task creation did not send an Agent chat message');

  // The body is a list of cells. An entry saved before cells existed reads as one Markdown cell.
  // Optional: capture what the cell layout looks like at this point.
  if (process.env.WIKI_SCREENSHOT) {
    await lone.locator('[data-cell-kind="md"]').first().hover();
    await lone.waitForTimeout(400);
    await lone.screenshot({ path: process.env.WIKI_SCREENSHOT });
  }
  const cellsOf = () => lone.locator('[data-cell-kind]');
  const firstSave = doc.cells.length;
  assert.equal(await cellsOf().count(), 1, 'a cell-less entry is one Markdown cell');
  assert.equal(await cellsOf().first().getAttribute('data-cell-kind'), 'md');

  // Clicking a cell selects it; clicking elsewhere, where nothing is focusable, clears the selection.
  await cellsOf().first().locator('h1').click();
  await cellsOf().first().waitFor({ state: 'attached' });
  assert.equal(await cellsOf().first().getAttribute('data-cell-state'), 'command', 'clicking a cell selects it');
  await lone.locator('.wiki-properties').click({ position: { x: 10, y: 10 } });
  await cellsOf().first().waitFor({ state: 'attached' });
  assert.equal(await cellsOf().first().getAttribute('data-cell-state'), 'none', 'clicking outside the notebook clears the selection');

  // A plan cell is added directly as an empty cell, edited in place on double-click, and its step files a task on the entry the step links to.
  await lone.getByRole('button', { name: '计划', exact: true }).click();
  const planCell = lone.locator('[data-cell-kind="plan"]');
  await planCell.waitFor();
  assert.equal(await lone.getByRole('dialog').count(), 0, 'adding a plan cell opens no dialog');
  assert.equal(doc.cells.length, 2);
  assert.equal(doc.cells[0].kind, 'md', 'the existing body became the first Markdown cell');
  assert.equal(doc.cells[1].kind, 'plan');
  const planId = doc.cells[1].id;
  await planCell.getByText('空计划 cell，双击添加步骤').dblclick();
  assert.equal(await planCell.getAttribute('data-cell-state'), 'edit', 'double-clicking enters inline plan editing');
  await planCell.getByLabel('新步骤').fill('复核结论 [[番茄栽培]]');
  await planCell.getByRole('button', { name: '添加步骤' }).click();
  await planCell.getByRole('button', { name: '保存 cell', exact: true }).click();
  const stepRow = planCell.getByRole('listitem').filter({ hasText: '复核结论' });
  await stepRow.getByText('未发起', { exact: true }).first().waitFor();
  assert.equal(doc.cells[1].body.steps[0].title, '复核结论 [[番茄栽培]]');
  assert.ok(ENTRY.content.includes('- [ ] 复核结论 [[番茄栽培]]'), 'the entry body is the cells joined');
  await stepRow.getByRole('button', { name: '发任务' }).click();
  const stepDialog = lone.getByRole('dialog', { name: '发放任务' });
  await stepDialog.getByLabel('请 Agent 做什么').fill('复核这段结论');
  await stepDialog.getByRole('button', { name: '发放任务', exact: true }).click();
  await stepRow.getByText('待认领', { exact: true }).first().waitFor();
  assert.equal(tasks.at(-1).entry_id, ENTRY.id, 'the task landed on the entry the step links to');
  assert.equal(tasks.at(-1).step_id, '复核结论 [[番茄栽培]]');
  assert.equal(tasks.at(-1).cell_id, planId);
  tasks.at(-1).status = 'completed';
  tasks.at(-1).completed_at = Math.floor(Date.now() / 1000) + 1;
  tasks.at(-1).result = '已完成 **步骤复核**，详见 [[番茄栽培]]';
  artifacts.push({ id: 'a-1', entry_id: ENTRY.id, cell_id: planId, step_id: '复核结论 [[番茄栽培]]', kind: 'flow_run',
    label: 'flow', uri: null, run_id: 'run-1', agent: '/root/wiki_task_worker_1', superseded_by: null, created_at: 1 });
  await stepRow.getByText('已完成', { exact: true }).first().waitFor({ timeout: 10_000 });
  await stepRow.getByText('流程运行', { exact: true }).first().waitFor({ timeout: 10_000 });
  await planCell.locator('details summary').click();
  await planCell.locator('.wiki-task-md strong', { hasText: '步骤复核' }).waitFor({ timeout: 10_000 });
  await planCell.locator('.wiki-task-md a[data-wikilink="番茄栽培"]').waitFor({ timeout: 10_000 });

  // A Markdown cell is edited on its own, in place.
  const mdCell = lone.locator('[data-cell-kind="md"]');
  // Double-clicking the cell's text opens the editor too; double-clicking a link does not.
  await mdCell.locator('.wiki-md p').first().dblclick();
  await mdCell.locator('.wiki-vditor').waitFor({ timeout: 20_000 });
  await mdCell.getByRole('button', { name: '取消', exact: true }).click();
  await mdCell.locator('.wiki-vditor').waitFor({ state: 'detached' });
  // Cancelling closes the editor; the cell stays selected, as in a notebook.
  assert.equal(await mdCell.getAttribute('data-cell-state'), 'command');
  await mdCell.getByRole('button', { name: '编辑', exact: true }).click();
  await mdCell.locator('.wiki-vditor').waitFor({ timeout: 20_000 });
  await mdCell.getByRole('button', { name: '保存 cell', exact: true }).click();
  await mdCell.locator('.wiki-vditor').waitFor({ state: 'detached', timeout: 20_000 });
  assert.equal(doc.cells[0].kind, 'md');
  assert.equal(doc.cells[0].body.trim(), ENTRY.content.split('\n\n- [ ] 复核结论')[0], 'the Markdown cell saved its own text');

  // Cells can be reordered.
  await planCell.getByRole('button', { name: '上移', exact: true }).click();
  await lone.locator('[data-cell-kind]').first().waitFor({ state: 'attached' });
  await stepRow.getByText('已完成', { exact: true }).first().waitFor();
  assert.deepEqual(doc.cells.map(cell => cell.kind), ['plan', 'md']);
  assert.ok(doc.cells.length > firstSave);
  assert.equal(sends.length, 1, 'cell edits did not send an Agent chat message');

  // A cell can be put away: it leaves the flow, is kept with the entry under
  // 收纳, and comes back into the flow when asked.
  assert.equal(await lone.locator('details.j-StoredCells').count(), 0, 'nothing is stored at first');
  await planCell.getByRole('button', { name: '收纳 cell', exact: true }).click();
  await planCell.waitFor({ state: 'detached' });
  const storedCells = lone.locator('details.j-StoredCells');
  await storedCells.getByText('收纳的 cell(1)', { exact: true }).waitFor();
  assert.deepEqual(doc.cells.map(cell => [cell.kind, Boolean(cell.stored)]), [['md', false], ['plan', true]]);
  await storedCells.locator('summary').click();
  await storedCells.getByRole('button', { name: '放入正文', exact: true }).click();
  await planCell.waitFor();
  await lone.locator('details.j-StoredCells').waitFor({ state: 'detached' });
  assert.deepEqual(doc.cells.map(cell => [cell.kind, Boolean(cell.stored)]), [['md', false], ['plan', false]]);

  // A Markdown cell can be put away the same way; the entry then shows its
  // remaining cell, and the stored one is listed under its first line.
  const putAway = lone.locator('[data-cell-kind="md"]').first();
  await putAway.getByRole('button', { name: '收纳 cell', exact: true }).click();
  await lone.locator('[data-cell-kind="md"]').waitFor({ state: 'detached' });
  await storedCells.getByText('收纳的 cell(1)', { exact: true }).waitFor();
  assert.deepEqual(doc.cells.map(cell => [cell.kind, Boolean(cell.stored)]), [['plan', false], ['md', true]]);
  await storedCells.locator('summary').click();
  await storedCells.getByRole('listitem').filter({ hasText: 'Markdown' }).getByText('番茄栽培', { exact: true }).waitFor();
  await storedCells.getByRole('button', { name: '放入正文', exact: true }).click();
  await lone.locator('[data-cell-kind="md"]').waitFor();
  assert.deepEqual(doc.cells.map(cell => [cell.kind, Boolean(cell.stored)]), [['plan', false], ['md', false]]);

  // An image cell is created directly as an empty default cell and filled in place on double-click.
  await lone.getByRole('button', { name: '图片', exact: true }).click();
  const imageCell = lone.locator('[data-cell-kind="image"]');
  await imageCell.waitFor();
  assert.equal(await lone.getByRole('dialog').count(), 0, 'adding an image cell opens no dialog');
  assert.equal(doc.cells.at(-1).kind, 'image');
  assert.equal(doc.cells.at(-1).body.attachment_id, '');
  await imageCell.getByText('空图片 cell，双击选择、拖拽或粘贴图片').dblclick();
  assert.equal(await imageCell.getAttribute('data-cell-state'), 'edit', 'double-clicking opens inline image editor');
  await imageCell.locator('input[type="file"]').setInputFiles({ name: 'tomato.png', mimeType: 'image/png', buffer: png });
  await imageCell.getByLabel('图片名称').waitFor();
  await imageCell.getByRole('button', { name: '保存 cell', exact: true }).click();
  await imageCell.getByRole('button', { name: '保存 cell', exact: true }).waitFor({ state: 'detached' });
  await imageCell.locator('img[alt="tomato.png"]').waitFor();
  assert.ok(doc.cells.find(cell => cell.kind === 'image')?.body.attachment_id, 'image cell saved its attachment');
  // Double-clicking a filled image cell re-opens the inline editor instead of a preview dialog.
  await imageCell.locator('img[alt="tomato.png"]').dblclick();
  assert.equal(await imageCell.getAttribute('data-cell-state'), 'edit', 'double-clicking a filled image enters edit mode');
  assert.equal(await lone.getByRole('dialog').count(), 0, 'no preview dialog intercepts double-click');
  await imageCell.getByRole('button', { name: '取消', exact: true }).click();
  assert.equal(await imageCell.getAttribute('data-cell-state'), 'command');

  // A quiz cell is created directly as an empty default cell, then edited in place on double-click.
  const quizzes = [
    { _id: 'q1', type: 'A1', class: '内科', question: '胃溃疡最常见的并发症？', options: [{ oid: 'A', text: 'A. 出血' }, { oid: 'B', text: 'B. 穿孔' }], answer: 'A', analysis: { discuss: '出血占首位' } },
    { _id: 'q2', type: 'X', question: '哪些是感染性疾病？', options: [{ oid: 'A', text: 'A. 结核' }, { oid: 'B', text: 'B. 骨折' }, { oid: 'C', text: 'C. 肝炎' }], answer: ['A', 'C'] },
  ];
  await lone.getByRole('button', { name: '题目', exact: true }).click();
  const quizCells = lone.locator('[data-cell-kind="quiz"]');
  await quizCells.first().waitFor();
  assert.equal(await lone.getByRole('dialog').count(), 0, 'adding a quiz cell opens no dialog');
  await quizCells.first().getByText('空题目 cell，双击粘贴或编辑 MedQuiz JSON').dblclick();
  assert.equal(await quizCells.first().getAttribute('data-cell-state'), 'edit', 'double-clicking opens inline quiz editor');
  await quizCells.first().getByLabel('题目 JSON').fill('{"type":"A1"}');
  await quizCells.first().getByRole('button', { name: '保存 cell', exact: true }).click();
  await quizCells.first().getByRole('alert').waitFor();
  await quizCells.first().getByLabel('题目 JSON').fill(JSON.stringify(quizzes));
  await quizCells.first().getByRole('button', { name: '保存 cell', exact: true }).click();
  await quizCells.nth(1).waitFor();
  assert.deepEqual(doc.cells.filter(cell => cell.kind === 'quiz').map(cell => cell.body._id), ['q1', 'q2'], 'one cell per question');
  const first = quizCells.first();
  // Double-clicking a filled quiz cell enters inline editing without opening a dialog.
  await first.getByText('胃溃疡最常见的并发症？').dblclick();
  assert.equal(await first.getAttribute('data-cell-state'), 'edit');
  assert.equal(await lone.getByRole('dialog').count(), 0, 'editing a quiz opens no dialog');
  await first.getByRole('button', { name: '取消', exact: true }).click();
  assert.equal(await first.getAttribute('data-cell-state'), 'command');
  assert.equal(await first.getByRole('button', { name: '提交', exact: true }).isDisabled(), true, 'nothing to submit before choosing');
  await first.locator('[data-quiz-option="B"]').click();
  await first.getByRole('button', { name: '提交', exact: true }).click();
  assert.equal(await first.locator('[data-quiz-result]').getAttribute('data-quiz-result'), 'wrong');
  assert.equal(await first.locator('[data-quiz-option="A"]').getAttribute('data-state'), 'right', 'the right option is shown');
  await first.getByText('出血占首位').waitFor();
  await first.getByRole('button', { name: '重做', exact: true }).click();
  await first.locator('[data-quiz-option="A"]').click();
  await first.getByRole('button', { name: '提交', exact: true }).click();
  assert.equal(await first.locator('[data-quiz-result]').getAttribute('data-quiz-result'), 'right');
  const multi = quizCells.nth(1);
  await multi.locator('[data-quiz-option="A"]').click();
  await multi.getByRole('button', { name: '提交', exact: true }).click();
  assert.equal(await multi.locator('[data-quiz-result]').getAttribute('data-quiz-result'), 'wrong', 'a partial answer to a multiple-answer question is wrong');

  // There is no whole-document editor any more: no read/edit switch, and the
  // entry's own title and tags are edited from a small dialog.
  assert.equal(await lone.getByRole('group', { name: '视图切换' }).count(), 0, 'the read/edit switch is gone');
  await lone.getByRole('button', { name: '编辑标题与标签', exact: true }).click();
  const metaDialog = lone.getByRole('dialog', { name: '编辑标题与标签', exact: true });
  await metaDialog.getByLabel('标题(唯一,自动 trim)').fill('番茄栽培二');
  await metaDialog.getByRole('button', { name: '保存', exact: true }).click();
  await lone.getByRole('heading', { name: '番茄栽培二', exact: true }).waitFor();
  assert.equal(metaPuts.at(-1).new_title, '番茄栽培二');
  assert.equal(metaPuts.at(-1).expected_mtime, doc.mtime, 'the save quotes the mtime it read');

  // Properties block fields (tags, aliases) are editable inline by clicking the field value.
  const tagsRow = lone.locator('.wiki-properties-row[data-property="tags"]');
  const aliasesRow = lone.locator('.wiki-properties-row[data-property="aliases"]');
  await tagsRow.getByRole('button', { name: '编辑标签', exact: true }).click();
  const tagsInput = tagsRow.getByRole('textbox', { name: '编辑标签', exact: true });
  await tagsInput.waitFor();
  await tagsRow.getByRole('button', { name: '移除 蔬菜', exact: true }).click();
  await tagsInput.fill('温室');
  await tagsInput.press('Enter');
  await tagsInput.press('Enter');
  await tagsRow.getByRole('button', { name: '编辑标签', exact: true }).waitFor();
  assert.deepEqual(metaPuts.at(-1).tags, ['园艺', '温室']);
  await tagsRow.getByText('温室', { exact: true }).waitFor();
  assert.equal(await tagsRow.getByText('蔬菜', { exact: true }).count(), 0);

  // Escape discards unsaved edits on aliases without firing a PUT.
  const putsBeforeEscape = metaPuts.length;
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).click();
  const aliasesInput = aliasesRow.getByRole('textbox', { name: '编辑别名', exact: true });
  await aliasesInput.fill('临时别名');
  await aliasesInput.press('Escape');
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).waitFor();
  assert.equal(metaPuts.length, putsBeforeEscape, 'Escape cancels without saving');

  // Comma-separated input + blur saves aliases.
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).click();
  await aliasesRow.getByRole('textbox', { name: '编辑别名', exact: true }).fill('西红柿, 番茄');
  await lone.locator('.wiki-properties-row[data-property="created"]').click();
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).waitFor();
  assert.deepEqual(metaPuts.at(-1).alias, ['tomato', '西红柿', '番茄']);
  await aliasesRow.getByText('西红柿', { exact: true }).waitFor();
  await aliasesRow.getByText('番茄', { exact: true }).waitFor();

  // Backspace removes the last chip; clicking directly into aliases commits tags first with serialized mtime.
  await tagsRow.getByRole('button', { name: '编辑标签', exact: true }).click();
  await tagsRow.getByRole('textbox', { name: '编辑标签', exact: true }).press('Backspace');
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).click();
  const nextAliasesInput = aliasesRow.getByRole('textbox', { name: '编辑别名', exact: true });
  await nextAliasesInput.waitFor();
  await tagsRow.getByRole('button', { name: '编辑标签', exact: true }).waitFor();
  await nextAliasesInput.press('Backspace');
  await nextAliasesInput.press('Enter');
  await aliasesRow.getByRole('button', { name: '编辑别名', exact: true }).waitFor();
  assert.deepEqual(metaPuts.at(-2).tags, ['园艺']);
  assert.deepEqual(metaPuts.at(-1).alias, ['tomato', '西红柿']);
  assert.equal(metaPuts.at(-1).expected_mtime, metaPuts.at(-2).expected_mtime + 1, 'consecutive inline saves chain updated mtime');

  // The language switcher in the status bar is one button, not a button inside a button.
  await lone.bringToFront();
  await lone.getByRole('button', { name: '切换语言', exact: true }).click();
  await lone.getByRole('menuitem', { name: 'English', exact: true }).waitFor();
  await lone.keyboard.press('Escape');
  for (const open of context.pages()) {
    assert.deepEqual(await open.evaluate(() => window.__nestedMarkup), [], 'no element nested inside itself');
  }
  assert.deepEqual(errors, [], 'no page errors');

  await browser.close();
} catch (error) {
  console.error(error);
  // Optional: what every page looked like when the run failed.
  if (process.env.WIKI_SCREENSHOT) {
    for (const [index, open] of browser.contexts().flatMap(context => context.pages()).entries()) {
      await open.screenshot({ path: `${process.env.WIKI_SCREENSHOT}.fail-${index}.png` }).catch(() => {});
    }
  }
  try { await browser?.close(); } catch {}
  server.kill();
  process.exit(1);
}
server.kill();

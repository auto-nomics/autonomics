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
// A plan is its own entry kind: a marker line followed by a checklist.
const STEP_TITLE = `复核 [[${ENTRY.title}]]`;
const PLAN = {
  id: 'plan-1',
  title: '调研计划',
  alias: [],
  tags: [],
  ctime: 1760000000,
  mtime: 1760000200,
  content: `<!-- kind: plan -->\n\n- [ ] ${STEP_TITLE}\n`,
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
  const created = [];
  const context = await browser.newContext({ locale: "zh-CN", viewport: { width: 1440, height: 900 } });
  // Pre-open the agent as a view tab so it has a basket to receive into.
  await context.addInitScript(() => localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha'])));
  const page = await context.newPage();
  const watch = (target) => target.on('pageerror', (error) => errors.push(error.message));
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
    if (path.endsWith('/profiles')) {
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
    if (path === `/api/v1/wiki/entries/plan-1`) {
      await route.fulfill({ json: PLAN });
      return;
    }
    if (path === '/api/v1/wiki/entries/plan-1/body') {
      if (request.method() === 'PUT') {
        const body = request.postDataJSON();
        if (body.mtime !== PLAN.mtime) {
          await route.fulfill({ status: 409, json: { error: 'stale mtime' } });
          return;
        }
        const { steps, notes } = body.body;
        PLAN.content = `<!-- kind: plan -->\n\n${steps.map(step => `- [ ] ${step.title}`).join('\n')}\n\n${notes}`;
        PLAN.mtime += 1;
      }
      await route.fulfill({ json: {
        id: PLAN.id, kind: 'plan', mtime: PLAN.mtime,
        body: { steps: PLAN.content.split('\n').filter(line => line.startsWith('- [ ] '))
          .map(line => line.slice(6))
          .map(title => ({ title, targets: [...title.matchAll(/\[\[([^|\]]+)/g)].map(match => match[1]) })), notes: '' },
      } });
      return;
    }
    if (path === '/api/v1/wiki/artifacts' && request.method() === 'GET') {
      await route.fulfill({ json: { artifacts: artifacts.filter(artifact =>
        url.searchParams.get('plan_id') === artifact.plan_id || url.searchParams.get('entry_id') === artifact.entry_id) } });
      return;
    }
    if (path === '/api/v1/wiki/tasks') {
      if (request.method() === 'POST') {
        tasks.push({ id: 'task-1', status: 'pending', ...request.postDataJSON() });
        await route.fulfill({ json: { id: 'task-1' } });
      } else {
        await route.fulfill({ json: { tasks: url.searchParams.has('completed_only')
          ? tasks.filter(task => task.status === 'completed') : tasks } });
      }
      return;
    }
    if (path === '/api/v1/wiki/entries' && request.method() === 'POST') {
      created.push({ kind: 'text', ...request.postDataJSON() });
      await route.fulfill({ json: { id: 'entry-3', title: request.postDataJSON().title } });
      return;
    }
    if (path === '/api/v1/wiki/entries/entry-3') {
      await route.fulfill({ json: { ...ENTRY, id: 'entry-3', title: created.at(-1)?.title, content: created.at(-1)?.content } });
      return;
    }
    if (path === '/api/v1/wiki/kinds/plan/entries' && request.method() === 'POST') {
      created.push({ kind: 'plan', ...request.postDataJSON() });
      PLAN.title = request.postDataJSON().title;
      await route.fulfill({ json: { id: 'plan-1', title: request.postDataJSON().title } });
      return;
    }
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      if (title === '邻居词条') {
        await route.fulfill({ json: { entries: [NEIGHBOR] } });
        return;
      }
      if (title === ENTRY.title) {
        await route.fulfill({ json: { entries: [ENTRY] } });
        return;
      }
      if (title !== null) {
        await route.fulfill({ json: { entries: [] } });
        return;
      }
      await route.fulfill({ json: { entries: [summary(ENTRY), summary(PLAN)] } });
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
  const annotations = lone.getByRole('region', { name: '任务批注' });
  await annotations.getByText('核查这段文字', { exact: true }).waitFor();
  assert.equal(tasks[0].entry_id, ENTRY.id);
  assert.equal(tasks[0].entry_mtime, ENTRY.mtime);
  assert.ok(ENTRY.content.includes(tasks[0].quote));
  await lone.bringToFront();
  tasks[0].status = 'completed';
  tasks[0].result = '已核查原段';
  await lone.getByText('词条任务已完成', { exact: true }).waitFor({ timeout: 10_000 });
  await annotations.getByText('已核查原段', { exact: true }).waitFor();
  await annotations.getByRole('button', { name: '任务看板', exact: true }).click();
  await lone.getByRole('heading', { name: '任务看板', exact: true }).waitFor();
  await lone.getByRole('button', { name: '打开词条', exact: true }).click();
  await annotations.getByText('已核查原段', { exact: true }).waitFor();
  assert.equal(sends.length, 1, 'task creation did not send an Agent chat message');

  // A plan is an entry of its own: its steps file tasks on the entries they point at.
  await lone.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  await lone.getByRole('button', { name: /调研计划/ }).first().click();
  const planRegion = lone.getByRole('region', { name: '计划', exact: true });
  const stepRow = planRegion.getByRole('listitem').filter({ hasText: '复核' }).first();
  await stepRow.getByText('未发起', { exact: true }).waitFor();
  await planRegion.getByLabel('新步骤').fill('写总结');
  await planRegion.getByRole('button', { name: '添加步骤' }).click();
  await planRegion.getByRole('listitem').filter({ hasText: '写总结' }).waitFor();
  assert.equal(PLAN.content.split('\n').filter(line => line.startsWith('- [ ] ')).length, 2,
    'the step was saved into the entry body');
  await stepRow.getByRole('button', { name: '发任务' }).click();
  const stepDialog = lone.getByRole('dialog', { name: '发放任务' });
  await stepDialog.getByLabel('请 Agent 做什么').fill('复核这段结论');
  await stepDialog.getByRole('button', { name: '发放任务', exact: true }).click();
  await planRegion.getByText('复核这段结论', { exact: true }).waitFor();
  assert.equal(tasks[1].entry_id, ENTRY.id, 'the task landed on the entry the step links to');
  assert.equal(tasks[1].entry_mtime, ENTRY.mtime);
  assert.equal(tasks[1].step_id, STEP_TITLE);
  assert.equal(tasks[1].plan_id, PLAN.id);
  await stepRow.getByText('待认领', { exact: true }).waitFor();
  tasks[1].status = 'completed';
  tasks[1].result = '已复核';
  artifacts.push({ id: 'a-1', entry_id: ENTRY.id, plan_id: PLAN.id, step_id: STEP_TITLE, kind: 'flow_run', label: 'flow',
    uri: null, run_id: 'run-1', agent: '/root/wiki_task_worker_1', superseded_by: null, created_at: 1 });
  await stepRow.getByRole('listitem').getByText('流程运行', { exact: true }).waitFor({ timeout: 10_000 });
  await stepRow.getByText('已完成', { exact: true }).waitFor({ timeout: 10_000 });
  assert.equal(sends.length, 1, 'plan edits did not send an Agent chat message');
  // Every entry point creates through one dialog; the kind only picks the starting body.
  await lone.getByRole('button', { name: '新建词条', exact: true }).click();
  const newDialog = lone.getByRole('dialog', { name: '新建词条', exact: true });
  await newDialog.getByRole('radio', { name: /计划词条/ }).check();
  await newDialog.getByLabel('标题', { exact: true }).fill('试验计划');
  await newDialog.getByRole('button', { name: '创建', exact: true }).click();
  await lone.getByRole('heading', { name: '试验计划', exact: true }).waitFor();
  assert.deepEqual(created.at(-1), { kind: 'plan', title: '试验计划', body: { steps: [], notes: '' }, tags: [] });

  // A link to an entry that does not exist is created as text through the same picker.
  await planRegion.getByLabel('新步骤').fill('待补 [[缺失词条]]');
  await planRegion.getByRole('button', { name: '添加步骤' }).click();
  await planRegion.getByRole('button', { name: '缺失词条', exact: true }).click();
  const missingDialog = lone.getByRole('dialog', { name: '词条不存在', exact: true });
  await missingDialog.getByRole('radio', { name: /文本词条/ }).check();
  await missingDialog.getByRole('button', { name: '创建', exact: true }).click();
  await lone.getByRole('heading', { name: '缺失词条', exact: true }).waitFor();
  assert.equal(created.at(-1).kind, 'text');
  assert.equal(created.at(-1).title, '缺失词条');
  assert.ok(created.at(-1).content.startsWith('# 缺失词条'));
  // The command palette opens the same dialog with the kind already chosen.
  await lone.keyboard.press('Control+Shift+P');
  await lone.getByRole('dialog', { name: '命令面板', exact: true }).getByPlaceholder('选择命令…').fill('新建计划词条');
  await lone.keyboard.press('Enter');
  await newDialog.waitFor();
  assert.equal(await newDialog.getByRole('radio', { name: /计划词条/ }).isChecked(), true,
    'the command preselects its kind instead of creating through a separate path');
  await lone.keyboard.press('Escape');
  assert.deepEqual(errors, [], 'no page errors');

  await browser.close();
} catch (error) {
  console.error(error);
  try { await browser?.close(); } catch {}
  server.kill();
  process.exit(1);
}
server.kill();

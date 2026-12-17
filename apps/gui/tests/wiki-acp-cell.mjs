// Verifies integrating an external ACP session as a Wiki 2D canvas cell:
// 1. Add an `acp` cell from the bottom canvas creation dock.
// 2. Pick an existing ACP session from the inline picker and persist via PUT /cells.
// 3. Render the session header, transcript, and pending permission gate inside the cell.
// 4. Send a prompt in edit mode, exit edit mode (composer hides), and toggle fullscreen.
// Run with: node tests/wiki-acp-cell.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1449';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1449', '--strictPort', '--bypass-lock'],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

let output = '';
let browser;
const errors = [];
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });

try {
  for (let n = 0; !output.includes(origin); n++) {
    if (server.exitCode !== null || n > 1200) throw new Error(output);
    await new Promise((r) => setTimeout(r, 50));
  }

  browser = await chromium.launch({
    executablePath:
      process.env.PDF_TEST_CHROMIUM ||
      (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined),
    args: ['--no-sandbox'],
  });
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(15000);
  page.setDefaultNavigationTimeout(60000);
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error('PAGE ERROR', e.stack);
  });

  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'zh');
  });

  const now = Math.floor(Date.now() / 1000);
  const entry = {
    id: '11111111-1111-4111-8111-111111111111',
    title: 'ACP 画布词条',
    alias: [],
    tags: [],
    content: '初始段落',
    ctime: now,
    mtime: 1,
    cells: [
      { id: 'c-md', position: 0, kind: 'md', body: '初始段落', stored: false, layout: { x: 0, y: 0, width: 768 } },
    ],
    edges: [],
  };

  const harnesses = [
    {
      id: 'h-claude',
      name: 'Claude Code',
      preset: 'claude-code',
      command: 'claude-agent-acp',
      args: [],
      env: {},
      env_remove: [],
      default_cwd: '/tmp/study',
      auth_method: null,
      permission_mode: 'ask',
      attach_mcp: true,
      enabled: true,
      created_at: now,
      updated_at: now,
    },
  ];
  const sessionSummary = {
    id: 'sess-acp-1',
    harness_id: 'h-claude',
    harness_name: 'Claude Code',
    title: 'Cohort Analysis',
    cwd: '/tmp/study',
    additional_dirs: [],
    external_session_id: 'ext-1',
    permission_mode: 'ask',
    attach_mcp: true,
    mcp_attached: true,
    status: 'waiting_permission',
    live: true,
    pending_permissions_count: 1,
    last_error: null,
    created_at: now,
    updated_at: now,
  };
  const sessionDetail = {
    ...sessionSummary,
    agent_info: { name: 'claude-agent-acp', title: 'Claude Code', version: '1.0.0' },
    capabilities: {
      load_session: false,
      resume_session: false,
      close_session: true,
      fork_session: false,
      additional_directories: false,
      prompt_image: false,
      prompt_embedded_context: false,
      mcp_http: true,
      mcp_sse: false,
    },
    config_options: [],
    modes: null,
    models: null,
    available_commands: [],
    plan: [],
    usage: null,
    pending_permissions: [
      {
        request_id: 'perm-1',
        session_id: 'sess-acp-1',
        tool_call_id: 'tc-1',
        title: 'Run Rscript analysis.R',
        kind: 'execute',
        locations: [{ path: '/tmp/study/analysis.R', line: 1 }],
        raw_input: { command: 'Rscript analysis.R' },
        options: [{ option_id: 'allow-once', name: 'Allow once', kind: 'allow_once' }],
        created_at: now,
      },
    ],
    stderr: [],
    events: [
      { seq: 1, session_id: 'sess-acp-1', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Analyze cohort' }, created_at: now },
      { seq: 2, session_id: 'sess-acp-1', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Prepared analysis.R for execution.' }, created_at: now },
    ],
  };

  const calls = [];

  await page.route(`${origin}/api/session`, (r) => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace(/^\/api\/v1/, '');
    const method = req.method();

    if (path === '/state') {
      return route.fulfill({
        json: {
          last_seq: 0,
          agents: [],
          contexts: {},
          display_settings: {
            collapse_thinking: false,
            collapse_tool_calls: false,
            collapse_tool_results: false,
          },
          model_catalog: { providers: [], models: [], groups: [], active_model: null },
        },
      });
    }
    if (path === '/status' || path === '/gateway/status') return route.fulfill({ json: { status: 'ok', running: true, version: 'test', uptime_secs: 1 } });
    if (path === '/agents') return route.fulfill({ json: [] });
    if (path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/model-config') return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
    if (path === '/model-groups') return route.fulfill({ json: { groups: [] } });
    if (path === '/embedding-config') return route.fulfill({ json: { enabled: false, base_url: '', model: '', batch_size: 32, timeout_secs: 30 } });
    if (path === '/auth/chatgpt/status') return route.fulfill({ json: { logged_in: false } });
    if (path === '/auth/gemini/status') return route.fulfill({ json: { logged_in: false } });
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 } });

    if (path === '/acp/presets') return route.fulfill({ json: [] });
    if (path === '/acp/harnesses') return route.fulfill({ json: harnesses });
    if (path === '/acp/sessions' && method === 'GET') return route.fulfill({ json: [sessionSummary] });
    if (path === '/acp/sessions/sess-acp-1' && method === 'GET') return route.fulfill({ json: sessionDetail });
    if (path === '/acp/sessions/sess-acp-1/permissions/perm-1' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      sessionDetail.pending_permissions = [];
      sessionDetail.pending_permissions_count = 0;
      sessionDetail.status = 'idle';
      sessionSummary.pending_permissions_count = 0;
      sessionSummary.status = 'idle';
      return route.fulfill({ status: 204, body: '' });
    }
    if (path === '/acp/sessions/sess-acp-1/prompt' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      sessionDetail.events.push({
        seq: sessionDetail.events.length + 1,
        session_id: 'sess-acp-1',
        turn_id: 't2',
        kind: 'user_prompt',
        payload: { text: body.text },
        created_at: now,
      });
      return route.fulfill({ json: { turn_id: 't2' } });
    }

    if (path === '/wiki/entries' && method === 'GET') {
      return route.fulfill({
        json: {
          entries: [{ id: entry.id, title: entry.title, alias: [], tags: [], ctime: entry.ctime, mtime: entry.mtime }],
          total: 1,
        },
      });
    }
    if (path === `/wiki/entries/${entry.id}` && method === 'GET') {
      return route.fulfill({ json: entry });
    }
    if (path === `/wiki/entries/${entry.id}/cells`) {
      if (method === 'PUT') {
        const body = req.postDataJSON();
        calls.push({ method, path, body });
        entry.cells = body.cells.map((cell, idx) => ({
          id: cell.id || `cell-${idx}`,
          position: idx,
          kind: cell.kind,
          body: cell.body,
          stored: Boolean(cell.stored),
          layout: cell.layout ?? {},
        }));
        if (body.edges) entry.edges = body.edges;
        entry.mtime += 1;
      }
      return route.fulfill({ json: { id: entry.id, mtime: entry.mtime, cells: entry.cells, edges: entry.edges } });
    }
    if (path === `/wiki/entries/${entry.id}/canvas` && method === 'PATCH') {
      return route.fulfill({ json: { id: entry.id, mtime: entry.mtime, edges: entry.edges } });
    }
    if (path === `/wiki/entries/${entry.id}/links`) return route.fulfill({ json: { in_links: [], out_links: [] } });
    if (path === `/wiki/entries/${entry.id}/mentions`) return route.fulfill({ json: { mentions: [] } });
    if (path === `/wiki/entries/${entry.id}/attachments`) return route.fulfill({ json: { attachments: [] } });
    if (path === `/wiki/entries/${entry.id}/versions`) return route.fulfill({ json: { versions: [] } });
    if (path === '/wiki/tasks') return route.fulfill({ json: { tasks: [] } });
    if (path === '/wiki/artifacts') return route.fulfill({ json: { artifacts: [] } });
    if (path === '/wiki/recycle') return route.fulfill({ json: { items: [] } });

    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  // Open Wiki sidebar and select the entry (zh is the default locale).
  await page.getByRole('navigation').getByRole('button', { name: '知识库', exact: true }).click();
  await page.getByRole('button', { name: /ACP 画布词条/ }).first().click();
  await page.getByRole('heading', { name: 'ACP 画布词条' }).first().waitFor();

  // 1. Add an ACP cell via the bottom creation dock.
  const addAcpBtn = page.getByRole('button', { name: '添加ACP', exact: true });
  await addAcpBtn.waitFor();
  await addAcpBtn.click();

  // 2. Unbound ACP card renders; click "选择会话" to open the inline picker and bind the session.
  const chooseBtn = page.getByRole('button', { name: '选择会话', exact: true });
  await chooseBtn.waitFor();
  await chooseBtn.click();
  const picker = page.locator('[data-acp-cell-picker]');
  await picker.waitFor();
  await picker.getByText('Cohort Analysis').click();

  // Verify PUT /cells persisted kind === "acp" with session_id.
  const putCall = [...calls].reverse().find((c) => c.method === 'PUT' && c.path.endsWith('/cells'));
  assert.ok(putCall, 'expected PUT /cells after picking ACP session');
  const savedAcp = putCall.body.cells.find((c) => c.kind === 'acp');
  assert.equal(savedAcp?.body?.session_id, 'sess-acp-1');

  // 3. ACP cell displays the session transcript and pending permission gate.
  const acpCell = page.locator('[data-acp-cell="sess-acp-1"]').first();
  await acpCell.waitFor();
  await acpCell.getByText('Prepared analysis.R for execution.').waitFor();
  await acpCell.getByText('Run Rscript analysis.R').waitFor();

  // 4. Approve the permission gate right from the cell.
  await acpCell.getByRole('button', { name: 'Allow once', exact: true }).click();
  await page.waitForFunction(() => !document.body.innerText.includes('Run Rscript analysis.R'));
  assert.ok(calls.some((c) => c.path === '/acp/sessions/sess-acp-1/permissions/perm-1'));

  // 5. Send a follow-up prompt via the composer in edit mode.
  const composerBox = acpCell.locator('[data-acp-cell-composer] [data-composer-input]');
  await composerBox.waitFor();
  await composerBox.fill('Summarize top biomarkers');
  await composerBox.press('Control+Enter');
  await page.waitForFunction(() => true);
  // Wait for prompt POST call.
  const deadline = Date.now() + 5000;
  while (!calls.some((c) => c.path === '/acp/sessions/sess-acp-1/prompt')) {
    if (Date.now() > deadline) throw new Error('expected POST /acp/sessions/sess-acp-1/prompt');
    await new Promise((r) => setTimeout(r, 50));
  }
  const promptCall = calls.find((c) => c.path === '/acp/sessions/sess-acp-1/prompt');
  assert.equal(promptCall.body.text, 'Summarize top biomarkers');

  // 6. Click "完成" to leave edit mode -> composer hides while transcript stays visible.
  await acpCell.getByRole('button', { name: '完成', exact: true }).click();
  await acpCell.locator('[data-acp-cell-composer]').waitFor({ state: 'detached' });
  await acpCell.getByText('Prepared analysis.R for execution.').waitFor();

  // 7. Toggle in-place maximize fill mode on the ACP cell.
  const acpNode = page.locator('.wiki-canvas-node[data-cell-kind="acp"]').first();
  await acpNode.hover();
  await acpNode.locator('[data-canvas-maximize-toggle]').click();
  await page.waitForFunction(
    () =>
      document.querySelector('.wiki-canvas-node[data-cell-kind="acp"]')?.getAttribute('data-maximized') ===
      'true',
  );
  assert.equal(await acpNode.locator('.wiki-canvas-node-content.is-fill').count(), 1);
  await acpNode.locator('[data-acp-cell="sess-acp-1"]').waitFor();

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: wiki-acp-cell.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

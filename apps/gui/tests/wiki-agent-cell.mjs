// Run with: node tests/wiki-agent-cell.mjs
// Covers the Wiki Canvas AgentCell empty state, existing-agent selection,
// inline agent creation (name, parent path, model), duplicate warning,
// quick-create from search, and switching bound agents.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const origin = 'http://127.0.0.1:1439';
const screenshotDir = process.env.AGENT_CELL_SCREENSHOT_DIR || '';
if (screenshotDir) mkdirSync(screenshotDir, { recursive: true });

const ENTRY = {
  id: 'entry-agent-1',
  title: 'Agent Canvas',
  alias: [],
  tags: ['test'],
  ctime: 1760000000,
  mtime: 1760000100,
  content: '',
};

const now = Date.now();
const liveAgents = [
  { path: '/root/la_tutor', agent_id: 'ag-live-1', status: 'Idle', model: 'anthropic:claude-sonnet-4' },
];

const storedAgents = [
  {
    id: 'ag-live-1',
    name: '/root/la_tutor',
    config_json: { kind: 'researcher', preferred_model: 'anthropic:claude-sonnet-4' },
    created_at: now - 3600_000 * 5,
    last_active: now - 60_000 * 4,
  },
  {
    id: 'ag-2',
    name: '/root/la_tutor/web_reader',
    config_json: { kind: 'browser', preferred_model: 'openai:gpt-4.1-mini' },
    created_at: now - 3600_000 * 12,
    last_active: now - 60_000 * 18,
  },
  {
    id: 'ag-3',
    name: '/root/clinepi_teacher',
    config_json: { kind: 'researcher', preferred_model: 'google:gemini-2.5-pro' },
    created_at: now - 86400_000 * 2,
    last_active: now - 3600_000 * 3,
  },
  {
    id: 'ag-4',
    name: '/root/diag_trial',
    config_json: { kind: 'developer', preferred_model: 'anthropic:claude-sonnet-4' },
    created_at: now - 86400_000 * 3,
    last_active: now - 86400_000,
  },
  {
    id: 'ag-5',
    name: '/root/wiki_curator',
    config_json: { kind: 'curator' },
    created_at: now - 86400_000 * 4,
    last_active: now - 86400_000 * 2,
  },
  {
    id: 'ag-6',
    name: '/root/test_gpt',
    config_json: { kind: 'omni', preferred_model: 'openai:gpt-5' },
    created_at: now - 86400_000 * 5,
    last_active: now - 86400_000 * 3,
  },
  {
    id: 'ag-7',
    name: '/root/wiki_task_worker_2',
    config_json: { kind: 'researcher' },
    created_at: now - 86400_000 * 6,
    last_active: now - 86400_000 * 4,
  },
  {
    id: 'ag-8',
    name: '/root/stat_helper',
    config_json: { kind: 'developer', preferred_model: 'openai:o3' },
    created_at: now - 86400_000 * 7,
    last_active: now - 86400_000 * 5,
  },
];

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1439', '--strictPort', '--bypass-lock'],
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
  const spawnRequests = [];
  page.on('pageerror', (err) => errors.push(err.message));

  const doc = {
    mtime: ENTRY.mtime,
    cells: [
      {
        id: 'cell-agent-1',
        position: 0,
        kind: 'agent',
        body: { agent_id: '', agent_path: '' },
        stored: false,
        layout: { x: 180, y: 80, width: 768, height: 560, color: '', z_index: 1, collapsed: false },
      },
    ],
    edges: [],
  };

  await context.route('**/api/session', (route) =>
    route.fulfill({ status: 200, json: { authenticated: true, expires_in_secs: 43200 } }),
  );
  await context.route('**/api/v1/events', () => new Promise(() => {}));
  await context.route('**/api/v1/state', (route) =>
    route.fulfill({
      json: {
        last_seq: 0,
        agents: liveAgents,
        contexts: {
          '/root/la_tutor': { id: 'ctx-1', title: 'LA Tutor', created_at: now - 10000, last_active: now - 1000 },
        },
        display_settings: {
          collapse_thinking: false,
          collapse_tool_calls: false,
          collapse_tool_results: false,
        },
      },
    }),
  );
  await context.route('**/api/v1/model-config', (route) =>
    route.fulfill({
      json: {
        groups: [{ id: 'fast-tier', name: 'Fast Tier', strategy: 'failover', members: [] }],
        models: [
          { model_name: 'claude-sonnet-4', provider_name: 'anthropic', context_length: 200000 },
          { model_name: 'gpt-5', provider_name: 'openai', context_length: 200000 },
        ],
      },
    }),
  );
  await context.route('**/api/v1/storage/agents**', (route) => {
    const q = (new URL(route.request().url()).searchParams.get('q') || '').trim().toLowerCase();
    const list = q
      ? storedAgents.filter((a) => `${a.name} ${a.config_json?.kind ?? ''}`.toLowerCase().includes(q))
      : storedAgents;
    return route.fulfill({ json: list });
  });
  await context.route('**/api/v1/agents', async (route) => {
    if (route.request().method() === 'POST') {
      const body = route.request().postDataJSON();
      spawnRequests.push(body);
      const parent = body.parent_path === '/' ? '' : body.parent_path;
      const fullPath = `${parent}/${body.name}`;
      const newId = `ag-created-${spawnRequests.length}`;
      storedAgents.unshift({
        id: newId,
        name: fullPath,
        config_json: { preferred_model: body.model_spec ?? undefined },
        created_at: Date.now(),
        last_active: Date.now(),
      });
      liveAgents.push({
        path: fullPath,
        agent_id: newId,
        status: 'Idle',
        model: body.model_spec ?? 'anthropic:claude-sonnet-4',
      });
      await route.fulfill({ json: { path: fullPath } });
      return;
    }
    await route.fulfill({ json: liveAgents });
  });
  await context.route('**/api/v1/agents/**/context', (route) => {
    const pathname = new URL(route.request().url()).pathname;
    const encoded = pathname.replace('/api/v1/agents/', '').replace(/\/context$/, '');
    const agentPath = decodeURIComponent(encoded);
    const match = storedAgents.find((a) => a.name === agentPath);
    if (!match) return route.fulfill({ status: 404, json: { error: 'not found' } });
    return route.fulfill({
      status: 202,
      json: {
        agent_id: match.id,
        context: { id: `ctx-${match.id}`, title: agentPath, created_at: match.created_at, last_active: match.last_active },
      },
    });
  });
  await context.route('**/api/v1/agents/**/sessions/**/history', (route) =>
    route.fulfill({ json: { messages: [] } }),
  );
  await context.route('**/api/v1/agents/**/model', (route) =>
    route.fulfill({ json: { model: 'anthropic:claude-sonnet-4', context_length: 200000, reasoning_effort: 'medium' } }),
  );
  await context.route('**/api/v1/bib/**', (route) =>
    route.fulfill({ json: { collections: [], articles: [], total: 0 } }),
  );
  await context.route('**/api/v1/wiki/**', async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname;
    if (path === '/api/v1/wiki/entries' && request.method() === 'GET') {
      await route.fulfill({ json: { entries: [ENTRY] } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}` && request.method() === 'GET') {
      await route.fulfill({ json: ENTRY });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/cells`) {
      if (request.method() === 'PUT') {
        const body = request.postDataJSON();
        doc.cells = body.cells.map((cell, index) => ({
          id: cell.id || `cell-${index}`,
          position: index,
          kind: cell.kind,
          body: cell.body,
          stored: Boolean(cell.stored),
          layout: cell.layout,
        }));
        if (Array.isArray(body.edges)) doc.edges = body.edges;
        doc.mtime += 1;
      }
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime, cells: doc.cells, edges: doc.edges } });
      return;
    }
    if (path === `/api/v1/wiki/entries/${ENTRY.id}/canvas`) {
      await route.fulfill({ json: { id: ENTRY.id, mtime: doc.mtime } });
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

  await page.goto(origin);
  // Open Wiki sidebar & entry
  await page.getByRole('button', { name: /知识库|Wiki/i }).first().click();
  await page.getByText(ENTRY.title, { exact: true }).first().click();

  const agentNode = page.locator('[data-cell-kind="agent"]').first();
  await agentNode.waitFor({ state: 'visible' });

  // 1. Verify centered unbound empty state
  const emptyState = agentNode.locator('[data-agent-cell-empty]');
  await emptyState.waitFor({ state: 'visible' });
  const nodeBox = await agentNode.boundingBox();
  const emptyBox = await emptyState.boundingBox();
  assert.ok(nodeBox && emptyBox, 'empty state and node have layout boxes');
  assert.ok(emptyBox.height >= nodeBox.height * 0.75, `empty state fills card vertically (${emptyBox.height} vs ${nodeBox.height})`);
  if (screenshotDir) {
    await agentNode.screenshot({ path: join(screenshotDir, '01-empty-state.png') });
  }

  // 2. Double-click to open unified Select / Create panel
  await agentNode.dblclick();
  const picker = agentNode.locator('[data-agent-cell-picker]');
  await picker.waitFor({ state: 'visible' });
  const pickerBox = await picker.boundingBox();
  const listBox = await picker.locator('[data-slot="command-list"]').boundingBox();
  assert.ok(pickerBox && listBox, 'picker and command list have layout boxes');
  assert.ok(pickerBox.height >= nodeBox.height * 0.85, `picker fills card vertically (${pickerBox.height} vs ${nodeBox.height})`);
  assert.ok(listBox.height >= 300, `command list expands beyond old 240px cap (got ${listBox.height}px)`);

  // Verify both Running and Stored groups are visible with metadata
  await picker.getByText('运行中（1）').waitFor({ state: 'visible' });
  await picker.getByText('已存储（7）').waitFor({ state: 'visible' });
  if (screenshotDir) {
    await agentNode.screenshot({ path: join(screenshotDir, '02-select-existing.png') });
  }

  // 3. Test quick-create from non-matching search
  const searchInput = picker.locator('[data-slot="command-input"]');
  await searchInput.fill('paper reviewer');
  await picker.getByText('没有匹配的 Agent').waitFor({ state: 'visible' });
  const quickCreateBtn = picker.getByRole('button', { name: /新建「paper_reviewer」/ }).first();
  await quickCreateBtn.click();

  // Verify Create tab opened with sanitized name pre-filled
  const creator = agentNode.locator('[data-agent-cell-creator]');
  await creator.waitFor({ state: 'visible' });
  const nameInput = creator.locator('#agent-cell-name-input');
  assert.equal(await nameInput.inputValue(), 'paper_reviewer', 'quick create pre-fills sanitized name');

  // Verify duplicate path warning appears when entering an existing name
  await nameInput.fill('la_tutor');
  await creator.getByText('/root/la_tutor 已存在。').waitFor({ state: 'visible' });
  await creator.getByRole('button', { name: '直接引用' }).waitFor({ state: 'visible' });

  // Fill a fresh name
  await nameInput.fill('paper_reviewer');
  if (screenshotDir) {
    await agentNode.screenshot({ path: join(screenshotDir, '03-create-new.png') });
  }

  // Submit creation and verify POST /agents (unified template — no profile)
  // + automatic binding into the cell
  await creator.getByRole('button', { name: '创建并绑定' }).click();
  await agentNode.locator('[data-agent-cell="/root/paper_reviewer"]').waitFor({ state: 'visible' });
  assert.equal(spawnRequests.length, 1, 'spawn request sent once');
  assert.deepEqual(spawnRequests[0], {
    name: 'paper_reviewer',
    parent_path: '/root',
    model_spec: null,
  });

  // 4. Click "切换 Agent" on the bound cell and verify current badge + full height
  await agentNode.getByRole('button', { name: '切换 Agent' }).click();
  await picker.waitFor({ state: 'visible' });
  await picker.getByText('当前').waitFor({ state: 'visible' });
  if (screenshotDir) {
    await agentNode.screenshot({ path: join(screenshotDir, '04-switch-bound.png') });
  }

  // Switch to an existing stored agent
  await picker.locator('[data-slot="command-item"]').filter({ hasText: 'web_reader' }).click();
  await agentNode.locator('[data-agent-cell="/root/la_tutor/web_reader"]').waitFor({ state: 'visible' });

  // Escape closes picker cleanly when switching
  await agentNode.getByRole('button', { name: '切换 Agent' }).click();
  await picker.waitFor({ state: 'visible' });
  await picker.locator('[data-slot="command-input"]').press('Escape');
  await picker.waitFor({ state: 'detached' });

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('wiki-agent-cell test passed');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

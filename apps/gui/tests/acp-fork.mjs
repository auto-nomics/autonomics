// ACP fork UI test: fork a finished assistant response, verify the request,
// the new tab, and the "Forked from" divider linking back to the source.
// Run with: node tests/acp-fork.mjs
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
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error('PAGE ERROR', e.stack);
  });
  await page.addInitScript(() => localStorage.setItem('autonomics.lang', 'en'));

  const now = Date.now();
  const harness = {
    id: 'harness-1',
    name: 'Fork Harness',
    preset: null,
    command: 'mock-acp',
    args: [],
    env: {},
    env_remove: [],
    default_cwd: null,
    auth_method: null,
    permission_mode: 'ask',
    attach_mcp: false,
    mcp_access: 'read_only',
    enabled: true,
    created_at: now,
    updated_at: now,
  };
  const parentEvents = [
    { seq: 1, session_id: 's1', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Question' }, created_at: now },
    { seq: 2, session_id: 's1', turn_id: 't1', kind: 'assistant_message', payload: { text: 'First reply' }, created_at: now },
    { seq: 3, session_id: 's1', turn_id: 't1', kind: 'turn_end', payload: { stop_reason: 'end_turn' }, created_at: now },
    { seq: 4, session_id: 's1', turn_id: 't2', kind: 'user_prompt', payload: { text: 'Another question' }, created_at: now },
    { seq: 5, session_id: 's1', turn_id: 't2', kind: 'assistant_message', payload: { text: 'Second reply' }, created_at: now },
    { seq: 6, session_id: 's1', turn_id: 't2', kind: 'turn_end', payload: { stop_reason: 'end_turn' }, created_at: now },
  ];
  const workspace = {
    id: 'ws-1',
    name: 'Fork study',
    slug: 'Fork-study',
    kind: 'managed',
    root_path: '/tmp/fork-study',
    parent_workspace_id: null,
    git_branch: null,
    base_branch: null,
    mounts: [],
    default_harness_id: null,
    permission_mode: 'ask',
    mcp_access: 'read_only',
    standing_instructions: null,
    wiki_entry_id: null,
    tags: [],
    pinned: false,
    archived: false,
    created_by_agent: null,
    created_at: now,
    updated_at: now,
    session_count: 2,
  };
  const parentSummary = {
    id: 's1',
    harness_id: 'harness-1',
    harness_name: 'Fork Harness',
    title: 'Alpha',
    cwd: '/tmp/fork-study',
    additional_dirs: [],
    workspace_id: 'ws-1',
    external_session_id: 'ext-1',
    permission_mode: 'ask',
    attach_mcp: false,
    mcp_access: 'read_only',
    mcp_attached: false,
    status: 'idle',
    live: false,
    pending_permissions_count: 0,
    last_error: null,
    created_at: now,
    updated_at: now,
  };
  const parentDetail = {
    ...parentSummary,
    agent_info: { name: 'mock-acp', version: '1.0' },
    capabilities: { load_session: false, resume_session: false, close_session: true, fork_session: false, additional_directories: false, prompt_image: false, prompt_embedded_context: false, mcp_http: false, mcp_sse: false },
    config_options: [],
    modes: null,
    models: null,
    available_commands: [],
    plan: [],
    usage: null,
    pending_permissions: [],
    queued_prompts: [],
    stderr: [],
    events: parentEvents,
  };
  const details = { s1: parentDetail };
  const sessions = [parentSummary];
  const calls = [];

  const forkRequests = [];
  await page.route(`${origin}/api/session`, (r) => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace('/api/v1', '');
    const method = req.method();
    if (path === '/events') return;
    if (path === '/state') {
      return route.fulfill({ json: {
        last_seq: 0, agents: [], contexts: {},
        display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
        model_catalog: { providers: [], models: [], groups: [], active_model: null },
      } });
    }
    if (path === '/model-config') return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
    if (path === '/embedding-config') return route.fulfill({ json: { enabled: false, base_url: 'http://127.0.0.1:11434', model: 'qwen3-embedding:0.6b', batch_size: 32, timeout_secs: 30 } });
    if (path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/gateway/status') return route.fulfill({ json: { running: true } });
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 } });
    if (path === '/acp/presets') return route.fulfill({ json: [] });
    if (path === '/acp/registry') return route.fulfill({ json: [] });
    if (path === '/acp/harnesses') return route.fulfill({ json: [harness] });
    if (path === '/acp/usage') {
      return route.fulfill({ json: {
        providers: {}, credentials: {}, refreshing: false,
        preferences: { enabled_providers: {}, pinned_providers: [], percentage_display: 'used', status_bar_mode: 'off', status_bar_windows: {}, poll_interval_secs: 60 },
      } });
    }
    if (path === '/acp/workspaces' && method === 'GET') return route.fulfill({ json: [workspace] });
    if (path === '/acp/sessions' && method === 'GET') return route.fulfill({ json: sessions });
    if (path === '/acp/sessions/s1' && method === 'GET') return route.fulfill({ json: details.s1 });
    if (path === '/acp/sessions/s2' && method === 'GET') return route.fulfill({ json: details.s2 });
    if (path === '/acp/sessions/s1/fork' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      const throughSeq = Number(body.through_seq);
      const events = parentEvents
        .filter((event) => event.seq <= 3)
        .map((event) => ({ ...event, session_id: 's2' }));
      const summary = {
        ...parentSummary,
        id: 's2',
        updated_at: now + 1,
        forked_from: {
          session_id: 's1',
          through_seq: 3,
          kind: 'portable',
          source_name: 'Alpha',
          source_forked: false,
          source_missing: false,
        },
      };
      details.s2 = { ...parentDetail, ...summary, events };
      sessions.push(summary);
      forkRequests.push({ body, throughSeq });
      return route.fulfill({ status: 200, json: details.s2 });
    }
    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  const rail = page.locator('nav').first();
  await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  // The Workspaces tab opens first; the sessions are in their own tab.
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.getByRole('listitem', { name: /Alpha/ }).first().click();

  const parentPane = page.locator('[data-acp-session="s1"]');
  await parentPane.getByText('First reply', { exact: true }).waitFor();

  // Hover the first assistant response and fork it.
  const firstReply = parentPane.getByText('First reply', { exact: true });
  await firstReply.hover();
  const forkButton = firstReply
    .locator('xpath=ancestor::div[contains(@class,"group")][1]')
    .getByRole('button', { name: 'Fork from this response', exact: true });
  await forkButton.waitFor();
  await forkButton.click();

  for (let attempt = 0; attempt < 100 && forkRequests.length === 0; attempt++) await page.waitForTimeout(50);
  assert.equal(forkRequests.length, 1, 'one POST to /acp/sessions/s1/fork');
  assert.equal(calls[0].path, '/acp/sessions/s1/fork');
  assert.deepEqual(calls[0].body, { through_seq: 2, through_turn_id: 't1' });

  // The forked chat opens in a tab of its own with only the copied turn and a divider to the source.
  const childPane = page.locator('[data-acp-session="s2"]');
  await childPane.waitFor();
  await childPane.getByText('Question', { exact: true }).waitFor();
  await childPane.getByText('First reply', { exact: true }).waitFor();
  assert.equal(await childPane.getByText('Second reply', { exact: true }).count(), 0, 'later turn is not copied');
  const divider = childPane.locator('[data-forked-from="s1"]');
  await divider.waitFor();
  await divider.getByText('Forked from', { exact: true }).waitFor();
  await divider.getByText('Alpha', { exact: true }).waitFor();

  // Both chats stay listed under their workspace after the fork and after opening them.
  const railAgain = page.locator('nav').first();
  const visibleTab = (id) => page.locator(`[data-acp-sidebar-tab="${id}"]:visible`);
  if (await visibleTab('workspaces').count() === 0) {
    await railAgain.getByRole('button', { name: 'External ACP', exact: true }).click();
  }
  await visibleTab('workspaces').click();
  const tree = page.locator('[data-testid="acp-workspace-tree"]:visible');
  await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s1"]').waitFor();
  await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s2"]').waitFor();

  // Clicking the divider opens the source chat again, and both links survive.
  if (!(await childPane.isVisible())) {
    await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s2"]').click();
    await childPane.waitFor();
  }
  await divider.getByRole('button').click();
  await page.locator('[data-acp-session="s1"]:visible').waitFor();
  if (await visibleTab('workspaces').count() === 0) {
    await railAgain.getByRole('button', { name: 'External ACP', exact: true }).click();
  }
  await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s1"]').waitFor();
  await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s2"]').waitFor();

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-fork.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

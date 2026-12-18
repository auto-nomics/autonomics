// ACP harness hand-off UI test: the per-message "Hand off from here" button
// beside copy / branch / fork starts a new chat on another harness through a
// finished response, or through the response before a user message.
// Run with: node tests/acp-handoff.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1457';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1457', '--strictPort', '--bypass-lock'],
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
  const harness = (id, name, preset) => ({
    id, name, preset, command: 'mock-acp', args: [], env: {}, env_remove: [],
    default_cwd: null, auth_method: null, permission_mode: 'ask', attach_mcp: false,
    mcp_access: 'read_only', enabled: true, created_at: now, updated_at: now,
  });
  const alpha = harness('harness-1', 'Alpha', 'claude');
  const beta = harness('harness-2', 'Beta', 'codex');
  const baseEvents = [
    { seq: 1, session_id: 's1', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Plan the study' }, created_at: now },
    { seq: 2, session_id: 's1', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Here is the plan' }, created_at: now },
    { seq: 3, session_id: 's1', turn_id: 't1', kind: 'turn_end', payload: { stop_reason: 'end_turn' }, created_at: now },
    { seq: 4, session_id: 's1', turn_id: 't2', kind: 'user_prompt', payload: { text: 'What about validation?' }, created_at: now },
    { seq: 5, session_id: 's1', turn_id: 't2', kind: 'assistant_message', payload: { text: 'Validate in MESA' }, created_at: now },
    { seq: 6, session_id: 's1', turn_id: 't2', kind: 'turn_end', payload: { stop_reason: 'end_turn' }, created_at: now },
  ];
  const summary = {
    id: 's1', harness_id: alpha.id, harness_name: alpha.name, title: 'Handoff chat',
    cwd: '/tmp/handoff-study', additional_dirs: [], external_session_id: 'ext-alpha',
    permission_mode: 'ask', attach_mcp: false, mcp_access: 'read_only', mcp_attached: false,
    status: 'idle', live: false, pending_permissions_count: 0, last_error: null,
    created_at: now, updated_at: now,
  };
  const detail = {
    ...summary,
    agent_info: { name: 'mock-acp', version: '1.0' },
    capabilities: { load_session: false, resume_session: true, close_session: true, fork_session: false, additional_directories: false, prompt_image: false, prompt_embedded_context: false, mcp_http: false, mcp_sse: false },
    config_options: [], modes: null, models: null, available_commands: [], plan: [], usage: null,
    pending_permissions: [], queued_prompts: [], stderr: [], events: baseEvents,
  };
  let current = detail;
  const sessions = [summary];
  const calls = [];
  const handed = [];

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
    if (path === '/acp/harnesses') return route.fulfill({ json: [alpha, beta] });
    if (path === '/acp/usage') {
      return route.fulfill({ json: {
        providers: {}, credentials: {}, refreshing: false,
        preferences: { enabled_providers: {}, pinned_providers: [], percentage_display: 'used', status_bar_mode: 'off', status_bar_windows: {}, poll_interval_secs: 60 },
      } });
    }
    if (path === '/acp/sessions' && method === 'GET') return route.fulfill({ json: sessions });
    if (path === '/acp/sessions/s1' && method === 'GET') return route.fulfill({ json: current });
    if (/^\/acp\/sessions\/handed-\d+$/.test(path) && method === 'GET') {
      return route.fulfill({ json: handed.find((item) => item.id === path.split('/').pop()) });
    }
    if (path === '/acp/sessions/s1/handoff' && method === 'POST') {
      // Mirror the backend: a new chat on the target harness with the transcript through the point.
      const body = req.postDataJSON();
      const throughSeq = body.through_seq ?? baseEvents.filter((e) => e.turn_id === body.through_turn_id).at(-1).seq;
      const to = body.harness_id === alpha.id ? alpha : beta;
      const id = `handed-${calls.length + 1}`;
      calls.push({ path, body });
      const chat = {
        ...detail,
        id, harness_id: to.id, harness_name: to.name, external_session_id: null,
        updated_at: now + calls.length,
        forked_from: { session_id: 's1', through_seq: throughSeq, kind: 'portable', source_name: 'Handoff chat', source_forked: false, source_missing: false },
        handoff: { from_harness_id: current.harness_id, from_harness_name: current.harness_name, switched_at: now, switch_seq: throughSeq + 1, context_pending: true },
        events: baseEvents.filter((e) => e.seq <= throughSeq).map((e) => ({ ...e, session_id: id })),
      };
      handed.push(chat);
      sessions.push({ ...summary, id, harness_id: to.id, harness_name: to.name, forked_from: chat.forked_from, handoff: chat.handoff, updated_at: now + calls.length });
      return route.fulfill({ status: 200, json: chat });
    }
    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  const rail = page.locator('nav').first();
  await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.getByRole('listitem', { name: /Handoff chat/ }).first().click();

  const pane = page.locator('[data-acp-session="s1"]');
  await pane.getByText('Here is the plan', { exact: true }).waitFor();

  const chat = pane;
  await chat.getByText('Validate in MESA', { exact: true }).waitFor();
  const handOffButton = (text) => chat
    .getByText(text, { exact: true })
    .locator('xpath=ancestor::div[contains(@class,"group")][1]')
    .getByRole('button', { name: 'Hand off from here', exact: true });

  // The header badge is a plain label again; hand-off lives in the message row.
  assert.equal(await pane.locator('[data-acp-harness-badge]').evaluate((el) => el.tagName), 'SPAN');

  // The first message has nothing before it to hand over, so it has no button.
  await chat.getByText('Plan the study', { exact: true }).hover();
  await chat.getByText('Plan the study', { exact: true })
    .locator('xpath=ancestor::div[contains(@class,"group")][1]')
    .getByRole('button', { name: 'Copy message', exact: true }).waitFor();
  assert.equal(await handOffButton('Plan the study').count(), 0);

  // A finished assistant response hands off through itself, beside copy / branch / fork.
  await chat.getByText('Here is the plan', { exact: true }).hover();
  const fromReply = handOffButton('Here is the plan');
  await fromReply.waitFor();
  const row = fromReply.first().locator('xpath=ancestor::div[contains(@class,"mt-0.5")][1]');
  // The row starts with copy and ends with hand-off, whatever of branch / fork
  // the message also offers.
  const labels = await row.locator('button').evaluateAll((buttons) =>
    buttons.map((button) => button.getAttribute('aria-label')),
  );
  assert.ok(labels[0].startsWith('Copy'), labels.join(', '));
  assert.equal(labels.at(-1), 'Hand off from here');
  assert.ok(labels.length >= 2);

  await fromReply.click();
  const menu = page.locator('[data-acp-handoff-menu]');
  await menu.waitFor();
  assert.equal(await menu.locator('[data-acp-handoff-to="harness-2"]').count(), 1, 'Beta can be picked');
  assert.equal(await menu.locator('[data-acp-handoff-to="harness-1"]').count(), 0, 'the current harness is not offered');
  await menu.locator('[data-acp-handoff-to="harness-2"]').click();
  for (let attempt = 0; attempt < 100 && calls.length === 0; attempt++) await page.waitForTimeout(50);
  assert.deepEqual(calls[0].body, { harness_id: 'harness-2', through_seq: 2 });

  // The new chat opens on Beta with the transcript through that response; the source stays.
  const handedPane = page.locator('[data-acp-session="handed-1"]');
  await handedPane.waitFor();
  await handedPane.getByText('Here is the plan', { exact: true }).waitFor();
  assert.equal(await handedPane.getByText('What about validation?', { exact: true }).count(), 0, 'later turn is not carried');
  await handedPane.locator('[data-forked-from="s1"]').waitFor();
  // The source chat is one click away through the divider.
  await handedPane.locator('[data-forked-from="s1"]').getByRole('button').click();
  await page.locator('[data-acp-session="s1"]:visible').waitFor();
  await chat.getByText('Validate in MESA', { exact: true }).waitFor();

  // A user message hands off through the finished response before it.
  await chat.getByText('What about validation?', { exact: true }).hover();
  const fromQuestion = handOffButton('What about validation?');
  await fromQuestion.waitFor();
  await fromQuestion.click();
  await menu.locator('[data-acp-handoff-to="harness-2"]').click();
  for (let attempt = 0; attempt < 100 && calls.length < 2; attempt++) await page.waitForTimeout(50);
  assert.deepEqual(calls[1].body, { harness_id: 'harness-2', through_turn_id: 't1' });

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-handoff.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

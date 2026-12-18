// ACP harness hand-off UI test: hand a chat with history to another harness,
// verify the request, the "switched" divider, the pending-context notice, and
// that handing back before sending resumes the original session.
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
    if (path === '/acp/sessions/s1/handoff' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ path, body });
      const from = current.harness_id === alpha.id ? alpha : beta;
      const to = body.harness_id === alpha.id ? alpha : beta;
      // Handing back before any prompt resumes the original native session.
      const restored = current.handoff && current.handoff.from_harness_id === to.id;
      const seq = current.events[current.events.length - 1].seq + 1;
      const divider = {
        seq, session_id: 's1', turn_id: null, kind: 'harness_switched', created_at: now + seq,
        payload: { from_harness_id: from.id, from_harness_name: from.name, to_harness_id: to.id, to_harness_name: to.name, restored },
      };
      current = {
        ...current,
        harness_id: to.id,
        harness_name: to.name,
        external_session_id: restored ? current.handoff.external_session_id : null,
        handoff: restored ? null : {
          from_harness_id: from.id, from_harness_name: from.name,
          external_session_id: current.external_session_id,
          switched_at: now + seq, switch_seq: seq, context_pending: true,
        },
        events: [...current.events, divider],
      };
      return route.fulfill({ status: 200, json: current });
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

  // No switch yet: no divider, no pending notice.
  assert.equal(await pane.locator('[data-harness-switch]').count(), 0);
  assert.equal(await pane.locator('[data-acp-handoff-pending]').count(), 0);

  // The harness badge opens the hand-off menu, which lists every other harness.
  const badge = pane.locator('[data-acp-harness-badge]');
  await badge.getByText('Alpha', { exact: true }).waitFor();
  await badge.click();
  const menu = page.locator('[data-acp-handoff-menu]');
  await menu.waitFor();
  assert.equal(await menu.locator('[data-acp-handoff-to="harness-2"]').count(), 1, 'Beta can be picked');
  assert.equal(await menu.locator('[data-acp-handoff-to="harness-1"]').count(), 0, 'the current harness is not offered');

  await menu.locator('[data-acp-handoff-to="harness-2"]').click();
  for (let attempt = 0; attempt < 100 && calls.length === 0; attempt++) await page.waitForTimeout(50);
  assert.equal(calls.length, 1, 'one POST to /acp/sessions/s1/handoff');
  assert.deepEqual(calls[0].body, { harness_id: 'harness-2' });

  // The same chat now runs on Beta: a divider marks the switch, the transcript
  // stays, and the next message is flagged to carry the context over.
  const divider = pane.locator('[data-harness-switch]');
  await divider.waitFor();
  await divider.getByText('Alpha', { exact: true }).waitFor();
  await divider.getByText('Beta', { exact: true }).waitFor();
  await pane.getByText('Plan the study', { exact: true }).waitFor();
  await pane.getByText('Here is the plan', { exact: true }).waitFor();
  await badge.getByText('Beta', { exact: true }).waitFor();
  const pending = pane.locator('[data-acp-handoff-pending]');
  await pending.waitFor();
  assert.match(await pending.innerText(), /Context will be handed to Beta on your next message/);
  assert.equal(await pane.locator('[data-acp-session="s2"]').count(), 0, 'no new tab: the chat keeps its identity');

  // Hand back before sending: the original session resumes and nothing is pending.
  await badge.click();
  await menu.locator('[data-acp-handoff-to="harness-1"]').click();
  for (let attempt = 0; attempt < 100 && calls.length < 2; attempt++) await page.waitForTimeout(50);
  assert.deepEqual(calls[1].body, { harness_id: 'harness-1' });
  await badge.getByText('Alpha', { exact: true }).waitFor();
  assert.equal(await pane.locator('[data-harness-switch]').count(), 2, 'each switch has its own divider');
  assert.equal(await pane.locator('[data-acp-handoff-pending]').count(), 0);
  assert.equal(await pane.locator('[data-acp-handoff-menu]').count(), 0, 'menu closed after picking');

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-handoff.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

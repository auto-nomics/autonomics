// End-to-end Playwright test verifying live ACP streaming over SSE:
//   1. `thought_chunk` renders live reasoning before the turn finishes.
//   2. `message_chunk` deltas stream incrementally into the transcript with
//      `.md-streaming` active before any persisted `assistant_message` event.
//   3. `session_event` + `turn_finished` transitions cleanly to persisted
//      messages with zero duplication.
// Run with: node tests/acp-streaming.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14398;
const VITE_PORT = 1449;
const origin = `http://127.0.0.1:${VITE_PORT}`;

const snapshot = {
  last_seq: 0,
  agents: [],
  contexts: {},
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};

const sessionSummary = {
  id: 'sess-stream',
  harness_id: 'h-fh',
  harness_name: 'Freehand',
  title: 'Streaming Check',
  cwd: '/workspace',
  additional_dirs: [],
  external_session_id: 'fh-1',
  permission_mode: 'ask',
  attach_mcp: true,
  mcp_attached: false,
  status: 'idle',
  live: true,
  pending_permissions_count: 0,
  last_error: null,
  created_at: 1700000000,
  updated_at: 1700000000,
};

const sessionDetail = {
  ...sessionSummary,
  agent_info: { name: 'freehand', title: 'Freehand', version: '0.1.5' },
  capabilities: { load_session: true, mcp_http: true },
  config_options: [
    {
      id: 'model',
      name: 'Model',
      category: 'model',
      current_value: 'glm-5.4',
      options: [{ value: 'glm-5.4', name: 'glm-5.4' }],
    },
  ],
  modes: null,
  models: {
    current_model_id: 'glm-5.4',
    available_models: [{ model_id: 'glm-5.4', name: 'glm-5.4' }],
  },
  available_commands: [],
  plan: [],
  usage: null,
  pending_permissions: [],
  stderr: [],
  events: [
    { seq: 1, session_id: 'sess-stream', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Stream a reply' }, created_at: 1700000001 },
  ],
};

let pushFrame = null;
let answer = null;
const buffered = [];
const sendFrame = (frame) => {
  if (pushFrame) pushFrame(frame);
  else buffered.push(frame);
};

const mock = http.createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body) => {
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/acp/workspaces') return json([]);
  if (path === '/api/v1/acp/presets') return json([]);
  if (path === '/api/v1/acp/harnesses') {
    return json([
      {
        id: 'h-fh',
        name: 'Freehand',
        preset: 'freehand',
        command: 'freehand',
        args: ['acp'],
        env: {},
        env_remove: [],
        default_cwd: '/workspace',
        auth_method: null,
        permission_mode: 'ask',
        attach_mcp: true,
        enabled: true,
        created_at: 1700000000,
        updated_at: 1700000000,
      },
    ]);
  }
  if (path === '/api/v1/acp/sessions') return json([sessionSummary]);
  if (path === '/api/v1/acp/sessions/sess-stream') return json(sessionDetail);
  if (path === '/api/v1/acp/sessions/sess-stream/mcp') return json({ servers: [], running: true, restart_recommended: false });
  if (path === '/api/v1/acp/sessions/sess-stream/permissions/ask-1' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      answer = JSON.parse(body);
      sendFrame({ id: 16, event: 'acp', data: { kind: 'question_resolved', session_id: 'sess-stream', request_id: 'ask-1' } });
      res.writeHead(204);
      res.end();
    });
    return;
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    pushFrame = (frame) => res.write(`id: ${frame.id}\nevent: ${frame.event}\ndata: ${JSON.stringify(frame.data)}\n\n`);
    while (buffered.length) pushFrame(buffered.shift());
    req.on('close', () => { pushFrame = null; });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', String(VITE_PORT), '--strictPort', '--bypass-lock'],
  {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
  },
);

let output = '';
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });

let browser;
try {
  mock.listen(MOCK_PORT, '127.0.0.1');
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 200) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  const executablePath =
    process.env.PDF_TEST_CHROMIUM ||
    (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'en');
  });

  await page.goto(origin);
  await page.getByRole('button', { name: 'External ACP', exact: true }).click();
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.getByText('Streaming Check').first().click();

  const sessionView = page.locator('[data-acp-session="sess-stream"]');
  await sessionView.getByText('Stream a reply').waitFor({ state: 'visible' });
  await page.waitForTimeout(200);
  assert.notEqual(pushFrame, null, 'SSE connection must be established');

  // 1. Live thought_chunk renders immediately while turn is running.
  sendFrame({
    id: 1,
    event: 'acp',
    data: { kind: 'session_updated', session: { ...sessionSummary, status: 'running' } },
  });
  sendFrame({
    id: 2,
    event: 'acp',
    data: { kind: 'thought_chunk', session_id: 'sess-stream', turn_id: 't1', text: 'Planning streaming steps...' },
  });
  await sessionView.getByText('Planning streaming steps...').waitFor({ state: 'visible' });

  // 2. Live message_chunk deltas stream incrementally with `.md-streaming`.
  sendFrame({
    id: 3,
    event: 'acp',
    data: { kind: 'message_chunk', session_id: 'sess-stream', turn_id: 't1', text: 'Hello ' },
  });
  await sessionView.locator('.md-streaming').getByText('Hello').waitFor({ state: 'visible' });

  sendFrame({
    id: 4,
    event: 'acp',
    data: { kind: 'message_chunk', session_id: 'sess-stream', turn_id: 't1', text: 'streaming world!' },
  });
  await sessionView.locator('.md-streaming').getByText('Hello streaming world!').waitFor({ state: 'visible' });

  // 3. Persisted session_event + turn_finished replaces streaming row cleanly without duplicates.
  sendFrame({
    id: 5,
    event: 'acp',
    data: {
      kind: 'session_event',
      session_id: 'sess-stream',
      event: { seq: 2, session_id: 'sess-stream', turn_id: 't1', kind: 'thought', payload: { text: 'Planning streaming steps...' }, created_at: 1700000002 },
    },
  });
  sendFrame({
    id: 6,
    event: 'acp',
    data: {
      kind: 'session_event',
      session_id: 'sess-stream',
      event: { seq: 3, session_id: 'sess-stream', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Hello streaming world!' }, created_at: 1700000003 },
    },
  });
  sendFrame({
    id: 7,
    event: 'acp',
    data: { kind: 'turn_finished', session_id: 'sess-stream', turn_id: 't1', stop_reason: 'end_turn', error: null },
  });
  sendFrame({
    id: 8,
    event: 'acp',
    data: { kind: 'session_updated', session: { ...sessionSummary, status: 'idle' } },
  });

  await sessionView.locator('.md-streaming').waitFor({ state: 'detached' });
  assert.equal(
    await sessionView.getByText('Hello streaming world!').count(),
    1,
    'persisted assistant message must appear exactly once after streaming finishes',
  );
  assert.equal(
    await sessionView.getByText('Planning streaming steps...').count(),
    1,
    'persisted thought must appear exactly once after streaming finishes',
  );

  // 4. A stray chunk without a turn_id while idle must not resurrect streaming
  //    or leave the composer stuck showing both Send and Cancel buttons.
  const composer = sessionView.getByRole('textbox');
  sendFrame({
    id: 9,
    event: 'acp',
    data: { kind: 'message_chunk', session_id: 'sess-stream', turn_id: '', text: 'Stale replay chunk' },
  });
  await composer.fill('Follow-up while idle');
  await page.waitForTimeout(150);
  assert.equal(
    await sessionView.locator('.md-streaming').count(),
    0,
    'idle session must ignore turn-less replay chunks',
  );
  assert.equal(
    await sessionView.getByRole('button', { name: 'Cancel' }).count(),
    0,
    'idle composer must not show a stuck cancel button alongside send',
  );
  assert.equal(
    await sessionView.getByRole('button', { name: 'Send' }).count(),
    1,
    'idle composer must show only a single send button',
  );

  // 5. Transitioning to idle via session_updated clears any lingering stream
  //    even if turn_finished was missed (e.g. reconnect / stopped process).
  sendFrame({
    id: 10,
    event: 'acp',
    data: { kind: 'session_updated', session: { ...sessionSummary, status: 'running' } },
  });
  sendFrame({
    id: 11,
    event: 'acp',
    data: { kind: 'message_chunk', session_id: 'sess-stream', turn_id: 't2', text: 'Interrupted stream' },
  });
  await sessionView.locator('.md-streaming').getByText('Interrupted stream').waitFor({ state: 'visible' });
  sendFrame({
    id: 12,
    event: 'acp',
    data: { kind: 'session_updated', session: { ...sessionSummary, status: 'idle' } },
  });
  await sessionView.locator('.md-streaming').waitFor({ state: 'detached' });
  assert.equal(
    await sessionView.getByRole('button', { name: 'Cancel' }).count(),
    0,
    'session_updated(idle) must clear streaming and remove the cancel button',
  );

  // The harness suggestion fills the editor via Tab, without submitting a prompt.
  sendFrame({
    id: 13, event: 'acp',
    data: { kind: 'prompt_suggestion_updated', session_id: 'sess-stream', suggestion: 'Summarize the checks' },
  });
  assert.equal(await composer.textContent(), 'Follow-up while idle');
  await composer.fill('');
  await sessionView.getByRole('button', { name: 'Use suggestion' }).waitFor();
  await composer.press('Tab');
  assert.equal(await composer.textContent(), 'Summarize the checks');

  // A subagent can ask a typed question beside the draft while the root is idle.
  sendFrame({
    id: 14, event: 'acp',
    data: { kind: 'session_updated', session: { ...sessionSummary, status: 'idle' } },
  });
  sendFrame({
    id: 15, event: 'acp',
    data: {
      kind: 'permission_requested', session_id: 'sess-stream',
      permission: {
        request_id: 'ask-1', session_id: 'sess-stream', question_source: 'Test runner', title: 'Which checks should I run?',
        locations: [], options: [], kind: 'question', created_at: 1700000003,
        question: { fields: [
          { key: 'checks', label: 'Checks', kind: 'array', choices: [{ value: 'unit', label: 'Unit tests' }], required: true, min_items: 1 },
          { key: 'notes', label: 'Notes', kind: 'string', choices: [], required: false },
        ] },
      },
    },
  });
  const question = sessionView.getByRole('region', { name: 'Agent question' });
  const reply = question.getByRole('button', { name: 'Reply' });
  await reply.waitFor();
  await question.getByText("Subagent Test runner", { exact: true }).waitFor();
  assert.equal(await reply.isDisabled(), true);
  await question.getByRole('checkbox', { name: 'Unit tests' }).check();
  await question.getByRole('textbox', { name: 'Notes' }).fill('Keep the draft');
  await reply.click();
  await question.waitFor({ state: 'detached' });
  assert.deepEqual(answer, { outcome: 'answered', content: { checks: ['unit'], notes: 'Keep the draft' } });
  assert.equal(await sessionView.locator('[data-composer-input]').textContent(), 'Summarize the checks');

  assert.equal(errors.length, 0, `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-streaming.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
  mock.close();
}

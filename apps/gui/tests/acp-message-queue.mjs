// End-to-end Playwright test verifying ACP message queueing while a turn is active:
//   1. While an ACP turn is running/streaming, typing a follow-up switches the
//      primary action from Cancel to Send. Click and Ctrl+Enter both submit.
//   2. Submitted prompts show in `QueuedMessages` ("发送中…" -> "已排队 · 等待 Agent 接收")
//      above the composer, matching built-in agent behavior.
//   3. As each turn completes and `queue_updated` + `user_prompt` SSE frames arrive,
//      queued messages drain in FIFO order into the transcript.
//   4. A failed queued prompt is removed from the queue and restores the draft.
// Run with: node tests/acp-message-queue.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14396;
const VITE_PORT = 1448;
const origin = `http://127.0.0.1:${VITE_PORT}`;

const snapshot = {
  last_seq: 0,
  agents: [],
  contexts: {},
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};

const sessionSummary = {
  id: 'sess-queue',
  harness_id: 'h-fh',
  harness_name: 'Freehand',
  title: 'Queue Check',
  cwd: '/workspace',
  additional_dirs: [],
  external_session_id: 'fh-q1',
  permission_mode: 'ask',
  attach_mcp: true,
  mcp_attached: false,
  status: 'running',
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
  config_options: [],
  modes: null,
  models: null,
  available_commands: [],
  plan: [],
  usage: null,
  pending_permissions: [],
  queued_prompts: [],
  stderr: [],
  events: [
    { seq: 1, session_id: 'sess-queue', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Initial running prompt' }, created_at: 1700000001 },
  ],
};

let pushFrame = null;
const buffered = [];
let nextFrameId = 1;
const sendFrame = (frame) => {
  const stamped = { ...frame, id: frame.id ?? nextFrameId++ };
  if (pushFrame) pushFrame(stamped);
  else buffered.push(stamped);
};

let releasePrompt = null;
let failNextPrompt = false;
let nextTurnSeq = 2;
const receivedPrompts = [];

const mock = http.createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body, status = 200) => {
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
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
  if (path === '/api/v1/acp/sessions/sess-queue') return json(sessionDetail);
  if (path === '/api/v1/acp/sessions/sess-queue/mcp') {
    return json({ servers: [], running: true, restart_recommended: false });
  }
  if (path === '/api/v1/acp/sessions/sess-queue/prompt' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      const parsed = JSON.parse(body || '{}');
      if (failNextPrompt) {
        failNextPrompt = false;
        return json({ error: 'Queue send failed for test' }, 500);
      }
      const turnId = `t${nextTurnSeq++}`;
      receivedPrompts.push({ turnId, text: parsed.text });
      const complete = () => {
        sessionDetail.queued_prompts.push({ id: turnId, text: parsed.text, created_at: Date.now() });
        sendFrame({
          event: 'acp',
          data: {
            kind: 'queue_updated',
            session_id: 'sess-queue',
            queued_prompts: [...sessionDetail.queued_prompts],
          },
        });
        json({ turn_id: turnId, queued: true }, 202);
      };
      if (releasePrompt === 'hold') {
        releasePrompt = complete;
      } else {
        complete();
      }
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
  json({ error: 'not mocked' }, 404);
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
  await new Promise((resolve) => mock.listen(MOCK_PORT, '127.0.0.1', resolve));
  for (let attempt = 0; ; attempt += 1) {
    if (server.exitCode !== null || attempt > 120) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  const executablePath =
    process.env.PDF_TEST_CHROMIUM ||
    (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  // Open the running ACP session from the sidebar.
  await page.locator('nav').first().getByRole('button', { name: '外部 ACP', exact: true }).click();
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.getByText('Queue Check').first().click();

  const sessionPane = page.locator('[data-acp-session="sess-queue"]');
  await sessionPane.waitFor({ state: 'visible' });
  const composer = sessionPane.getByPlaceholder('输入消息…');
  await composer.waitFor({ state: 'visible' });

  // Wait for SSE and emit a live streaming chunk so turn 1 is actively streaming.
  for (let i = 0; i < 60 && !pushFrame; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.ok(pushFrame, 'SSE stream connected');

  sendFrame({
    event: 'acp',
    data: { kind: 'message_chunk', session_id: 'sess-queue', turn_id: 't1', text: 'Working on turn 1...' },
  });
  await sessionPane.getByText('Working on turn 1...').waitFor({ state: 'visible' });

  // Empty draft while running: cancel button visible, send button hidden.
  const cancelBtn = sessionPane.getByRole('button', { name: '终止', exact: true });
  await cancelBtn.waitFor({ state: 'visible' });
  assert.equal(await sessionPane.getByRole('button', { name: '发送', exact: true }).count(), 0);

  // Typing a follow-up switches the primary action to Send. Hold the POST
  // so we verify the optimistic "发送中…" state before server acknowledgement.
  releasePrompt = 'hold';
  await composer.fill('Follow-up one');
  const sendBtn = sessionPane.getByRole('button', { name: '发送', exact: true });
  await sendBtn.waitFor({ state: 'visible' });
  assert.equal(await cancelBtn.count(), 0);

  const queue = sessionPane.getByRole('region', { name: '待处理消息' });
  await sendBtn.click();
  assert.equal(await composer.getAttribute('data-composer-value'), '', 'draft clears immediately on queue submit');
  await cancelBtn.waitFor({ state: 'visible' });
  assert.equal(await sendBtn.count(), 0);
  await queue.getByText('Follow-up one', { exact: true }).waitFor({ state: 'visible' });
  await queue.getByText('发送中…').waitFor({ state: 'visible' });

  // Release the HTTP response -> transitions cleanly to queued.
  for (let i = 0; i < 60 && typeof releasePrompt !== 'function'; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  assert.equal(typeof releasePrompt, 'function', 'POST reached mock server');
  releasePrompt();
  releasePrompt = null;
  await queue.getByText('已排队 · 等待 Agent 接收').waitFor({ state: 'visible' });

  // Queue a second follow-up using Ctrl+Enter while turn 1 is still streaming.
  await composer.fill('Follow-up two');
  await composer.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelectorAll('[data-acp-session="sess-queue"] [aria-label="待处理消息"] ol > li').length === 2,
  );
  assert.deepEqual(
    receivedPrompts.map((p) => p.text),
    ['Follow-up one', 'Follow-up two'],
  );

  // Turn 1 finishes and Turn 2 is promoted from the queue into the transcript.
  sessionDetail.queued_prompts = sessionDetail.queued_prompts.slice(1);
  sendFrame({
    event: 'acp',
    data: {
      kind: 'session_event',
      session_id: 'sess-queue',
      event: { seq: 2, session_id: 'sess-queue', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Working on turn 1... done.' }, created_at: 1700000002 },
    },
  });
  sendFrame({
    event: 'acp',
    data: { kind: 'turn_finished', session_id: 'sess-queue', turn_id: 't1', stop_reason: 'end_turn', error: null },
  });
  sendFrame({
    event: 'acp',
    data: { kind: 'queue_updated', session_id: 'sess-queue', queued_prompts: [...sessionDetail.queued_prompts] },
  });
  sendFrame({
    event: 'acp',
    data: {
      kind: 'session_event',
      session_id: 'sess-queue',
      event: { seq: 3, session_id: 'sess-queue', turn_id: 't2', kind: 'user_prompt', payload: { text: 'Follow-up one' }, created_at: 1700000003 },
    },
  });

  await page.waitForFunction(
    () => document.querySelectorAll('[data-acp-session="sess-queue"] [aria-label="待处理消息"] ol > li').length === 1,
  );
  await sessionPane.locator('[data-queued-message-state="queued"]').getByText('Follow-up two').waitFor({ state: 'visible' });

  // Turn 2 finishes and Turn 3 is promoted -> queue drains completely.
  sessionDetail.queued_prompts = [];
  sendFrame({
    event: 'acp',
    data: { kind: 'turn_finished', session_id: 'sess-queue', turn_id: 't2', stop_reason: 'end_turn', error: null },
  });
  sendFrame({
    event: 'acp',
    data: { kind: 'queue_updated', session_id: 'sess-queue', queued_prompts: [] },
  });
  sendFrame({
    event: 'acp',
    data: {
      kind: 'session_event',
      session_id: 'sess-queue',
      event: { seq: 4, session_id: 'sess-queue', turn_id: 't3', kind: 'user_prompt', payload: { text: 'Follow-up two' }, created_at: 1700000004 },
    },
  });
  await queue.waitFor({ state: 'detached' });

  // Failed queued prompt removes itself from the queue and restores the draft.
  failNextPrompt = true;
  await composer.fill('Failed follow-up');
  await composer.press('Control+Enter');
  await sessionPane.getByText('Queue send failed for test', { exact: false }).waitFor({ state: 'visible' });
  assert.equal(await queue.count(), 0, 'failed prompt must not linger in queue');
  assert.equal(await composer.getAttribute('data-composer-value'), 'Failed follow-up', 'failed prompt restores draft');

  assert.deepEqual(errors, []);
  console.log('acp-message-queue: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

// Run with npm run test:acp-compaction.
// Verifies Orca-style ACP compaction feedback & live waiting indicator:
//   1. Sending `/compact` immediately renders a shimmering running CompactionRow
//      (`正在压缩上下文`) with no duplicate generic tail activity row.
//   2. Settling the compaction event updates the SAME row in place to
//      `上下文已压缩 · 32.6k → 17.1k tokens` with expandable summary.
//   3. Sending a normal prompt while the harness is thinking (no chunks yet)
//      renders the tail activity indicator (`等待 Antigravity 响应…`), which
//      yields cleanly once streaming output arrives.
//   4. Skipped and failed compaction rows render accurately.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14397;
const origin = 'http://127.0.0.1:1427';

let seq = 1;
const sseClients = new Set();

const session = {
  id: 'sess-cmp',
  harness_id: 'h-agy',
  harness_name: 'Antigravity',
  title: 'Compact Status Test',
  cwd: '/tmp/work',
  additional_dirs: [],
  permission_mode: 'ask',
  attach_mcp: false,
  mcp_access: 'read_only',
  mcp_attached: false,
  status: 'idle',
  live: true,
  pending_permissions_count: 0,
  created_at: 1760000000,
  updated_at: 1760000000,
  config_options: [],
  available_commands: [
    {
      name: 'compact',
      kind: 'command',
      source: 'reported',
      invoke_prefix: '/',
      invoke_name: 'compact',
      description: 'Compact conversation history',
      input_hint: null,
      builtin: true,
    },
  ],
  plan: [],
  pending_permissions: [],
  queued_prompts: [],
  stderr: [],
  events: [],
};

const snapshot = {
  last_seq: 0,
  agents: [],
  contexts: {},
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};

function sendAcpFrame(data) {
  const payload = `id: ${seq++}\nevent: acp\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of sseClients) res.write(payload);
}

let eventSeq = 1;
function emitSessionEvent(kind, turnId, payload) {
  const ev = {
    seq: eventSeq++,
    session_id: session.id,
    turn_id: turnId,
    kind,
    payload,
    created_at: Date.now(),
  };
  session.events.push(ev);
  sendAcpFrame({ kind: 'session_event', session_id: session.id, event: ev });
  return ev;
}

function setSessionStatus(nextStatus) {
  session.status = nextStatus;
  session.updated_at = Date.now();
  const { events: _e, config_options: _c, available_commands: _a, plan: _p, pending_permissions: _pp, queued_prompts: _q, stderr: _s, ...summary } = session;
  sendAcpFrame({ kind: 'session_updated', session: summary });
}

let turnCounter = 0;
const mock = http.createServer((req, res) => {
  const url = new URL(req.url, `http://127.0.0.1:${MOCK_PORT}`);
  const path = url.pathname;
  const json = (data, code = 200) => {
    res.writeHead(code, { 'content-type': 'application/json' });
    res.end(JSON.stringify(data));
  };

  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    res.write(`id: 0\nevent: snapshot\ndata: ${JSON.stringify(snapshot)}\n\n`);
    sseClients.add(res);
    req.on('close', () => sseClients.delete(res));
    return;
  }
  if (path === '/api/v1/acp/workspaces') return json([]);
  if (path === '/api/v1/acp/presets') return json([]);
  if (path === '/api/v1/acp/harnesses') {
    return json([
      {
        id: 'h-agy',
        name: 'Antigravity',
        preset: 'antigravity',
        command: 'agy',
        args: ['acp'],
        env: {},
        env_remove: [],
        permission_mode: 'ask',
        tags: [],
        attach_mcp: false,
        mcp_access: 'read_only',
        enabled: true,
        created_at: 1,
        updated_at: 1,
      },
    ]);
  }
  if (path === '/api/v1/acp/sessions') {
    const { events: _e, config_options: _c, available_commands: _a, plan: _p, pending_permissions: _pp, queued_prompts: _q, stderr: _s, ...summary } = session;
    return json([summary]);
  }
  if (path === `/api/v1/acp/sessions/${session.id}/mcp`) {
    return json({ servers: [], running: true, restart_recommended: false });
  }
  if (path === `/api/v1/acp/sessions/${session.id}` && req.method === 'GET') {
    return json(session);
  }
  if (path === `/api/v1/acp/sessions/${session.id}/prompt` && req.method === 'POST') {
    let raw = '';
    req.on('data', (chunk) => { raw += chunk; });
    req.on('end', () => {
      const body = JSON.parse(raw || '{}');
      const text = String(body.text ?? '');
      const turnId = `turn-${++turnCounter}`;
      setSessionStatus('running');
      emitSessionEvent('user_prompt', turnId, { text });
      if (/^\/compact(\s|$)/i.test(text.trim())) {
        emitSessionEvent('compaction', turnId, {
          compaction_id: `compaction:${turnId}`,
          status: 'running',
          manual: true,
        });
      }
      json({ turn_id: turnId, queued: false }, 202);
    });
    return;
  }
  if (path === '/api/v1/acp/usage') {
    return json({
      preferences: { status_bar_mode: 'compact', pinned_providers: [], enabled_providers: {} },
      providers: {},
    });
  }
  if (path === '/api/v1/wiki/entries') return json([]);
  if (path === '/api/v1/wiki/tags') return json([]);
  if (path === '/api/v1/bibliography/articles') return json([]);
  if (path === '/api/v1/bibliography/collections') return json([]);
  if (path === '/api/v1/providers') return json([]);
  if (path === '/api/v1/models') return json([]);
  if (path === '/api/v1/model-groups') return json([]);
  if (path === '/api/v1/agents/stored') return json([]);
  if (path === '/api/v1/agents/history') return json([]);
  json({});
});

await new Promise((resolve) => mock.listen(MOCK_PORT, '127.0.0.1', resolve));

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1427', '--strictPort', '--bypass-lock'],
  {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
  },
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
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1280, height: 860 } });
  page.setDefaultTimeout(15000);
  page.on('pageerror', (e) => { errors.push(e.message); console.error('PAGE ERROR', e.stack); });

  await page.goto(origin);
  await page.evaluate(async () => {
    const { openAcpSessionTab } = await import('/src/features/acp/acp-store.ts');
    openAcpSessionTab('sess-cmp', 'Compact Status Test');
  });

  const acpPane = page.locator(`[data-acp-session="${session.id}"]`);
  const input = acpPane.locator('[data-composer-input]');
  await input.waitFor();

  // 1. Send `/compact` via composer -> immediate running compaction row, no duplicate tail activity row.
  await input.click();
  await page.keyboard.type('/compact');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Control+Enter');

  const compactRow = acpPane.locator('[data-compaction-state="running"]');
  await compactRow.waitFor({ state: 'visible' });
  await compactRow.getByText('正在压缩上下文').waitFor({ state: 'visible' });
  assert.equal(
    await acpPane.locator('[data-transcript-activity="true"]').count(),
    0,
    'running compaction row owns tail activity without a duplicate spinner',
  );

  // 2. Settle compaction with token counts + summary -> updates in place (still 1 row).
  emitSessionEvent('compaction', 'turn-1', {
    compaction_id: 'compaction:turn-1',
    status: 'completed',
    manual: true,
    tokens_before: 32639,
    tokens_after: 17109,
    duration_ms: 2400,
    summary: '保留了关键实验结论与待办清单',
  });
  emitSessionEvent('turn_end', 'turn-1', { stop_reason: 'end_turn' });
  sendAcpFrame({ kind: 'turn_finished', session_id: session.id, turn_id: 'turn-1', stop_reason: 'end_turn', error: null });
  setSessionStatus('idle');

  const completedRow = acpPane.locator('[data-compaction-state="completed"]');
  await completedRow.waitFor({ state: 'visible' });
  assert.equal(await acpPane.getByRole('region', { name: '上下文压缩' }).count(), 1, 'running row updates in place');
  await completedRow.getByText('上下文已压缩', { exact: false }).waitFor({ state: 'visible' });
  await completedRow.getByText('32.6k → 17.1k tokens', { exact: false }).waitFor({ state: 'visible' });
  await completedRow.getByRole('button').click();
  await completedRow.getByText('保留了关键实验结论与待办清单').waitFor({ state: 'visible' });

  // 3. Send a normal prompt -> before chunks arrive, tail shows `等待 Antigravity 响应…`, then yields to stream.
  await input.click();
  await page.keyboard.type('hello world');
  await page.keyboard.press('Control+Enter');

  const activityLine = acpPane.locator('[data-transcript-activity="true"]');
  await activityLine.waitFor({ state: 'visible' });
  await activityLine.getByText('等待 Antigravity 响应…').waitFor({ state: 'visible' });

  sendAcpFrame({ kind: 'message_chunk', session_id: session.id, turn_id: 'turn-2', text: 'Hi there!' });
  await acpPane.getByText('Hi there!').waitFor({ state: 'visible' });
  assert.equal(await activityLine.count(), 0, 'tail activity yields once streaming starts');

  emitSessionEvent('assistant_message', 'turn-2', { text: 'Hi there!' });
  emitSessionEvent('turn_end', 'turn-2', { stop_reason: 'end_turn' });
  sendAcpFrame({ kind: 'turn_finished', session_id: session.id, turn_id: 'turn-2', stop_reason: 'end_turn', error: null });
  setSessionStatus('idle');

  // 4. Skipped & failed compaction states render cleanly.
  emitSessionEvent('compaction', 'turn-3', {
    compaction_id: 'compaction:turn-3',
    status: 'skipped',
    detail: 'Nothing to compact',
  });
  emitSessionEvent('compaction', 'turn-4', {
    compaction_id: 'compaction:turn-4',
    status: 'failed',
    error: 'context limit exceeded',
  });
  await acpPane.locator('[data-compaction-state="skipped"]').getByText('Nothing to compact').waitFor({ state: 'visible' });
  await acpPane.locator('[data-compaction-state="failed"]').getByText('压缩失败：context limit exceeded').waitFor({ state: 'visible' });

  assert.deepEqual(errors, []);
  console.log('acp-compaction: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

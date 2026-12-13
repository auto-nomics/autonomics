// Run with node tests/agent-branch.mjs. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers branching a conversation from a message over a live mock gateway:
//   every user and assistant message offers "创建分支" when hovered
//   clicking it finds the stored message behind the row and POSTs /branch
//   the new agent opens in a tab of its own
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14398;
const origin = 'http://127.0.0.1:1429';

const snapshot = {
  last_seq: 0,
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};
// What the daemon has stored for the conversation.
const history = [
  { id: 'u1', type: 'message', role: 'user', origin: 'user', content: [{ type: 'text', text: '第一问' }] },
  { id: 'a1m', type: 'message', role: 'assistant', origin: 'user', content: [{ type: 'text', text: '第一答' }] },
];
const posted = [];
const mock = http.createServer((req, res) => {
  // Match raw pathname without decoding so unencoded multi-segment agent paths
  // (e.g. `/api/v1/agents//root/alpha/branch`) fail with 404 just like Axum.
  const path = new URL(req.url, 'http://mock').pathname;
  const json = (body) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: history });
  if (path === '/api/v1/agents/%2Froot%2Falpha%2Fbranch/context') {
    return json({ agent_id: 'b1', context: { id: 'bs1', title: '分支 · alpha', created_at: 2, last_active: 3 } });
  }
  if (path === '/api/v1/agents/b1/sessions/bs1/history') return json({ messages: history });
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (
    (path === '/api/v1/agents/%2Froot%2Falpha/branch'
      || path === '/api/v1/agents/%2Froot%2Falpha%2Fbranch/branch')
    && req.method === 'POST'
  ) {
    const chunks = [];
    req.on('data', chunk => chunks.push(chunk));
    req.on('end', () => {
      const body = JSON.parse(Buffer.concat(chunks).toString() || '{}');
      posted.push({ path, body });
      const next = path === '/api/v1/agents/%2Froot%2Falpha/branch'
        ? (posted.length === 1 ? '/root/alpha/branch' : '/root/alpha/branch_1')
        : '/root/alpha/branch/branch';
      json({ path: next });
    });
    return;
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    req.on('close', () => {});
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1429', '--strictPort', '--bypass-lock'], {
  stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
});
let output = '';
server.stdout.on('data', chunk => { output += chunk; });
server.stderr.on('data', chunk => { output += chunk; });
let browser;
let mockListening = false;
try {
  await new Promise(resolve => mock.listen(MOCK_PORT, '127.0.0.1', resolve));
  mockListening = true;
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 100) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('dialog', dialog => dialog.accept());

  await page.goto(origin);
  await page.getByPlaceholder('输入消息…').waitFor({ state: 'visible' });

  // The stored conversation is what the transcript shows.
  const question = page.getByText('第一问', { exact: true });
  await question.waitFor({ state: 'visible' });
  await page.getByText('第一答', { exact: true }).first().waitFor({ state: 'visible' });

  // ── every message offers a branch, once the pointer is on it ──
  const branchButtons = page.getByRole('button', { name: '创建分支', exact: true });
  assert.equal(await branchButtons.count(), 2, 'one under the question, one under the answer');
  // The action row under a message (copy, branch) stays out of sight until
  // the message is hovered.
  assert.equal(await branchButtons.first().evaluate(node => getComputedStyle(node.parentElement).opacity), '0',
    'the row stays out of sight until the message is hovered');
  assert.equal(await page.getByRole('button', { name: '复制助手回复', exact: true }).count(), 1,
    'the assistant reply can be copied from the same row');
  assert.equal(await page.getByRole('button', { name: '复制消息', exact: true }).count(), 1,
    'the question can be copied from the same row');
  // ── a copy says so ──
  await question.hover();
  await page.getByRole('button', { name: '复制消息', exact: true }).click();
  await page.getByText('已复制消息', { exact: true }).first().waitFor({ timeout: 5_000 });

  // ── the question: the row is matched to its stored message ──
  await question.hover();
  await question.locator('xpath=ancestor::div[contains(@class,"group")][1]').getByRole('button', { name: '创建分支', exact: true }).click();
  for (let attempt = 0; attempt < 100 && posted.length === 0; attempt++) await page.waitForTimeout(50);
  assert.equal(posted.length, 1, 'one POST to /agents/{path}/branch');
  assert.equal(posted[0].path, '/api/v1/agents/%2Froot%2Falpha/branch');
  assert.equal(posted[0].body.message_id, 'u1', 'the stored message behind the row');
  assert.equal(posted[0].body.role, 'user');

  // ── the new agent opens in a tab of its own ──
  await page.getByRole('tab', { name: 'branch', exact: true }).first().waitFor({ timeout: 10_000 });

  // ── branching from a branch agent whose own segment is named `branch` ──
  const branchQuestion = page.getByText('第一问', { exact: true }).locator('visible=true');
  await branchQuestion.waitFor({ state: 'visible', timeout: 10_000 });
  await branchQuestion.hover();
  await branchQuestion.locator('xpath=ancestor::div[contains(@class,"group")][1]').getByRole('button', { name: '创建分支', exact: true }).click();
  for (let attempt = 0; attempt < 100 && posted.length === 1; attempt++) await page.waitForTimeout(50);
  assert.equal(posted.length, 2, 'branching a `branch` agent encodes its full path');
  assert.equal(posted[1].path, '/api/v1/agents/%2Froot%2Falpha%2Fbranch/branch');
  assert.equal(posted[1].body.message_id, 'u1');

  // ── the answer: an assistant message can be branched from too ──
  await page.getByRole('tab', { name: 'alpha', exact: true }).click();
  const answer = page.getByText('第一答', { exact: true }).locator('visible=true');
  await answer.waitFor({ state: 'visible', timeout: 10_000 });
  await answer.hover();
  await page.waitForTimeout(150);
  await answer.locator('xpath=ancestor::div[contains(@class,"group")][1]').getByRole('button', { name: '创建分支', exact: true }).click();
  for (let attempt = 0; attempt < 100 && posted.length === 2; attempt++) await page.waitForTimeout(50);
  assert.equal(posted.length, 3);
  assert.equal(posted[2].path, '/api/v1/agents/%2Froot%2Falpha/branch');
  assert.equal(posted[2].body.message_id, 'a1m');
  assert.equal(posted[2].body.role, 'assistant');

  assert.deepEqual(errors, [], 'no page errors');
  console.log('agent-branch: all assertions passed');
} catch (error) {
  console.error(error);
  process.exitCode = 1;
} finally {
  await browser?.close().catch(() => {});
  server.kill();
  if (mockListening) await new Promise(resolve => mock.close(resolve));
}

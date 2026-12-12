// Run with node tests/config-acp-probe.mjs. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers the ACP connection check over a mock gateway:
//   failed  → the daemon reports the stage that broke and why,
//   passed  → the reply, protocol, harness model and stop reason,
//   scope   → only ACP providers offer the check.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14397;
const origin = 'http://127.0.0.1:1429';

const providers = [
  { id: 1, name: 'acp-claude-code', provider_type: 'acp', base_url: '', api_key: '', auth_method: 'None' },
  { id: 2, name: 'ollama', provider_type: 'ollama', base_url: 'http://localhost:11434', api_key: '', auth_method: 'None' },
];
const models = [
  { model_name: 'default', provider_name: 'acp-claude-code', context_length: 0, max_output_tokens: 0, vision_ability: false, supports_function_calling: true, supports_streaming: true, supports_thinking: false, thinking_enabled: false, input_token_price: 0, output_token_price: 0, custom: false },
];
const snapshot = {
  last_seq: 0,
  agents: [],
  contexts: {},
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};
const embedding = { enabled: false, base_url: 'http://127.0.0.1:11434', model: 'x', batch_size: 32, timeout_secs: 30 };
const replies = [
  { ok: false, stage: 'session', command: 'claude-agent-acp', protocol_version: 1, agent_capabilities: {}, models: null, reply: null, stop_reason: null, error: 'not logged in' },
  { ok: true, stage: 'prompt', command: 'claude-agent-acp', protocol_version: 1, agent_capabilities: {}, models: { currentModelId: 'claude-opus' }, reply: 'OK', stop_reason: 'end_turn', error: null },
];
const probes = [];

const mock = http.createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body, status = 200) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/embedding-config') return json(embedding);
  if (path === '/api/v1/storage/agents') return json([]);
  if (path === '/api/v1/model-config') return json({ providers, models, active_model: null, groups: [] });
  if (path === '/api/v1/model-config/providers/acp-claude-code/probe') {
    assert.equal(req.method, 'POST');
    const reply = replies[Math.min(probes.length, replies.length - 1)];
    probes.push(reply);
    return json(reply);
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1429', '--strictPort'], {
  stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
});
let output = '';
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });
let browser;
try {
  mock.listen(MOCK_PORT, '127.0.0.1');
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 100) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.goto(origin);
  // The activity bar's Settings button opens the config editor; the label
  // follows the browser language.
  await page.getByRole('button', { name: /^(Settings|设置)$/ }).last().click();
  await page.getByText('acp-claude-code', { exact: true }).click();
  const test = page.getByRole('button', { name: /^(Test connection|测试连接)$/ });
  await test.waitFor();

  // ── Failed: the stage that broke and why. ───────────────────────────
  await test.click();
  const failed = page.locator('[data-acp-probe="failed"]');
  await failed.waitFor();
  assert.match(await failed.innerText(), /(连接失败（创建会话）|connection failed \(opening a session\)):? not logged in/);
  assert.match(await page.getByRole('alert').first().innerText(), /not logged in/);

  // ── Passed: reply plus what the harness advertised. ─────────────────
  await test.click();
  const passed = page.locator('[data-acp-probe="ok"]');
  await passed.waitFor();
  const detail = await passed.innerText();
  assert.match(detail, /claude-agent-acp (回复|replied) ?[“"]OK[”"]/);
  assert.match(detail, /(ACP 协议 v1 · 模型|ACP protocol v1 · model) claude-opus · (停止原因|stop reason) end_turn/);
  assert.equal(probes.length, 2);

  // ── Scope: an ordinary provider offers no check. ────────────────────
  await page.getByText('ollama', { exact: true }).click();
  await page.waitForTimeout(200);
  assert.equal(await page.getByRole('button', { name: /^(Test connection|测试连接)$/ }).count(), 1);

  assert.deepEqual(errors, []);
  console.log('config-acp-probe: all assertions passed');
} finally { await browser?.close(); server.kill(); mock.close(); }

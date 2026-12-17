// Run with npm run test:agent-context-ring. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers the composer toolbar over a live mock gateway:
//   no context ring until the agent reports usage; pill borders are gone
//   the effort pill is a bare icon whose name lives in its tooltip
//   the ring fills from the last response and opens the breakdown
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14398;
const origin = 'http://127.0.0.1:1426';

const snapshot = {
  last_seq: 0,
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle', model: 'test:wide', context_length: 200000 }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};
let pushFrame = null;
let flush = null;
const buffered = [];
const mock = http.createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: [] });
  if (path === '/api/v1/agents//root/alpha/model') {
    return json({ model: 'test:wide', context_length: 200000, reasoning_effort: 'high' });
  }
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/acp/usage') {
    return json({ preferences: { status_bar_mode: 'compact', pinned_providers: [], enabled_providers: {} }, providers: {} });
  }
  if (path.endsWith('/storage/agents')) return json([]);
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    pushFrame = (frame) => res.write(`id: ${frame.id}\nevent: ${frame.event}\ndata: ${JSON.stringify(frame.data)}\n\n`);
    flush = () => { while (buffered.length) pushFrame(buffered.shift()); };
    req.on('close', () => { pushFrame = null; flush = null; });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const sendFrame = (frame) => (pushFrame ? pushFrame(frame) : buffered.push(frame));

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1426', '--strictPort', '--bypass-lock'], {
  stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
});
let output = '';
server.stdout.on('data', chunk => { output += chunk; });
server.stderr.on('data', chunk => { output += chunk; });
let browser;
try {
  mock.listen(MOCK_PORT, '127.0.0.1');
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
  const composer = page.getByPlaceholder('输入消息…');
  await composer.waitFor({ state: 'visible' });
  await page.waitForTimeout(300);
  assert.notEqual(flush, null, 'SSE connection must be established');
  const form = page.locator('form').filter({ has: composer });
  const ring = form.locator('[data-testid="composer-context-ring"] button');

  // ── toolbar pills carry no border; effort is a bare icon named by its tooltip. ──
  const borderOf = (locator) => locator.evaluate((node) => {
    const style = getComputedStyle(node);
    return [style.borderTopWidth, style.borderRightWidth, style.borderBottomWidth, style.borderLeftWidth].join();
  });
  const modelPill = form.getByRole('button', { name: '切换模型' });
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-model-label"]')?.textContent === 'wide');
  assert.equal(await borderOf(modelPill), '0px,0px,0px,0px', 'the model pill has no border');
  assert.ok((await modelPill.boundingBox()).width > 40, 'the model pill keeps its label');

  const effortPill = form.getByRole('button', { name: '推理力度' });
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-effort-label"]')?.textContent === '高');
  assert.equal(await borderOf(effortPill), '0px,0px,0px,0px', 'the effort pill has no border');
  const effortBox = await effortPill.boundingBox();
  assert.ok(effortBox.width < 32 && effortBox.height < 32, `the effort pill is a bare icon, got ${effortBox.width}x${effortBox.height}`);
  assert.equal(await effortPill.locator('svg').count(), 1, 'the effort pill shows one icon and no chevron');
  assert.equal(await effortPill.getAttribute('title'), '推理力度：高', 'the effort pill names its value in the tooltip');

  // ── no ring until the agent reports a response. ──
  assert.equal(await ring.count(), 0, 'no context ring before the first response');

  // ── a response reports usage: the ring fills at used / context length. ──
  // Event ids must climb: the stream drops frames older than the last one seen.
  let nextId = 1;
  const emit = (event) => {
    sendFrame({ id: nextId++, event: 'agent', data: { agent: '/root/alpha', event } });
    flush();
  };
  // Usage attaches to the streamed reply, so a delta has to be in flight.
  const report = (usage) => {
    emit({ LifecycleChanged: 'STREAMING' });
    emit({ TextDelta: '回复' });
    emit({ UsageUpdate: usage });
    emit({ LifecycleChanged: 'IDLE' });
  };
  const small = { input_tokens: 10000, output_tokens: 1000, cache_read_input_tokens: 8000, cache_creation_input_tokens: 1000 };
  report(small);
  await ring.waitFor({ state: 'visible' });
  // Cache writes count, as in the backend's compaction budget: 20k of 200k.
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-context-ring"] button')?.dataset.contextUsage === '10');
  assert.equal(await ring.getAttribute('data-context-usage-estimated'), 'true', 'an internal agent usage is read from its last response');
  const offset = await ring.locator('circle').nth(1).getAttribute('stroke-dashoffset');
  assert.ok(Math.abs(Number(offset) - 2 * Math.PI * 7 * 0.9) < 0.01, `the arc covers a tenth of the ring, got offset ${offset}`);

  // ── a near-full window turns the ring red; the next response re-fills it. ──
  report({ input_tokens: 190000, output_tokens: 9000 });
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-context-ring"] button')?.classList.contains('text-destructive'));
  report(small);
  await page.waitForFunction(() => {
    const button = document.querySelector('[data-testid="composer-context-ring"] button');
    return button?.dataset.contextUsage === '10' && !button.classList.contains('text-destructive');
  });

  // ── click opens the breakdown without taking focus from the composer. ──
  await composer.fill('草稿');
  await composer.focus();
  await ring.click();
  const card = page.locator('[data-slot="popover-content"]');
  await card.waitFor({ state: 'visible' });
  assert.match(await card.innerText(), /上下文[\s\S]*20k\/200k \(10%\)/);
  for (const row of ['新增输入', '缓存读取', '缓存写入', '输出']) {
    assert.ok((await card.innerText()).includes(row), `the breakdown lists ${row}`);
  }
  assert.equal(await page.evaluate(() => document.activeElement?.getAttribute('data-composer-input') !== null), true, 'opening the card leaves focus in the composer');

  // ── leaving with the mouse closes it; the pointer stays outside. ──
  await page.mouse.move(700, 100);
  await card.waitFor({ state: 'hidden', timeout: 5000 });

  assert.deepEqual(errors, []);
  console.log('agent-context-ring: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

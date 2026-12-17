// Run with npm run test:agent-model-picker. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers the internal agent composer's provider-grouped collapsible model picker:
//   initial  → strategy groups on top, providers grouped in catalog order,
//              only the active model's provider starts expanded
//   collapse → clicking headers toggles each provider; toggle-all expands/collapses all
//   search   → searching auto-expands matching providers, hides non-matches,
//              shows filtered counts and empty-match state, and restores prior
//              collapse state when cleared
//   select   → Enter or click switches model and updates the active provider on reopen
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14402;
const origin = 'http://127.0.0.1:1439';
const AGENT = '/root/alpha';

const makeModel = (provider_name, model_name) => ({
  model_name,
  provider_name,
  context_length: 128000,
  max_output_tokens: 8192,
  vision_ability: true,
  supports_function_calling: true,
  supports_streaming: true,
  supports_thinking: true,
  thinking_enabled: true,
  input_token_price: 0,
  output_token_price: 0,
  custom: false,
});

const providers = [
  { id: 1, name: 'bailian', provider_type: 'openai', base_url: '', api_key: 'k1', auth_method: 'ApiKey' },
  { id: 2, name: 'google', provider_type: 'gemini', base_url: '', api_key: 'k2', auth_method: 'ApiKey' },
  { id: 3, name: 'openai', provider_type: 'openai', base_url: '', api_key: 'k3', auth_method: 'ApiKey' },
];

const models = [
  makeModel('bailian', 'MiniMax-M2.1'),
  makeModel('bailian', 'MiniMax-M2.5'),
  makeModel('bailian', 'deepseek-v3.2'),
  makeModel('bailian', 'deepseek-v4-pro'),
  makeModel('google', 'gemini-4-neon-low'),
  makeModel('google', 'gemini-4-neon-high'),
  makeModel('openai', 'gpt-5'),
];

const groups = [
  {
    id: 'g-base',
    name: 'base',
    strategy: 'failover',
    created_at: 1,
    updated_at: 1,
    members: [
      { position: 0, provider_name: 'google', model_name: 'gemini-4-neon-low', weight: 1, resolvable: true },
    ],
  },
];

let currentModel = 'google:gemini-4-neon-low';
let currentGroup = null;
const switchedSpecs = [];

const readBody = (req) => new Promise((resolve) => {
  let raw = '';
  req.on('data', (chunk) => { raw += chunk; });
  req.on('end', () => resolve(raw ? JSON.parse(raw) : {}));
});

const mock = http.createServer(async (req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body, status = 200) => {
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') {
    return json({
      last_seq: 0,
      agents: [{ path: AGENT, agent_id: 'a1', status: 'Idle', model: currentModel, context_length: 128000 }],
      contexts: { [AGENT]: { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
      display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
    });
  }
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: [] });
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/model-config') {
    return json({
      active_model: currentModel,
      providers,
      models,
      groups,
    });
  }
  if (path === `/api/v1/agents/${AGENT}/model` && req.method === 'GET') {
    return json({
      model: currentModel,
      context_length: 128000,
      reasoning_effort: 'medium',
      group: currentGroup,
      switch_reason: null,
    });
  }
  if (path === `/api/v1/agents/${AGENT}/model` && req.method === 'PUT') {
    const body = await readBody(req);
    switchedSpecs.push(body.spec);
    if (body.spec === 'group:g-base') {
      currentGroup = 'base';
      currentModel = 'google:gemini-4-neon-low';
    } else {
      currentGroup = null;
      currentModel = body.spec;
    }
    res.writeHead(202);
    res.end();
    return;
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1439', '--strictPort', '--bypass-lock'],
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
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 100) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }

  const executablePath = process.env.PDF_TEST_CHROMIUM
    || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1280, height: 800 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.goto(origin);
  const pill = page.locator('button:has([data-testid="composer-model-label"])');
  await pill.waitFor({ state: 'visible' });
  assert.equal(await page.getByTestId('composer-model-label').textContent(), 'gemini-4-neon-low');

  // ── 1. Open picker: active provider expanded, others collapsed ──
  await pill.click();
  const popover = page.locator('[data-composer-popover]').first();
  await popover.locator('[data-provider-group="google"]').waitFor({ state: 'visible' });

  // Strategy group stays visible above providers.
  await popover.locator('[data-model-option="group:g-base"]').waitFor({ state: 'visible' });

  // Provider order preserved.
  const providerOrder = await popover
    .locator('[data-provider-group]')
    .evaluateAll((els) => els.map((el) => el.getAttribute('data-provider-group')));
  assert.deepEqual(providerOrder, ['bailian', 'google', 'openai']);

  // Only active provider (google) starts expanded.
  assert.equal(await popover.locator('[data-provider-group="bailian"]').getAttribute('data-expanded'), 'false');
  assert.equal(await popover.locator('[data-provider-group="google"]').getAttribute('data-expanded'), 'true');
  assert.equal(await popover.locator('[data-provider-group="openai"]').getAttribute('data-expanded'), 'false');

  assert.equal(await popover.locator('[data-model-option="bailian:MiniMax-M2.1"]').count(), 0);
  assert.equal(await popover.locator('[data-model-option="google:gemini-4-neon-low"]').getAttribute('data-checked'), 'true');
  assert.equal(await popover.locator('[data-provider-group="google"] [data-provider-active-indicator]').count(), 1);
  assert.equal(await popover.locator('[data-provider-group="bailian"] [data-provider-active-indicator]').count(), 0);

  if (process.env.MODEL_PICKER_SCREENSHOT) {
    await page.screenshot({ path: process.env.MODEL_PICKER_SCREENSHOT });
  }

  // ── 2. Toggle individual providers and expand/collapse all ──
  await popover.locator('[data-provider-group-toggle="bailian"]').click();
  assert.equal(await popover.locator('[data-provider-group="bailian"]').getAttribute('data-expanded'), 'true');
  await popover.locator('[data-model-option="bailian:deepseek-v4-pro"]').waitFor({ state: 'visible' });

  // Collapse active provider: models hide, active dot stays on header.
  await popover.locator('[data-provider-group-toggle="google"]').click();
  assert.equal(await popover.locator('[data-provider-group="google"]').getAttribute('data-expanded'), 'false');
  assert.equal(await popover.locator('[data-model-option="google:gemini-4-neon-low"]').count(), 0);
  assert.equal(await popover.locator('[data-provider-group="google"] [data-provider-active-indicator]').count(), 1);

  // Toggle all → expand all, then collapse all.
  const toggleAll = popover.locator('[data-provider-toggle-all]');
  await toggleAll.click();
  for (const name of ['bailian', 'google', 'openai']) {
    assert.equal(await popover.locator(`[data-provider-group="${name}"]`).getAttribute('data-expanded'), 'true');
  }
  await toggleAll.click();
  for (const name of ['bailian', 'google', 'openai']) {
    assert.equal(await popover.locator(`[data-provider-group="${name}"]`).getAttribute('data-expanded'), 'false');
  }

  // ── 3. Search auto-expands collapsed providers & restores state on clear ──
  const input = popover.locator('[cmdk-input]');
  await input.fill('bailian deepseek');
  assert.equal(await popover.locator('[data-provider-group]').count(), 1);
  assert.equal(await popover.locator('[data-provider-group="bailian"]').getAttribute('data-expanded'), 'true');
  await popover.locator('[data-model-option="bailian:deepseek-v3.2"]').waitFor({ state: 'visible' });
  await popover.locator('[data-model-option="bailian:deepseek-v4-pro"]').waitFor({ state: 'visible' });
  assert.equal(await popover.locator('[data-model-option="bailian:MiniMax-M2.1"]').count(), 0);
  assert.ok(
    (await popover.locator('[data-provider-group-toggle="bailian"]').textContent()).includes('2 / 4'),
    'filtered provider header shows matched / total count',
  );

  // Non-matching search shows empty state.
  await input.fill('no-such-model-xyz');
  await popover.getByText('没有匹配的模型').waitFor({ state: 'visible' });

  // Clearing search restores prior collapsed state (all collapsed from step 2).
  await input.fill('');
  assert.equal(await popover.locator('[data-provider-group]').count(), 3);
  for (const name of ['bailian', 'google', 'openai']) {
    assert.equal(await popover.locator(`[data-provider-group="${name}"]`).getAttribute('data-expanded'), 'false');
  }

  // ── 4. Keyboard Enter selection & active provider updates on reopen ──
  await input.fill('deepseek-v4-pro');
  await popover.locator('[data-model-option="bailian:deepseek-v4-pro"]').waitFor({ state: 'visible' });
  await input.press('Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-testid="composer-model-label"]')?.textContent === 'deepseek-v4-pro',
  );
  assert.deepEqual(switchedSpecs, ['bailian:deepseek-v4-pro']);

  // Reopen: bailian is now active and auto-expanded, google is collapsed.
  await pill.click();
  await popover.locator('[data-provider-group="bailian"]').waitFor({ state: 'visible' });
  assert.equal(await popover.locator('[data-provider-group="bailian"]').getAttribute('data-expanded'), 'true');
  assert.equal(await popover.locator('[data-provider-group="google"]').getAttribute('data-expanded'), 'false');
  assert.equal(await popover.locator('[data-model-option="bailian:deepseek-v4-pro"]').getAttribute('data-checked'), 'true');

  // ── 5. Strategy group selection still works ──
  await popover.locator('[data-model-option="group:g-base"]').click();
  await page.waitForFunction(
    () => document.querySelector('[data-testid="composer-model-label"]')?.textContent === 'base · gemini-4-neon-low',
  );
  assert.deepEqual(switchedSpecs, ['bailian:deepseek-v4-pro', 'group:g-base']);

  assert.deepEqual(errors, [], 'no page errors');
  console.log('agent-model-picker: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

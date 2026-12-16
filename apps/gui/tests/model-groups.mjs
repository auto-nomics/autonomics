// Run with npm run test:model-groups. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers strategy groups end to end over a mock gateway:
//   settings  → create a group (ordered members), make it the global
//               default, edit it (weighted, reordered), and meet the
//               delete conflict when something still selects it,
//   agent     → switch one agent onto the group through the composer's
//               model picker; the pill shows `group · member`,
//   failover  → the daemon announces `agent_model_changed` with the new
//               member; the pill follows and shows the switch reason.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14398;
const origin = 'http://127.0.0.1:1428';
const AGENT = '/root/alpha';

const providers = [
  { id: 1, name: 'ollama', provider_type: 'ollama', base_url: 'http://localhost:11434', api_key: '', auth_method: 'Anthropic' },
  { id: 2, name: 'openai', provider_type: 'openai', base_url: '', api_key: 'k', auth_method: 'Anthropic' },
];
const models = [
  { model_name: 'qwen3:8b', provider_name: 'ollama', context_length: 32768, max_output_tokens: 4096, vision_ability: true, supports_function_calling: true, supports_streaming: true, supports_thinking: false, thinking_enabled: false, input_token_price: 0, output_token_price: 0, custom: false },
  { model_name: 'gpt-x', provider_name: 'openai', context_length: 128000, max_output_tokens: 8192, vision_ability: true, supports_function_calling: true, supports_streaming: true, supports_thinking: false, thinking_enabled: false, input_token_price: 1, output_token_price: 2, custom: false },
];

const snapshot = {
  last_seq: 0,
  agents: [{ path: AGENT, agent_id: 'a1', status: 'Idle', model: 'ollama:qwen3:8b', context_length: 32768 }],
  contexts: { [AGENT]: { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};
const embedding = { enabled: false, base_url: 'http://127.0.0.1:11434', model: 'x', batch_size: 32, timeout_secs: 30 };

// Mutable mock state.
let groups = [];
let activeModel = 'ollama:qwen3:8b';
let modelInfo = { model: 'ollama:qwen3:8b', context_length: 32768, reasoning_effort: null };
let deleteRefused = false;
const log = { post: [], put: [], delete: [], active: [], agentModel: [] };
let pushFrame = null;
// Frames pushed before the page's SSE connection is up are held and
// flushed once it connects.
const buffered = [];
const connected = async () => {
  for (let attempt = 0; !pushFrame && attempt < 100; attempt++) {
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.ok(pushFrame, 'SSE connection must be established');
  while (buffered.length) pushFrame(buffered.shift());
};
const sendFrame = (frame) => (pushFrame ? pushFrame(frame) : buffered.push(frame));

const readBody = (req) => new Promise((resolve) => {
  let raw = '';
  req.on('data', (chunk) => { raw += chunk; });
  req.on('end', () => resolve(raw ? JSON.parse(raw) : null));
});

const mock = http.createServer(async (req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body, status = 200) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/embedding-config') return json(embedding);
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: [] });
  if (path === `/api/v1/agents/${AGENT}/config`) return json({ runtime: {}, effective: { use_memory: false, generate_memory: false, reasoning_effort: null } });
  if (path === '/api/v1/storage/agents') return json([]);
  if (path === '/api/v1/model-config' && req.method === 'GET') {
    return json({ providers, models, active_model: activeModel, groups });
  }
  if (path === '/api/v1/model-config/active-model' && req.method === 'PUT') {
    const body = await readBody(req);
    log.active.push(body.spec);
    activeModel = body.spec;
    res.writeHead(204); res.end(); return;
  }
  if (path === '/api/v1/model-config/groups' && req.method === 'POST') {
    const body = await readBody(req);
    log.post.push(body);
    const group = {
      id: `g${groups.length + 1}`, name: body.name, strategy: body.strategy, created_at: 1, updated_at: 1,
      members: body.members.map((member, position) => ({ ...member, position, resolvable: true })),
    };
    groups = [...groups, group];
    return json(group, 201);
  }
  const replaced = path.match(/^\/api\/v1\/model-config\/groups\/([^/]+)$/);
  if (replaced && req.method === 'PUT') {
    const body = await readBody(req);
    log.put.push({ id: replaced[1], ...body });
    const group = groups.find((entry) => entry.id === replaced[1]);
    if (!group) return json({ error: 'missing' }, 404);
    group.name = body.name;
    group.strategy = body.strategy;
    group.members = body.members.map((member, position) => ({ ...member, position, resolvable: true }));
    return json(group);
  }
  if (replaced && req.method === 'DELETE') {
    log.delete.push(replaced[1]);
    // First attempt: the group is still the global default.
    if (!deleteRefused) {
      deleteRefused = true;
      return json({ error: "model group `g1` is still selected by the global default model" }, 409);
    }
    groups = groups.filter((entry) => entry.id !== replaced[1]);
    res.writeHead(204); res.end(); return;
  }
  if (path === `/api/v1/agents/${AGENT}/model` && req.method === 'GET') return json(modelInfo);
  if (path === `/api/v1/agents/${AGENT}/model` && req.method === 'PUT') {
    const body = await readBody(req);
    log.agentModel.push(body.spec);
    // The daemon answers a group selection with the member serving the
    // next turn — the group's stand-in until a turn has run.
    modelInfo = body.spec.startsWith('group:')
      ? { model: 'openai:gpt-x', context_length: 128000, reasoning_effort: null, group: '云端分流', switch_reason: null }
      : { model: body.spec, context_length: 32768, reasoning_effort: null };
    res.writeHead(202); res.end(); return;
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    pushFrame = (frame) => res.write(`id: ${frame.id}\nevent: ${frame.event}\ndata: ${JSON.stringify(frame.data)}\n\n`);
    req.on('close', () => { pushFrame = null; });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1428', '--strictPort', '--bypass-lock'], {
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
  page.on('dialog', (dialog) => dialog.accept());

  // ── Settings: create a group with two ordered members. ──────────────
  await page.goto(origin);
  // With a restored agent the workbench opens in its full layout, where
  // configuration sits behind the header's Settings button.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const groupsSection = page.locator('[data-model-groups]');
  await groupsSection.waitFor({ state: 'visible' });
  await groupsSection.locator('[data-group-new]').click();
  const form = groupsSection.locator('[data-group-form]');
  await form.locator('[data-group-name-input]').fill('本地优先');
  const rows = form.locator('[data-group-member-row]');
  assert.equal(await rows.count(), 1, 'a new group starts with one member');
  const pickOption = async (trigger, optionName) => {
    await trigger.click();
    await page.getByRole('option', { name: optionName, exact: typeof optionName === 'string' }).click();
  };
  await pickOption(rows.nth(0).locator('[data-member-provider]'), 'ollama');
  await pickOption(rows.nth(0).locator('[data-member-model]'), 'qwen3:8b');
  await form.getByRole('button', { name: /Add member|添加成员/ }).click();
  await pickOption(rows.nth(1).locator('[data-member-provider]'), 'openai');
  await pickOption(rows.nth(1).locator('[data-member-model]'), 'gpt-x');
  await form.locator('button[type="submit"]').click();

  await groupsSection.locator('[data-group-row]').waitFor({ state: 'visible' });
  assert.deepEqual(log.post, [{
    name: '本地优先',
    strategy: 'failover',
    members: [
      { provider_name: 'ollama', model_name: 'qwen3:8b', weight: 1 },
      { provider_name: 'openai', model_name: 'gpt-x', weight: 1 },
    ],
  }], 'create posts the name, strategy and ordered members');
  assert.equal(await form.count(), 0, 'the form closes after saving');
  const row = groupsSection.locator('[data-group-row="g1"]');
  assert.equal(await row.locator('[data-group-name]').innerText(), '本地优先');
  assert.deepEqual(await row.locator('[data-group-member]').allInnerTexts(), ['1. ollama:qwen3:8b', '2. openai:gpt-x'], 'members render in failover order');

  // ── Make the group the global default. ──────────────────────────────
  await row.locator('[data-group-activate]').click();
  await page.waitForFunction(() => document.querySelector('[data-active-model]')?.textContent?.includes('本地优先'));
  assert.deepEqual(log.active, ['group:g1'], 'the default is set by `group:<id>`');
  assert.ok(await row.locator('[data-group-activate]').isDisabled(), 'the default group shows as active');

  // ── Edit: weighted split, with the cloud model first. ────────────────
  await row.getByRole('button', { name: /Edit|编辑/ }).click();
  const editForm = groupsSection.locator('[data-group-form]');
  await pickOption(editForm.locator('[data-group-strategy]'), /weighted|加权分流/);
  await editForm.locator('[data-group-member-row]').nth(1).getByRole('button', { name: /Move up|上移/ }).click();
  await editForm.locator('[data-group-member-row]').nth(0).locator('input[type="number"]').fill('3');
  await editForm.locator('button[type="submit"]').click();
  await page.waitForFunction(() => document.querySelector('[data-group-members]')?.textContent?.includes('×3'));
  assert.deepEqual(log.put, [{
    id: 'g1',
    name: '本地优先',
    strategy: 'weighted',
    members: [
      { provider_name: 'openai', model_name: 'gpt-x', weight: 3 },
      { provider_name: 'ollama', model_name: 'qwen3:8b', weight: 1 },
    ],
  }], 'replace keeps the id and sends the new order and weights');

  // ── Delete while still selected: a conflict, then success. ───────────
  await row.getByRole('button', { name: /Delete|删除/ }).click();
  // First click only arms the confirmation.
  await row.getByRole('button', { name: /Confirm|确认/ }).click();
  await page.locator('[data-sonner-toast]').filter({ hasText: 'still selected by the global default model' }).waitFor({ state: 'visible' });
  assert.equal(await row.count(), 1, 'a refused delete keeps the group');
  await row.getByRole('button', { name: /Delete|删除/ }).click();
  await row.getByRole('button', { name: /Confirm|确认/ }).click();
  await row.waitFor({ state: 'detached' });
  assert.deepEqual(log.delete, ['g1', 'g1'], 'each confirmed attempt reaches the daemon once');

  // Put a group back for the agent half of the scenario, with one member
  // the catalogue refresh has removed.
  groups = [{ id: 'g2', name: '云端分流', strategy: 'weighted', created_at: 1, updated_at: 1,
    members: [
      { position: 0, provider_name: 'openai', model_name: 'gpt-x', weight: 3, resolvable: true },
      { position: 1, provider_name: 'ollama', model_name: 'qwen3:8b', weight: 1, resolvable: false, reason: 'model `ollama:qwen3:8b` unavailable' },
    ] }];
  await page.getByRole('button', { name: /Refresh catalog|刷新目录/ }).click();
  const flagged = page.locator('[data-group-row="g2"] [data-group-member][data-resolvable="false"]');
  await flagged.waitFor({ state: 'visible' });
  assert.equal(await flagged.getAttribute('title'), 'model `ollama:qwen3:8b` unavailable', 'the unavailable member carries the reason');

  // ── Agent: pick the group from the composer's model picker. ──────────
  // Settings opened as its own editor tab; bring the agent back in front.
  await page.getByRole('button', { name: `Open agent ${AGENT}`, exact: false }).click();
  const pill = page.locator('button:has([data-testid="composer-model-label"])');
  const label = page.locator('[data-testid="composer-model-label"]');
  await pill.waitFor({ state: 'visible' });
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-model-label"]')?.textContent === '8b');
  await pill.click();
  await page.locator('[data-model-option="group:g2"]').click();
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-model-label"]')?.textContent?.includes('云端分流'));
  assert.deepEqual(log.agentModel, ['group:g2'], 'the agent is switched with a `group:<id>` spec');
  assert.equal(await label.innerText(), '云端分流 · gpt-x', 'the pill names the group and the member serving requests');
  assert.equal(await page.locator('[data-model-switch-reason]').count(), 0, 'no switch reason on a fresh selection');

  // ── Failover: the daemon moves the turn to another member. ───────────
  // The daemon now reports the member the turn failed over to.
  modelInfo = { model: 'ollama:qwen3:8b', context_length: 32768, reasoning_effort: null, group: '云端分流', switch_reason: 'previous member failed' };
  await connected();
  sendFrame({ id: 1, event: 'host', data: { kind: 'agent_model_changed', path: AGENT, spec: 'ollama:qwen3:8b', context_length: 32768 } });
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-model-label"]')?.textContent === '云端分流 · 8b');
  const reason = page.locator('[data-model-switch-reason]');
  await reason.waitFor({ state: 'visible' });
  assert.ok((await reason.innerText()).includes('previous member failed'), 'the switch reason is shown');
  assert.ok((await pill.getAttribute('title')).includes('云端分流'), 'the tooltip names the configured group');

  assert.deepEqual(errors, [], 'no page errors');
  console.log('model-groups: all assertions passed');
} finally { await browser?.close(); server.kill(); mock.close(); }

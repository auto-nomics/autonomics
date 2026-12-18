// Run with npm run test:composer-slash.
// Covers Orca-style slash command triggering, autocomplete, decoration & sending:
//   - Internal Agent: toolbar `/` trigger, Escape dismiss, `/compact` immediate Enter execution,
//     `/model` Ctrl+Enter local dispatch, path `/usr/bin` suppression
//   - ACP Session: dormant `GET /acp/sessions/{id}/commands?probe=true` discovery,
//     grouped Commands + Skills, exact-match ranking, zero-arg immediate send (`/compact`),
//     Tab/Enter completion + inline `.cm-composer-slash-cmd` pill + `.cm-composer-slash-hint`,
//     combining `/command` with live-rendered `[[wikilink]]`, and Codex `$` skill trigger
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14396;
const origin = 'http://127.0.0.1:1426';

const neuralEntry = {
  id: 'entry-neural',
  title: '神经网络',
  content: '# 神经网络\n\n反向传播基础。',
  alias: [],
  tags: ['AI'],
  ctime: 1760000000,
  mtime: 1760000100,
};

const probedCommands = [
  {
    name: 'compact-all',
    kind: 'command',
    source: 'reported',
    invoke_prefix: '/',
    invoke_name: 'compact-all',
    description: 'Compact all branches',
    input_hint: null,
    builtin: false,
  },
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
  {
    name: 'review',
    kind: 'command',
    source: 'reported',
    invoke_prefix: '/',
    invoke_name: 'review',
    description: 'Review code or notes',
    input_hint: '<target>',
    builtin: false,
  },
  {
    name: 'probe',
    kind: 'skill',
    source: 'scanned',
    invoke_prefix: '/',
    invoke_name: 'skill:probe',
    description: 'Run probe skill',
    input_hint: 'instructions',
    builtin: false,
  },
  {
    name: 'codex-skill',
    kind: 'skill',
    source: 'reported',
    invoke_prefix: '$',
    invoke_name: 'codex-skill',
    description: 'Codex dollar-prefixed skill',
    input_hint: null,
    builtin: false,
  },
];

const acpSession = {
  id: 'sess-1',
  harness_id: 'h1',
  harness_name: 'Claude Code',
  title: 'Slash Test Session',
  cwd: '/tmp/work',
  additional_dirs: [],
  permission_mode: 'ask',
  attach_mcp: false,
  mcp_access: 'read_only',
  mcp_attached: false,
  status: 'stopped',
  live: false,
  pending_permissions_count: 0,
  created_at: 1760000000,
  updated_at: 1760000000,
  config_options: [],
  available_commands: [],
  plan: [],
  pending_permissions: [],
  queued_prompts: [],
  stderr: [],
  events: [],
};

const snapshot = {
  last_seq: 0,
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle', model: 'demo:fast' }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};

const stats = {
  agentCompact: 0,
  agentMessages: [],
  acpCommandProbes: 0,
  acpPrompts: [],
  acpRenames: [],
};

const mock = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://mock');
  const path = decodeURIComponent(url.pathname);
  const json = (body, status = 200) => {
    res.writeHead(status, { 'content-type': 'application/json' });
    res.end(JSON.stringify(body));
  };

  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: [] });
  if (path === '/api/v1/agents//root/alpha/effort') return json({ effort: 'medium' });
  if (path === '/api/v1/agents//root/alpha/model') return json({ spec: 'demo:fast', group: null });
  if (path === '/api/v1/models') {
    return json({
      models: [{ model_name: 'fast', provider_name: 'demo', context_length: 128000, max_output_tokens: 8192, vision_ability: false, supports_function_calling: true, supports_streaming: true, supports_thinking: true, thinking_enabled: true, input_token_price: 0, output_token_price: 0, custom: false }],
      groups: [],
    });
  }
  if (path === '/api/v1/agents//root/alpha/compact' && req.method === 'POST') {
    stats.agentCompact += 1;
    res.writeHead(202);
    res.end();
    return;
  }
  if (path === '/api/v1/agents//root/alpha/messages' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      stats.agentMessages.push(JSON.parse(body));
      json({ ok: true }, 202);
    });
    return;
  }

  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/config/wiki.preferences') return json({ namespace: 'wiki.preferences', restart_required: false, values: {} });
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    res.write(': connected\n\n');
    return;
  }

  if (path === '/api/v1/wiki/entries') {
    const title = url.searchParams.get('title');
    if (title !== null) {
      return json({ entries: title === neuralEntry.title ? [neuralEntry] : [] });
    }
    return json({ entries: [neuralEntry] });
  }
  if (path === `/api/v1/wiki/entries/${neuralEntry.id}`) return json(neuralEntry);

  if (path === '/api/v1/acp/presets') return json({ presets: [] });
  if (path === '/api/v1/acp/harnesses') {
    return json({
      harnesses: [{ id: 'h1', name: 'Claude Code', preset: 'claude-code', command: 'claude', args: [], env: {}, env_remove: [], permission_mode: 'ask', attach_mcp: false, mcp_access: 'read_only', enabled: true, created_at: 1, updated_at: 1 }],
    });
  }
  if (path === '/api/v1/acp/sessions') return json({ sessions: [acpSession] });
  if (path === '/api/v1/acp/sessions/sess-1' && req.method === 'PATCH') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      const patch = JSON.parse(body || '{}');
      stats.acpRenames.push(patch);
      if (typeof patch.title === 'string') acpSession.title = patch.title.trim();
      json(acpSession);
    });
    return;
  }
  if (path === '/api/v1/acp/sessions/sess-1') return json(acpSession);
  if (path === '/api/v1/acp/sessions/sess-1/commands') {
    if (url.searchParams.get('probe') === 'true') stats.acpCommandProbes += 1;
    acpSession.available_commands = probedCommands;
    return json(probedCommands);
  }
  if (path === '/api/v1/acp/sessions/sess-1/prompt' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      stats.acpPrompts.push(JSON.parse(body));
      json({ turn_id: `turn-${stats.acpPrompts.length}`, queued: false });
    });
    return;
  }

  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1426', '--strictPort', '--bypass-lock'], {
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
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.goto(origin);
  const agentComposer = page.getByPlaceholder('输入消息…');
  await agentComposer.waitFor({ state: 'visible' });
  await page.waitForTimeout(200);

  // ── 1. Internal Agent: toolbar `/` trigger, Escape dismiss, `/compact` completes without sending ──
  await page.getByTestId('composer-slash-trigger').click();
  const slashMenu = page.getByTestId('composer-slash-menu');
  await slashMenu.waitFor({ state: 'visible' });
  await slashMenu.locator('[data-slash-option="/compact"]').waitFor({ state: 'visible' });
  await slashMenu.locator('[data-slash-option="/model"]').waitFor({ state: 'visible' });

  await page.keyboard.press('Escape');
  await slashMenu.waitFor({ state: 'detached' });
  assert.equal(await agentComposer.getAttribute('data-composer-value'), '/', 'Escape keeps typed slash');

  await agentComposer.pressSequentially('com');
  await slashMenu.waitFor({ state: 'visible' });
  await page.keyboard.press('Enter');
  await slashMenu.waitFor({ state: 'detached' });
  assert.equal(await agentComposer.getAttribute('data-composer-value'), '/compact ', 'Enter completes instead of auto-sending');
  assert.equal(stats.agentCompact, 0, 'completing /compact must not trigger send yet');
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(() => document.querySelector('[data-composer-input]')?.getAttribute('data-composer-value') === '');
  assert.equal(stats.agentCompact, 1, '/compact executed locally via Ctrl+Enter');
  assert.equal(stats.agentMessages.length, 0, '/compact was not sent as raw LLM text');

  // ── 2. Internal Agent: `/model` via Ctrl+Enter opens model picker instead of sending ──
  await agentComposer.fill('/model');
  await agentComposer.click();
  await page.keyboard.press('Control+Enter');
  await page.locator('[data-composer-popover]').getByText('fast').waitFor({ state: 'visible' });
  assert.equal(stats.agentMessages.length, 0, '/model opened picker instead of sending prompt');
  await page.keyboard.press('Escape');

  // ── 3. Paths like `/usr/bin` do not open the slash menu ──
  await agentComposer.click();
  await agentComposer.pressSequentially('/usr/bin');
  await page.waitForTimeout(100);
  assert.equal(await slashMenu.count(), 0, 'filesystem path must not trigger slash menu');
  await agentComposer.fill('');

  // ── 4. External ACP session: dormant command discovery, ranking, send & wikilink combo ──
  await page.evaluate(async () => {
    const { openAcpSessionTab } = await import('/src/features/acp/acp-store.ts');
    openAcpSessionTab('sess-1', 'Slash Test Session');
  });
  const acpPane = page.locator('[data-acp-session="sess-1"]');
  const acpComposer = acpPane.locator('[data-composer-input]');
  await acpComposer.waitFor({ state: 'visible' });

  // Trigger `/` on dormant session -> probes commands and groups Commands + Skills
  await acpComposer.click();
  await acpComposer.pressSequentially('/');
  const acpMenu = acpPane.getByTestId('composer-slash-menu');
  await acpMenu.waitFor({ state: 'visible' });
  await acpMenu.locator('[data-slash-option="/compact"]').waitFor({ state: 'visible' });
  await acpMenu.locator('[data-slash-option="/skill:probe"]').waitFor({ state: 'visible' });
  assert.equal(stats.acpCommandProbes, 1, 'dormant ACP session lazily probed commands once');

  // Exact match `/compact` ranks ahead of `/compact-all`; clicking option completes `/compact ` without sending
  await acpComposer.pressSequentially('compact');
  const firstSelected = await acpMenu.locator('[aria-selected="true"]').getAttribute('data-slash-option');
  assert.equal(firstSelected, '/compact', 'exact match /compact must outrank /compact-all');
  await acpMenu.locator('[data-slash-option="/compact"]').click();
  await acpMenu.waitFor({ state: 'detached' });
  assert.equal(await acpComposer.getAttribute('data-composer-value'), '/compact ', 'clicking command option completes instead of sending');
  assert.equal(stats.acpPrompts.length, 0, 'clicking command option must not send prompt');
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-acp-session="sess-1"] [data-composer-input]')?.getAttribute('data-composer-value') === '',
  );
  assert.equal(stats.acpPrompts.length, 1);
  assert.equal(stats.acpPrompts[0].text, '/compact');

  // Command with input_hint: Tab/Enter completes `/review `, highlights pill, shows ghost hint
  await acpComposer.pressSequentially('/rev');
  await acpMenu.waitFor({ state: 'visible' });
  await page.keyboard.press('Tab');
  await acpMenu.waitFor({ state: 'detached' });
  assert.equal(await acpComposer.getAttribute('data-composer-value'), '/review ');
  await acpComposer.locator('.cm-composer-slash-cmd[data-slash-command="review"]').waitFor({ state: 'visible' });
  await acpComposer.locator('.cm-composer-slash-hint').filter({ hasText: '<target>' }).waitFor({ state: 'visible' });

  // Combine `/review ` with a live-rendered Wiki `[[神经网络]]` link and send
  await acpComposer.pressSequentially('分析 [[神经网络]]');
  assert.equal(await acpComposer.locator('.cm-composer-slash-hint').count(), 0, 'ghost hint hides once args are typed');
  await acpComposer.locator('[data-wikilink="神经网络"].md-wikilink--resolved').waitFor({ state: 'visible' });
  await acpComposer.locator('.cm-composer-slash-cmd[data-slash-command="review"]').waitFor({ state: 'visible' });
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-acp-session="sess-1"] [data-composer-input]')?.getAttribute('data-composer-value') === '',
  );
  assert.equal(stats.acpPrompts.length, 2);
  assert.equal(stats.acpPrompts[1].text, '/review 分析 [[神经网络]]');

  // Codex `$` trigger filters strictly to `$`-prefixed skills
  await acpComposer.pressSequentially('$cod');
  await acpMenu.waitFor({ state: 'visible' });
  assert.equal(await acpMenu.locator('[role="option"]').count(), 1);
  await acpMenu.locator('[data-slash-option="$codex-skill"]').waitFor({ state: 'visible' });
  await page.keyboard.press('Enter');
  await acpMenu.waitFor({ state: 'detached' });
  await acpComposer.pressSequentially('检查公式');
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-acp-session="sess-1"] [data-composer-input]')?.getAttribute('data-composer-value') === '',
  );
  assert.equal(stats.acpPrompts.length, 3);
  assert.equal(stats.acpPrompts[2].text, '$codex-skill 检查公式');

  // `/rename <title>` is a local ACP session command: PATCH the title and do
  // not forward the command text to the external harness as a prompt.
  await acpComposer.fill('/rename Renamed ACP chat');
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-acp-session="sess-1"] [data-composer-input]')?.getAttribute('data-composer-value') === '',
  );
  assert.deepEqual(stats.acpRenames, [{ title: 'Renamed ACP chat' }]);
  assert.equal(stats.acpPrompts.length, 3, '/rename must not be sent to the harness');
  await acpPane.getByText('Renamed ACP chat', { exact: true }).first().waitFor({ state: 'visible' });

  assert.deepEqual(errors, []);
  console.log('composer-slash-commands: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

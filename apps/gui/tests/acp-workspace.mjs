// Independent ACP management & interactive session workspace Playwright test.
// Verifies:
// 1. Settings -> Models no longer mixes ACP providers into LLM model config.
// 2. External ACP has its own Activity Bar container, sidebar, harness management
//    tab (presets + draft/saved probe + CRUD), and dedicated session tab.
// 3. ACP session tab renders tool calls with inline diff, interactive Decision Gate
//    permission approval, dynamic ACP configOptions switching, and composer actions.
// Run with: node tests/acp-workspace.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1447';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1447', '--strictPort'],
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
  page.setDefaultNavigationTimeout(60000);
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error('PAGE ERROR', e.stack);
  });

  // Force English locale for deterministic assertions.
  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'en');
  });

  const presets = [
    {
      id: 'claude-code',
      name: 'Claude Code (ACP)',
      description: 'Official Claude Agent ACP adapter.',
      command: 'claude-agent-acp',
      args: [],
      env: { CLAUDE_AGENT_ACP_PROTOCOL: 'v1' },
      env_remove: ['CLAUDECODE'],
      detected: true,
      resolved_path: '/usr/local/bin/claude-agent-acp',
    },
  ];
  let harnesses = [];
  let sessions = [];
  const details = {};
  const calls = [];

  await page.route(`${origin}/api/session`, (r) => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace('/api/v1', '');
    const method = req.method();

    if (path === '/events') return;
    if (path === '/state') {
      return route.fulfill({
        json: {
          last_seq: 0,
          agents: [],
          contexts: {},
          display_settings: {
            collapse_thinking: false,
            collapse_tool_calls: false,
            collapse_tool_results: false,
          },
          model_catalog: { providers: [], models: [], groups: [], active_model: null },
        },
      });
    }
    if (path === '/model-config') {
      return route.fulfill({
        json: { providers: [], models: [], groups: [], active_model: null },
      });
    }
    if (path === '/embedding-config') {
      return route.fulfill({
        json: {
          enabled: false,
          base_url: 'http://127.0.0.1:11434',
          model: 'qwen3-embedding:0.6b',
          batch_size: 32,
          timeout_secs: 30,
        },
      });
    }
    if (path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/profiles') return route.fulfill({ json: ['researcher'] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/gateway/status') return route.fulfill({ json: { running: true } });
    if (path.startsWith('/bib/')) {
      return route.fulfill({
        json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 },
      });
    }

    // ── Independent ACP mock endpoints ──
    if (path === '/acp/presets' && method === 'GET') {
      return route.fulfill({ json: presets });
    }
    if (path === '/acp/harnesses' && method === 'GET') {
      return route.fulfill({ json: harnesses });
    }
    if (path === '/acp/probe' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      return route.fulfill({
        json: {
          ok: true,
          latency_ms: 28,
          protocol_version: 1,
          agent_info: { name: 'claude-agent-acp', title: 'Claude Agent', version: '0.115.1' },
          capabilities: {
            load_session: true,
            resume_session: true,
            close_session: true,
            fork_session: false,
            prompt_image: true,
            prompt_embedded_context: true,
            mcp_http: true,
            mcp_sse: false,
          },
          auth_methods: [],
          stderr: ['ready'],
          error: null,
        },
      });
    }
    if (path === '/acp/harnesses' && method === 'POST') {
      const body = req.postDataJSON();
      const created = {
        id: 'harness-1',
        ...body,
        created_at: Date.now(),
        updated_at: Date.now(),
      };
      harnesses = [...harnesses, created];
      calls.push({ method, path, body });
      return route.fulfill({ status: 201, json: created });
    }
    if (path === '/acp/sessions' && method === 'GET') {
      return route.fulfill({ json: sessions });
    }
    if (path === '/acp/sessions' && method === 'POST') {
      const body = req.postDataJSON();
      const h = harnesses.find((item) => item.id === body.harness_id);
      const now = Date.now();
      const summary = {
        id: 'sess-1',
        harness_id: body.harness_id,
        harness_name: h?.name ?? 'Claude Code (ACP)',
        title: body.title || 'Genomics Analysis',
        cwd: body.cwd || '/tmp/study',
        external_session_id: 'ext-1',
        permission_mode: body.permission_mode ?? 'ask',
        attach_mcp: body.attach_mcp ?? true,
        mcp_attached: true,
        status: 'waiting_permission',
        live: true,
        pending_permissions_count: 1,
        last_error: null,
        created_at: now,
        updated_at: now,
      };
      sessions = [summary];
      details['sess-1'] = {
        ...summary,
        agent_info: { name: 'claude-agent-acp', title: 'Claude Agent', version: '0.115.1' },
        capabilities: { mcp_http: true, load_session: true, resume_session: true, close_session: true, fork_session: false, prompt_image: true, prompt_embedded_context: true, mcp_sse: false },
        config_options: [
          {
            id: 'model',
            name: 'Model',
            category: 'model',
            current_value: 'sonnet',
            options: [
              { value: 'sonnet', name: 'Claude Sonnet' },
              { value: 'opus', name: 'Claude Opus' },
            ],
          },
        ],
        modes: null,
        available_commands: [{ name: 'compact', description: 'Compact harness context' }],
        plan: [{ content: 'Run differential expression script', status: 'in_progress', priority: 'high' }],
        usage: { used: 1200, size: 200000 },
        pending_permissions: [
          {
            request_id: 'perm-1',
            session_id: 'sess-1',
            tool_call_id: 'tc-1',
            title: 'Run Rscript analysis.R',
            kind: 'execute',
            locations: [{ path: '/tmp/study/analysis.R', line: 10 }],
            raw_input: { command: 'Rscript analysis.R' },
            options: [
              { option_id: 'allow-once', name: 'Allow once', kind: 'allow_once' },
              { option_id: 'reject-once', name: 'Reject', kind: 'reject_once' },
            ],
            created_at: now,
          },
        ],
        stderr: ['connected to MCP'],
        events: [
          { seq: 1, session_id: 'sess-1', turn_id: 't1', kind: 'user_prompt', payload: { text: 'Analyze cohort' }, created_at: now },
          {
            seq: 2,
            session_id: 'sess-1',
            turn_id: 't1',
            kind: 'tool_call',
            payload: {
              toolCallId: 'tc-1',
              title: 'Edit analysis.R',
              kind: 'edit',
              status: 'completed',
              locations: [{ path: '/tmp/study/analysis.R', line: 10 }],
              content: [{ type: 'diff', path: '/tmp/study/analysis.R', oldText: 'alpha <- 0.05', newText: 'alpha <- 0.01' }],
            },
            created_at: now,
          },
          { seq: 3, session_id: 'sess-1', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Prepared `analysis.R` for execution.' }, created_at: now },
        ],
      };
      calls.push({ method, path, body });
      return route.fulfill({ status: 201, json: details['sess-1'] });
    }
    if (path === '/acp/sessions/sess-1' && method === 'GET') {
      return route.fulfill({ json: details['sess-1'] });
    }
    if (path === '/acp/sessions/sess-1/permissions/perm-1' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      details['sess-1'].pending_permissions = [];
      details['sess-1'].pending_permissions_count = 0;
      details['sess-1'].status = 'idle';
      sessions = [{ ...sessions[0], pending_permissions_count: 0, status: 'idle' }];
      return route.fulfill({ status: 204, body: '' });
    }
    if (path === '/acp/sessions/sess-1/config' && method === 'PUT') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      details['sess-1'].config_options[0].current_value = body.value;
      return route.fulfill({ json: details['sess-1'].config_options });
    }

    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  // 1. Settings -> Models must NOT contain legacy ACP provider add buttons.
  const rail = page.locator('nav').first();
  await rail.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('heading', { name: 'Providers' }).waitFor();
  assert.equal(await page.getByRole('button', { name: /Add DeepSeek ACP/i }).count(), 0);
  assert.equal(await page.getByRole('button', { name: /Add Claude Code ACP/i }).count(), 0);

  // 2. Open independent External ACP sidebar -> Configure ACP harnesses tab.
  await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  await page.getByRole('button', { name: 'Configure ACP harnesses' }).click();
  await page.getByRole('heading', { name: 'External ACP Harnesses' }).waitFor();

  // Select Claude Code preset, probe draft, and save.
  await page.getByRole('button', { name: 'Use preset' }).first().click();
  await page.getByRole('button', { name: 'Probe', exact: true }).click();
  await page.getByText(/ACP v1 handshake OK/i).waitFor();
  await page.getByText('Claude Agent v0.115.1').waitFor();
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await page.getByRole('button', { name: 'New session', exact: true }).waitFor();

  // 3. Create an ACP session from the configured harness.
  await page.getByRole('button', { name: 'New session', exact: true }).click();
  await page.getByRole('button', { name: 'Create & open' }).click();

  // 4. Verify independent ACP session workspace renders diff, plan, Decision Gate & configOptions.
  await page.getByText('Permission approval required').waitFor();
  await page.getByText('Run Rscript analysis.R').waitFor();
  await page.getByText('alpha <- 0.01').waitFor();
  await page.getByText(/Execution plan \(0\/1\)/).waitFor();

  // Switch ACP config option live via the header select.
  await page.getByLabel('Model', { exact: true }).selectOption('opus');
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/sess-1/config')?.body,
    { config_id: 'model', value: 'opus' },
  );

  // Approve pending permission via Decision Gate card.
  await page.getByRole('button', { name: 'Allow once' }).click();
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/sess-1/permissions/perm-1')?.body,
    { outcome: 'selected', option_id: 'allow-once' },
  );

  assert.equal(errors.length, 0, `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-workspace.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

// Independent ACP management & interactive session workspace Playwright test.
// Verifies:
// 1. Settings -> Models no longer mixes ACP providers into LLM model config.
// 2. External ACP has its own Activity Bar container, sidebar, harness management
//    tab (36-harness Orca catalog + Scan local harnesses + live ACP Registry +
//    draft/saved probe with clickable auth methods + CRUD), and dedicated session tab.
// 3. ACP session tab renders tool calls with inline diff, interactive Decision Gate
//    permission approval, dynamic ACP configOptions & legacy model switching.
// Run with: node tests/acp-workspace.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1447';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1447', '--strictPort', '--bypass-lock'],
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

  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'en');
  });

  const presets = [
    {
      id: 'claude-code',
      name: 'Claude Code',
      description: 'Official Claude Agent ACP adapter.',
      category: 'flagship',
      command: 'claude-agent-acp',
      args: [],
      fallback_command: 'npx',
      fallback_args: ['-y', '@agentclientprotocol/claude-agent-acp'],
      env: { CLAUDE_AGENT_ACP_PROTOCOL: 'v1' },
      env_remove: ['CLAUDECODE'],
      detected: true,
      availability: 'native',
      host_cli_detected: true,
      resolved_path: '/usr/local/bin/claude-agent-acp',
      install_hint: 'npm i -g @agentclientprotocol/claude-agent-acp',
      supports_wire_permission_modes: false,
    },
    {
      id: 'antigravity',
      name: 'Google Antigravity',
      description: 'Google Antigravity CLI (`agy acp`).',
      category: 'flagship',
      command: 'agy',
      args: ['acp'],
      fallback_command: null,
      fallback_args: [],
      env: { AGY_CLI_DISABLE_AUTO_UPDATE: 'true' },
      env_remove: [],
      detected: true,
      availability: 'native',
      host_cli_detected: false,
      resolved_path: '/home/wjx/.local/bin/agy',
      install_hint: 'Install agy',
      supports_wire_permission_modes: true,
    },
    {
      id: 'codex',
      name: 'Codex',
      description: 'OpenAI Codex via codex-acp.',
      category: 'flagship',
      command: 'codex-acp',
      args: [],
      fallback_command: 'npx',
      fallback_args: ['-y', '@agentclientprotocol/codex-acp'],
      env: {},
      env_remove: [],
      detected: false,
      availability: 'fallback',
      host_cli_detected: true,
      resolved_path: '/usr/bin/npx',
      install_hint: 'npm i -g @agentclientprotocol/codex-acp',
      supports_wire_permission_modes: false,
    },
    {
      id: 'dsh',
      name: 'DeepSeek Harness',
      description: 'DeepSeek Harness via dsh --profile acp.',
      category: 'flagship',
      command: 'dsh',
      args: ['--profile', 'acp'],
      fallback_command: null,
      fallback_args: [],
      env: { DSH_PERMISSION_MODE: 'danger-full-access' },
      env_remove: ['DSH_PERMISSION_MODE'],
      detected: false,
      availability: 'unavailable',
      host_cli_detected: false,
      resolved_path: null,
      install_hint: 'Install DeepSeek Harness CLI',
      supports_wire_permission_modes: false,
    },
  ];
  const registry = [
    {
      id: 'fast-agent',
      name: 'fast-agent',
      version: '0.10.66',
      description: 'Code and build agents with multi-provider support.',
      repository: 'https://github.com/evalstate/fast-agent',
      distribution: 'uvx',
      command: 'uvx',
      args: ['fast-agent-acp==0.10.66', '-x'],
      env: { FAST_AGENT_MODEL: 'codexplan' },
      runnable: true,
      archive_url: null,
    },
  ];
  let harnesses = [];
  let sessions = [];
  const details = {};
  const calls = [];
  const harnessStartup = Promise.withResolvers();
  const harnessShutdown = Promise.withResolvers();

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
    if (path === '/acp/registry' && method === 'GET') {
      calls.push({ method, path });
      return route.fulfill({ json: registry });
    }
    if (path === '/acp/harnesses' && method === 'GET') {
      return route.fulfill({ json: harnesses });
    }
    if (path === '/acp/harnesses/discover' && method === 'POST') {
      calls.push({ method, path });
      const now = Date.now();
      const added = [
        {
          id: 'harness-agy',
          name: 'Google Antigravity',
          preset: 'antigravity',
          command: 'agy',
          args: ['acp'],
          env: { AGY_CLI_DISABLE_AUTO_UPDATE: 'true' },
          env_remove: [],
          default_cwd: null,
          auth_method: null,
          permission_mode: 'ask',
          attach_mcp: true,
          enabled: true,
          created_at: now,
          updated_at: now,
        },
      ];
      harnesses = [...harnesses, ...added];
      return route.fulfill({ json: { added, skipped_existing: [], scanned: 36 } });
    }
    if (path === '/acp/probe' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      return route.fulfill({
        json: {
          ok: true,
          latency_ms: 28,
          protocol_version: 1,
          agent_info: { name: 'Antigravity ACP Server', title: 'Antigravity', version: '1.5.30' },
          capabilities: {
            load_session: true,
            resume_session: true,
            close_session: true,
            fork_session: true,
            additional_directories: true,
            prompt_image: true,
            prompt_embedded_context: true,
            mcp_http: true,
            mcp_sse: false,
          },
          auth_methods: [
            { id: 'oauth-personal', name: 'Continue with Google', description: 'Google OAuth' },
          ],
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
        harness_name: h?.name ?? 'Claude Code',
        title: body.title || 'Genomics Analysis',
        cwd: body.cwd || '/tmp/study',
        additional_dirs: body.additional_dirs ?? [],
        external_session_id: 'ext-1',
        permission_mode: body.permission_mode ?? 'ask',
        attach_mcp: body.attach_mcp ?? true,
        mcp_attached: true,
        status: 'stopped',
        live: false,
        pending_permissions_count: 1,
        last_error: null,
        created_at: now,
        updated_at: now,
      };
      sessions = [summary];
      details['sess-1'] = {
        ...summary,
        agent_info: { name: 'claude-agent-acp', title: 'Claude Agent', version: '0.115.1' },
        capabilities: { mcp_http: true, load_session: true, resume_session: true, close_session: true, fork_session: false, additional_directories: true, prompt_image: true, prompt_embedded_context: true, mcp_sse: false },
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
          {
            id: 'effort',
            name: 'Effort',
            category: 'thought_level',
            current_value: 'default',
            options: [
              { value: 'default', name: 'Default' },
              { value: 'high', name: 'High' },
            ],
          },
        ],
        modes: null,
        models: null,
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
          {
            seq: 3,
            session_id: 'sess-1',
            turn_id: 't1',
            kind: 'tool_call',
            payload: { toolCallId: 'tc-2', title: 'Read analysis.R', kind: 'read', status: 'completed' },
            created_at: now,
          },
          { seq: 4, session_id: 'sess-1', turn_id: 't1', kind: 'assistant_message', payload: { text: 'Prepared `analysis.R` for execution.' }, created_at: now },
        ],
      };
      calls.push({ method, path, body });
      return route.fulfill({ status: 201, json: details['sess-1'] });
    }
    if (path === '/acp/sessions/sess-1' && method === 'GET') {
      return route.fulfill({ json: details['sess-1'] });
    }
    if (path === '/acp/sessions/sess-1/start' && method === 'POST') {
      calls.push({ method, path });
      await harnessStartup.promise;
      const active = { status: 'waiting_permission', live: true };
      Object.assign(details['sess-1'], active);
      sessions = [{ ...sessions[0], ...active }];
      return route.fulfill({ json: details['sess-1'] });
    }
    if (path === '/acp/sessions/sess-1/stop' && method === 'POST') {
      calls.push({ method, path });
      await harnessShutdown.promise;
      const stopped = { status: 'stopped', live: false };
      Object.assign(details['sess-1'], stopped);
      sessions = [{ ...sessions[0], ...stopped }];
      return route.fulfill({ json: sessions[0] });
    }
    if (path === '/acp/sessions/sess-1' && method === 'PATCH') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      if (body.permission_mode) {
        details['sess-1'].permission_mode = body.permission_mode;
        sessions = [{ ...sessions[0], permission_mode: body.permission_mode }];
      }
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
      const opt = details['sess-1'].config_options.find((item) => item.id === body.config_id);
      if (opt) opt.current_value = body.value;
      return route.fulfill({ json: details['sess-1'].config_options });
    }
    if (path === '/acp/sessions/sess-1/prompt' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      return route.fulfill({
        status: 502,
        json: {
          error:
            'protocol error: Internal error: mcp-client(autonomics): initial connection failed (code -32603)',
        },
      });
    }

    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  // 1. Settings panel includes the unified ACP Harnesses section, while Models stays free of legacy ACP buttons.
  const rail = page.locator('nav').first();
  await rail.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('heading', { name: 'Providers' }).waitFor();
  await page.locator('[data-settings-nav="acp"]').waitFor();
  assert.equal(await page.getByRole('button', { name: /Add DeepSeek ACP/i }).count(), 0);
  assert.equal(await page.getByRole('button', { name: /Add Claude Code ACP/i }).count(), 0);

  // 2. External ACP sidebar header -> Manage harnesses routes into the same unified Settings -> ACP section.
  //    The sidebar has no harnesses tab of its own.
  await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  await page.locator('[data-acp-sidebar-tab="harnesses"]').waitFor({ state: 'detached' });
  // The header gear is the one that carries a title as well as an aria-label.
  await page.locator('button[aria-label="Manage harnesses"][title="Manage harnesses"]').click();
  const acpBlock = page.locator('[data-settings-block="acp"]');
  await acpBlock.getByRole('heading', { name: 'ACP Harnesses' }).waitFor();
  await acpBlock.getByRole('heading', { name: 'Installed' }).waitFor();
  await acpBlock.getByText('3 detected').waitFor();
  await acpBlock.getByRole('heading', { name: 'Available to install' }).waitFor();
  await acpBlock.getByText('1 agents').waitFor();
  await acpBlock.getByText('DeepSeek Harness').waitFor();
  // Must stay inside the single Settings workbench tab (no duplicate ACP Harnesses editor tab).
  const editorTabs = page.getByRole('tablist', { name: 'Editor tabs' });
  assert.equal(await editorTabs.getByText('Settings', { exact: true }).count(), 1);
  assert.equal(await editorTabs.getByText('ACP Harnesses', { exact: true }).count(), 0);

  // Test Scan & import auto-discovery.
  await acpBlock.getByRole('button', { name: 'Scan & import' }).click();
  await acpBlock.getByRole('switch', { name: 'Google Antigravity', exact: true }).waitFor();
  assert.ok(calls.some((c) => c.path === '/acp/harnesses/discover'));

  // Test live ACP Registry toggle inside Available to install loads community/vendor agents.
  await acpBlock.getByRole('button', { name: 'ACP Registry' }).click();
  await acpBlock.getByText('fast-agent', { exact: true }).waitFor();
  assert.ok(calls.some((c) => c.path === '/acp/registry'));

  // Switch back to Built-in, expand Claude Code inline, probe & pick auth method, add & enable.
  await acpBlock.getByRole('button', { name: 'Built-in' }).click();
  await acpBlock.getByRole('button', { name: /Claude Code/i }).click();
  await acpBlock.getByRole('button', { name: 'Probe', exact: true }).click();
  await acpBlock.getByText(/ACP v1 handshake OK/i).waitFor();
  await acpBlock.getByRole('button', { name: /Continue with Google \(oauth-personal\)/ }).click();
  await acpBlock.getByRole('button', { name: 'Add & enable', exact: true }).click();
  assert.equal(
    calls.find((c) => c.method === 'POST' && c.path === '/acp/harnesses')?.body?.auth_method,
    'oauth-personal',
  );

  // Expand DeepSeek Harness in Available to install to verify inline Permissions & Command helper text.
  await acpBlock.getByRole('button', { name: /DeepSeek Harness/i }).click();
  await acpBlock.getByText(/enter the full path to its executable/i).waitFor();

  // 3. Create an ACP session from a configured harness (auto_start warms up models).
  const harnessActions = acpBlock.locator('div')
    .filter({ has: page.getByRole('switch', { name: 'Google Antigravity', exact: true }) })
    .filter({ has: page.getByRole('button', { name: 'More actions', exact: true }) }).last();
  await harnessActions.getByRole('button', { name: 'More actions', exact: true }).click();
  await page.getByRole('menuitem', { name: 'New session', exact: true }).click();
  const launchDialog = page.locator('[data-acp-launch-dialog]');
  await launchDialog.locator('[role="radio"][aria-checked="true"]').first().waitFor();
  await launchDialog.locator('[data-acp-launch-prompt]').waitFor();
  await launchDialog.locator('[data-acp-launch-options] button').first().click();
  await launchDialog.locator('[data-launch-option="permission:auto_allow_workspace"]').waitFor();
  await launchDialog.locator('[data-launch-option="permission:ask"]').click();
  await page.getByRole('button', { name: 'Create & open' }).click();
  assert.equal(
    calls.find((c) => c.method === 'POST' && c.path === '/acp/sessions')?.body?.auto_start,
    true,
  );

  // 4. Verify the ACP session reuses the shared agent transcript + composer:
  //    decision gate, work container with the tool diff, composer model pill.
  //    The session inspector (overview, shared AgentPlan, settings, view
  //    toggles) docks in the right-hand settings sidebar.
  const sessionView = page.locator('[data-acp-session="sess-1"]');
  const composer = sessionView.locator('[data-composer-input]');
  await sessionView.getByRole('button', { name: 'Google Antigravity is inactive. Click to start' }).click();
  const starting = sessionView.getByRole('button', { name: 'Starting Google Antigravity…' });
  await starting.waitFor();
  assert.equal(await starting.isDisabled(), true);
  await composer.fill('Keep this draft through startup');
  harnessStartup.resolve();
  await sessionView.getByRole('button', { name: 'Send', exact: true }).waitFor();
  assert.equal(await composer.getAttribute('data-composer-value'), 'Keep this draft through startup');
  assert.equal(calls.filter((call) => call.path === '/acp/sessions/sess-1/start').length, 1);
  assert.equal(calls.some((call) => call.path === '/acp/sessions/sess-1/prompt'), false);
  await composer.fill('');

  const stopProcess = sessionView.getByRole('button', { name: 'Stop process', exact: true });
  assert.equal(await stopProcess.count(), 0, 'waiting for permission is not idle');

  // The gate's heading is the request's own title; `Permission approval required` is only its aria-label.
  await sessionView.locator('[data-acp-permission-gate="perm-1"]').waitFor();
  await sessionView.getByText('Run Rscript analysis.R').waitFor();
  assert.equal(await sessionView.getByTestId('composer-model-label').textContent(), 'Claude Sonnet');
  assert.equal(await sessionView.getByLabel('Model', { exact: true }).count(), 0, 'model lives in the composer pill, not a header select');
  // Consecutive tool steps fold into the shared work container (collapsed by default).
  await sessionView.locator('[data-slot="work-trigger"]').first().click();
  await sessionView.getByText('alpha <- 0.01').waitFor();
  await sessionView.locator('[data-slot="trace-line"]', { hasText: 'Edit analysis.R' })
    .locator('svg.lucide-file-pen').waitFor({ state: 'visible' });
  await sessionView.locator('[data-slot="trace-line"]', { hasText: 'Read analysis.R' })
    .locator('svg.lucide-eye').waitFor({ state: 'visible' });

  const sessionTab = editorTabs.getByRole('tab', {
    name: await editorTabs.locator('[role="tab"][aria-selected="true"]').getAttribute('aria-label'),
    exact: true,
  });
  const settingsTab = editorTabs.getByRole('tab', { name: 'Settings', exact: true });
  const settings = page.locator('[data-settings-shell]');
  for (const hide of [true, false]) {
    await settingsTab.click();
    await settings.getByRole('tab', { name: 'Appearance', exact: true }).click();
    const visibility = settings.getByRole('switch', { name: 'Show tool call results' });
    assert.equal(await visibility.getAttribute('aria-checked'), String(hide));
    const saved = page.waitForResponse(response =>
      response.url().endsWith('/api/v1/settings') && response.request().method() === 'PUT',
    );
    await visibility.click();
    assert.deepEqual((await saved).request().postDataJSON(), { key: 'hide_tool_results', value: hide ? '1' : '0' });
    await sessionTab.click();
    const work = sessionView.locator('[data-slot="work-trigger"]').first();
    if (await work.getAttribute('aria-expanded') === 'false') await work.click();
    await sessionView.getByText('Edit analysis.R', { exact: true }).waitFor({ state: 'visible' });
    await sessionView.getByText('alpha <- 0.01').waitFor({ state: hide ? 'detached' : 'visible' });
  }

  // Open the session's own collapsible navigation sidebar; the settings
  // inspector moved to the right sidebar, docked by default on wide panes.
  const navToggle = sessionView.getByRole('button', { name: 'Toggle side bar' });
  if ((await navToggle.getAttribute('aria-pressed')) !== 'true') await navToggle.click();
  const visibleSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="left"]:visible').first();
  // The sidebar only lists sessions; harnesses are launched from the "+" picker.
  assert.equal(
    await visibleSidebar.locator('[role="list"][aria-label="Configured harnesses"]').count(),
    0,
    'no harness list in the sidebar',
  );
  assert.equal(await visibleSidebar.locator('[data-acp-sidebar-tab="harnesses"]').count(), 0);
  assert.equal(await visibleSidebar.locator('[data-acp-sidebar-tab="overview"]').count(), 0, 'session settings moved to the right sidebar');
  const settingsSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="right"]:visible');
  await settingsSidebar.getByRole('tab', { name: 'Session settings' }).click();
  await settingsSidebar.getByText('0 / 1 completed').waitFor();
  await settingsSidebar.getByText('Run differential expression script').waitFor();
  await settingsSidebar.getByText('Collapse thinking').waitFor();
  // The status-row toggle collapses and restores the settings sidebar.
  const settingsToggle = sessionView.getByRole('button', { name: 'Toggle session settings' });
  await settingsToggle.click();
  await settingsSidebar.waitFor({ state: 'detached' });
  await settingsToggle.click();
  await settingsSidebar.waitFor({ state: 'visible' });

  await sessionView.getByRole('button', { name: 'Switch model' }).click();
  await page.locator('[data-model-option="acp:Claude Opus"]').click();
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/sess-1/config' && c.body?.config_id === 'model')?.body,
    { config_id: 'model', value: 'opus' },
  );

  // Composer reasoning-effort pill reuses AgentComposer's built-in effort switcher.
  assert.equal(await sessionView.getByTestId('composer-effort-label').textContent(), 'Default');
  await sessionView.getByRole('button', { name: 'Reasoning effort' }).click();
  await page.locator('[data-effort-option="high"]').click();
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/sess-1/config' && c.body?.config_id === 'effort')?.body,
    { config_id: 'effort', value: 'high' },
  );

  // Composer permission pill switches the session's permission policy in place.
  const permissionPill = sessionView.getByRole('button', { name: 'Permissions', exact: true });
  assert.equal(await permissionPill.getByTestId('composer-permission-label').textContent(), 'Ask every time');
  await permissionPill.click();
  await page.locator('[data-permission-option="auto_allow_workspace"]').click();
  assert.deepEqual(
    calls.find((c) => c.method === 'PATCH' && c.path === '/acp/sessions/sess-1')?.body,
    { permission_mode: 'auto_allow_workspace' },
  );
  await page.waitForFunction(
    () => document.querySelector('[data-acp-session="sess-1"] [data-testid="composer-permission-label"]')?.textContent === 'Auto-allow workspace',
  );

  await sessionView.getByRole('button', { name: 'Allow once' }).click();
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/sess-1/permissions/perm-1')?.body,
    { outcome: 'selected', option_id: 'allow-once' },
  );

  await stopProcess.waitFor();
  await composer.fill(' ');
  await stopProcess.waitFor({ state: 'hidden' });

  // 5. Failed ACP prompt renders the error directly in that session's message
  //    list (not only as a toast notification) and restores the user draft.
  await composer.fill('Trigger startup error');
  await composer.press('Control+Enter');
  await sessionView
    .getByText(
      'protocol error: Internal error: mcp-client(autonomics): initial connection failed (code -32603)',
    )
    .waitFor();
  assert.equal(await composer.getAttribute('data-composer-value'), 'Trigger startup error');

  await composer.fill('');
  await stopProcess.click();
  const stopping = sessionView.getByRole('button', { name: 'Stopping Google Antigravity…' });
  await stopping.waitFor();
  assert.equal(await stopping.isDisabled(), true);
  harnessShutdown.resolve();
  await sessionView.getByRole('button', { name: 'Google Antigravity is inactive. Click to start' }).waitFor();
  assert.equal(calls.filter((call) => call.path === '/acp/sessions/sess-1/stop').length, 1);

  assert.equal(errors.length, 0, `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-workspace.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

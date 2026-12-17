// External harness account usage in the status bar (Playwright).
// Verifies the quota chips, the popover's windows / countdowns / stale note,
// the Used-Remaining and Compact-Detailed switches, pinning, the refresh
// request, and that saving or clearing a credential only ever sends the
// typed fields to the gateway.
// Run with: node tests/acp-account-usage.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1451';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1451', '--strictPort', '--bypass-lock'],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

let output = '';
let browser;
const errors = [];
server.stdout.on('data', (chunk) => { output += chunk; });
server.stderr.on('data', (chunk) => { output += chunk; });

const emptyCredentials = {
  deepseek: { provider: 'deepseek', configured_in_vault: false, saved_fields: [], supports_vault_credentials: true },
  minimax: { provider: 'minimax', configured_in_vault: false, saved_fields: [], supports_vault_credentials: true },
  'opencode-go': { provider: 'opencode-go', configured_in_vault: false, saved_fields: [], supports_vault_credentials: true },
  zcode: { provider: 'zcode', configured_in_vault: false, saved_fields: [], supports_vault_credentials: true },
};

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

  const now = Date.now();
  const hour = 60 * 60 * 1000;
  const usage = {
    providers: {
      claude: {
        provider: 'claude',
        status: 'ok',
        session: { used_percent: 42, window_minutes: 300, resets_at: now + 42 * 60 * 1000 },
        weekly: { used_percent: 18, window_minutes: 10080, resets_at: now + 50 * hour },
        fable_weekly: null,
        monthly: null,
        buckets: [],
        extra_usage: {
          enabled: true,
          currency_code: 'USD',
          spent: 12.4,
          spend_limit: 50,
          spent_percent: 24.8,
        },
        plan_type: 'Pro',
        updated_at: now,
        error: null,
        metadata: { source: 'oauth', last_successful_source: 'oauth' },
      },
      codex: {
        provider: 'codex',
        status: 'error',
        session: { used_percent: 91, window_minutes: 300, resets_at: now + 3 * hour + 15 * 60 * 1000 },
        weekly: { used_percent: 64, window_minutes: 10080, resets_at: now + 2 * 24 * hour + 4 * hour },
        buckets: [],
        plan_type: 'Plus',
        updated_at: now - 60_000,
        error: 'Codex usage is temporarily rate limited.',
        metadata: {
          source: 'web',
          failure_kind: 'rate-limited',
          stale: true,
          last_successful_source: 'web',
        },
      },
      gemini: {
        provider: 'gemini',
        status: 'ok',
        session: { used_percent: 75, window_minutes: 60, resets_at: now + hour },
        buckets: [
          { name: 'Pro', group: 'Gemini 3 Pro', used_percent: 75, window_minutes: 60, resets_at: now + hour },
          { name: 'Flash', group: 'Gemini 3 Pro', used_percent: 10, window_minutes: 60, resets_at: now + hour },
        ],
        updated_at: now,
        metadata: { source: 'web' },
      },
      deepseek: {
        provider: 'deepseek',
        status: 'ok',
        buckets: [],
        prepaid_balance: {
          available: true,
          entries: [
            { currency_code: 'USD', total: 12.4, granted: 2.4, topped_up: 10 },
            { currency_code: 'CNY', total: 88.5, granted: 50, topped_up: 38.5 },
          ],
        },
        updated_at: now,
        metadata: { source: 'web', credential_source: 'api-key' },
      },
      kimi: {
        provider: 'kimi',
        status: 'unavailable',
        buckets: [],
        updated_at: now,
        error: 'Not signed in to Kimi Code',
        metadata: { source: 'oauth', failure_kind: 'missing-credentials' },
      },
    },
    preferences: {
      enabled_providers: {},
      pinned_providers: [],
      percentage_display: 'used',
      status_bar_mode: 'compact',
      poll_interval_secs: 300,
      gemini_cli_oauth_enabled: false,
      minimax_endpoint_mode: 'overseas',
      zcode_site: 'zai',
    },
    credentials: { ...emptyCredentials },
    refreshing: false,
    last_full_refresh_at: now,
  };
  const calls = [];
  let refreshing = false;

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
          display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
          model_catalog: { providers: [], models: [], groups: [], active_model: null },
        },
      });
    }
    if (path === '/model-config') {
      return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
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
    if (path === '/acp/presets') return route.fulfill({ json: [] });
    if (path === '/acp/harnesses') return route.fulfill({ json: [] });
    if (path === '/acp/sessions') return route.fulfill({ json: [] });

    // ── Account usage mock endpoints ──
    if (path === '/acp/usage' && method === 'GET') {
      return route.fulfill({ json: { ...usage, refreshing } });
    }
    if (path === '/acp/usage/refresh' && method === 'POST') {
      calls.push({ method, path, body: req.postData() ? req.postDataJSON() : null });
      usage.last_full_refresh_at = Date.now();
      return route.fulfill({ json: { ...usage, refreshing } });
    }
    if (path === '/acp/usage/preferences' && method === 'PUT') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      if (body.percentage_display) usage.preferences.percentage_display = body.percentage_display;
      if (body.status_bar_mode) usage.preferences.status_bar_mode = body.status_bar_mode;
      if (body.pinned_providers) usage.preferences.pinned_providers = body.pinned_providers;
      if (body.enabled_providers) {
        usage.preferences.enabled_providers = { ...usage.preferences.enabled_providers, ...body.enabled_providers };
      }
      if (body.gemini_cli_oauth_enabled !== undefined) {
        usage.preferences.gemini_cli_oauth_enabled = body.gemini_cli_oauth_enabled;
      }
      if (body.zcode_site) usage.preferences.zcode_site = body.zcode_site;
      if (body.minimax_endpoint_mode) usage.preferences.minimax_endpoint_mode = body.minimax_endpoint_mode;
      return route.fulfill({ json: { ...usage, refreshing } });
    }
    const credential = path.match(/^\/acp\/usage\/credentials\/([a-z-]+)$/);
    if (credential && method === 'PUT') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      const provider = credential[1];
      const kept = new Set(usage.credentials[provider].saved_fields);
      for (const [field, value] of Object.entries(body.fields)) {
        if (String(value).trim()) kept.add(field);
        else kept.delete(field);
      }
      usage.credentials[provider] = {
        ...usage.credentials[provider],
        configured_in_vault: kept.size > 0,
        saved_fields: [...kept],
      };
      return route.fulfill({ json: { ...usage, refreshing } });
    }
    if (credential && method === 'DELETE') {
      const provider = credential[1];
      calls.push({ method, path, body: null });
      usage.credentials[provider] = { ...emptyCredentials[provider] };
      return route.fulfill({ json: { ...usage, refreshing } });
    }

    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + method + ' ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  const trigger = page.getByTestId('acp-usage-trigger');
  await trigger.waitFor();

  // 1. Chips: the three accounts with a reading, shortest window, tone by usage.
  const claudeChip = page.getByTestId('acp-usage-chip-claude');
  const codexChip = page.getByTestId('acp-usage-chip-codex');
  const geminiChip = page.getByTestId('acp-usage-chip-gemini');
  await claudeChip.waitFor();
  assert.match(await claudeChip.innerText(), /42%/);
  assert.equal(await claudeChip.getAttribute('data-tone'), 'normal');
  assert.match(await codexChip.innerText(), /91%/);
  assert.equal(await codexChip.getAttribute('data-tone'), 'critical');
  // A failed refresh keeps the last reading and flags it.
  assert.equal(await codexChip.getByTestId('acp-usage-chip-codex-warn').count(), 1);
  assert.equal(await claudeChip.getByTestId('acp-usage-chip-claude-warn').count(), 0);
  assert.match(await geminiChip.innerText(), /75%/);
  assert.equal(await geminiChip.getAttribute('data-tone'), 'warn');
  assert.equal(await page.getByTestId('acp-usage-chip-deepseek').count(), 0, 'only three chips when none is pinned');

  // 2. The popover shows every window, its countdown, the stale note and the accounts not available.
  await trigger.click();
  const popover = page.getByTestId('acp-usage-popover');
  await popover.waitFor();
  const claudeCard = page.getByTestId('acp-usage-card-claude');
  await claudeCard.getByText('Pro', { exact: true }).waitFor();
  const sessionRow = page.getByTestId('acp-usage-window-claude-session');
  assert.match(await sessionRow.innerText(), /5h[\s\S]*42%/);
  assert.match(await sessionRow.innerText(), /4[12]m/, 'the reset countdown');
  const weeklyRow = page.getByTestId('acp-usage-window-claude-weekly');
  assert.match(await weeklyRow.innerText(), /7d[\s\S]*18%/);
  assert.match(await weeklyRow.innerText(), /2d 1h|2d 2h/, 'a reset days away reads as days and hours');
  assert.match(await page.getByTestId('acp-usage-extra-claude').innerText(), /\$12\.40\s*\/\s*\$50\.00/);
  const codexError = page.getByTestId('acp-usage-error-codex');
  assert.match(await codexError.innerText(), /Showing the last reading — Codex usage is temporarily rate limited\./);
  // Per-model buckets of one account each get their own row.
  assert.equal(await page.getByTestId('acp-usage-window-gemini-Pro').count(), 1);
  assert.equal(await page.getByTestId('acp-usage-window-gemini-Flash').count(), 1);
  const away = page.getByTestId('acp-usage-away');
  assert.match(await away.innerText(), /1 account\(s\) not available/);
  await away.locator('summary').click();
  assert.match(await away.innerText(), /Kimi Code — Not signed in to Kimi Code/);

  // 3. Used -> Remaining is one preference patch, and the chips follow.
  await page.getByTestId('acp-usage-display-remaining').click();
  await page.getByText('58%', { exact: true }).first().waitFor();
  const displayCall = calls.find((c) => c.path === '/acp/usage/preferences' && c.body.percentage_display);
  assert.deepEqual(displayCall.body, { percentage_display: 'remaining' });
  assert.match(await claudeChip.innerText(), /58%/);
  assert.match(await sessionRow.innerText(), /58%/);

  // 4. Compact -> Detailed shows the window names.
  await page.getByTestId('acp-usage-mode-verbose').click();
  await claudeChip.getByText(/5h 58% · 7d 82%/).waitFor();

  // Back to used / compact for the rest.
  await page.getByTestId('acp-usage-display-used').click();
  await page.getByTestId('acp-usage-mode-compact').click();
  await claudeChip.getByText(/42%/).waitFor();

  // 5. Refresh asks the gateway to re-read every account.
  const before = calls.filter((c) => c.path === '/acp/usage/refresh').length;
  await page.getByTestId('acp-usage-refresh-claude').click();
  await page.getByTestId('acp-usage-refresh').click();
  await page.waitForResponse((r) => r.url().endsWith('/acp/usage/refresh') && r.request().method() === 'POST');
  const refreshes = calls.filter((c) => c.path === '/acp/usage/refresh').slice(before);
  assert.equal(refreshes.length, 2);
  assert.deepEqual(refreshes[0].body, { provider: 'claude', force: true });
  assert.deepEqual(refreshes[1].body, {});

  // 6. Configure: pin DeepSeek (a balance, so a currency chip), stop tracking Kimi.
  await page.getByTestId('acp-usage-configure').click();
  const configure = page.getByTestId('acp-usage-configure-view');
  await configure.waitFor();
  await page.getByTestId('acp-usage-config-pin-deepseek').click();
  await page.getByTestId('acp-usage-chip-deepseek').waitFor();
  assert.match(await page.getByTestId('acp-usage-chip-deepseek').innerText(), /\$12\.40/);
  const pinCall = calls.filter((c) => c.body && c.body.pinned_providers).pop();
  assert.deepEqual(pinCall.body, { pinned_providers: ['deepseek'] });
  await page.getByTestId('acp-usage-config-track-kimi').click();
  await page.waitForFunction(
    () => document.querySelector('[data-testid="acp-usage-config-track-kimi"]')?.getAttribute('aria-checked') === 'false',
  );
  const trackCall = calls.filter((c) => c.body && c.body.enabled_providers).pop();
  assert.deepEqual(trackCall.body, { enabled_providers: { kimi: false } });

  // 7. The Gemini CLI OAuth switch is off until turned on.
  const oauth = page.getByTestId('acp-usage-gemini-oauth');
  assert.equal(await oauth.getAttribute('aria-checked'), 'false');
  await oauth.click();
  await page.waitForFunction(
    () => document.querySelector('[data-testid="acp-usage-gemini-oauth"]')?.getAttribute('aria-checked') === 'true',
  );
  assert.deepEqual(
    calls.filter((c) => c.body && c.body.gemini_cli_oauth_enabled !== undefined).pop().body,
    { gemini_cli_oauth_enabled: true },
  );

  // 8. Credentials: only typed fields are sent, the value never comes back, clearing removes it.
  const deepseekStatus = page.getByTestId('acp-usage-credential-deepseek-status');
  assert.match(await deepseekStatus.innerText(), /Not configured/);
  const saveButton = page.getByTestId('acp-usage-credential-deepseek-save');
  assert.equal(await saveButton.isDisabled(), true, 'nothing to save while blank');
  await page.getByTestId('acp-usage-credential-deepseek-api_key').fill('sk-typed-secret-value');
  await saveButton.click();
  await deepseekStatus.getByText(/Saved: api_key/).waitFor();
  const saveCall = calls.filter((c) => c.path === '/acp/usage/credentials/deepseek' && c.method === 'PUT').pop();
  assert.deepEqual(saveCall.body, { fields: { api_key: 'sk-typed-secret-value' } });
  assert.equal(await page.getByTestId('acp-usage-credential-deepseek-api_key').inputValue(), '', 'the typed secret is not kept in the form');
  assert.equal(
    (await page.content()).includes('sk-typed-secret-value'),
    false,
    'the saved secret is never rendered',
  );
  await page.getByTestId('acp-usage-credential-deepseek-clear').click();
  await deepseekStatus.getByText(/Not configured/).waitFor();
  assert.ok(calls.some((c) => c.method === 'DELETE' && c.path === '/acp/usage/credentials/deepseek'));

  // 9. The poll interval is a preference too.
  await page.getByTestId('acp-usage-poll').selectOption('900');
  await page.waitForResponse((r) => r.url().endsWith('/acp/usage/preferences') && r.request().method() === 'PUT');
  assert.deepEqual(calls.filter((c) => c.body && c.body.poll_interval_secs).pop().body, { poll_interval_secs: 900 });

  assert.deepEqual(errors, [], 'no page errors');
  console.log('acp-account-usage: ok');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

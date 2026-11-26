// Plugin manager test against a mocked gateway: the Plugins tab lists
// installed plugins, installs one from a host directory or a git commit,
// rolls back and uninstalls — and exposes no plugin development controls.
// Run with node tests/plugin-manager.mjs.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1441';
const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1441', '--strictPort'], { stdio: ['ignore', 'pipe', 'pipe'] });
let output = '', browser, failurePage; const errors = [];
server.stdout.on('data', chunk => output += chunk); server.stderr.on('data', chunk => output += chunk);
try {
  for (let n = 0; !output.includes(origin); n++) { if (server.exitCode !== null || n > 1200) throw new Error(output); await new Promise(r => setTimeout(r, 50)); }
  browser = await chromium.launch({ executablePath: process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined), args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 1000 } }); page.setDefaultTimeout(15000); page.setDefaultNavigationTimeout(60000); failurePage = page;
  const calls = [];
  page.on('pageerror', e => { errors.push(e.message); console.error('PAGE ERROR', e.stack); });

  let plugins = [{ name: 'demo-plugin', status: 'local_active', image: 'docker.io/library/alpine@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef', kinds: ['demo_plugin'], panels: [], source: { git: null, rev: null, path: '/state/plugins/snapshots/demo-plugin/abc', local_commit: 'abc', local_digest: 'sha256:abc' }, registered: true }];
  await page.route(`${origin}/api/session`, r => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async route => {
    const request = route.request(); const path = new URL(request.url()).pathname.replace('/api/v1', ''); const method = request.method();
    if (path === '/events') return;
    if (path === '/state') return route.fulfill({ json: { last_seq: 0, agents: [], contexts: {}, display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false } } });
    if (path.endsWith('/history')) return route.fulfill({ json: { messages: [] } });
    if (path === '/plugins' && method === 'GET') return route.fulfill({ json: { root: '/state/plugins/runtime', plugins } });
    const managed = path.match(/^\/plugins\/([^/]+)\/(install|uninstall|rollback)$/);
    if (managed) {
      calls.push({ method, path, body: method === 'POST' ? request.postDataJSON() : null });
      if (managed[2] === 'install') plugins = [...plugins.filter(p => p.name !== managed[1]), { ...plugins[0], name: managed[1], registered: true }];
      if (managed[2] === 'uninstall') plugins = plugins.filter(p => p.name !== managed[1]);
      return route.fulfill({ json: { name: managed[1], kinds: ['demo_plugin'], source: { git: null, rev: null, path: '/state/plugins/snapshots/x', local_commit: 'x', local_digest: 'sha256:x' } } });
    }
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], next: null, next_cursor: null, scheduler: {}, total: 0 } });
    if (path === '/model-config') return route.fulfill({ json: { models: [], providers: [] } });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/profiles') return route.fulfill({ json: ['researcher', 'developer', 'browser', 'curator'] });
    if (path === '/gateway/status') return route.fulfill({ json: { running: true } });
    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));
  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();
  const rail = page.locator('nav').first();

  // ── Management only ──────────────────────────────────────────────────
  await rail.getByRole('button', { name: 'Plugins', exact: true }).click();
  const manager = page.getByRole('region', { name: 'Plugin overview' });
  await manager.waitFor();
  const row = page.locator('[data-installed-plugin="demo-plugin"]');
  await row.waitFor();
  await row.getByText('demo_plugin').waitFor();
  assert.equal(await row.getByRole('button', { name: 'Roll back demo-plugin' }).count(), 1, 'rollback action');
  assert.equal(await page.locator('[data-dev-project]').count(), 0, 'no development projects are listed');
  for (const removed of ['New plugin', '新建插件', 'Validate', 'Activate', 'Test run', 'Open project']) {
    assert.equal(await page.getByRole('button', { name: removed }).count(), 0, `development control "${removed}" must be gone`);
  }
  assert.equal(await page.getByRole('tablist', { name: /terminal/i }).count(), 0, 'no project terminal panel');

  // Install from a host directory.
  await manager.getByRole('button', { name: 'Install plugin' }).click();
  const form = manager.locator('form');
  await form.locator('input[placeholder="my-plugin"]').fill('fresh-plugin');
  await form.locator('input[placeholder="/mnt/plugins/my-plugin"]').fill('/mnt/plugins/fresh-plugin');
  await form.getByRole('button', { name: 'Install', exact: true }).click();
  await page.locator('[data-installed-plugin="fresh-plugin"]').waitFor();
  assert.deepEqual(calls.at(-1), { method: 'POST', path: '/plugins/fresh-plugin/install', body: { directory: '/mnt/plugins/fresh-plugin' } });
  await manager.getByRole('status').filter({ hasText: 'Installed fresh-plugin.' }).waitFor();

  // Install from a pinned git commit.
  await manager.getByRole('button', { name: 'Install plugin' }).click();
  await form.locator('input[placeholder="my-plugin"]').fill('git-plugin');
  await form.locator('select').selectOption('git');
  await form.locator('input[placeholder="https://github.com/owner/plugin.git"]').fill('https://github.com/owner/plugin.git');
  await form.locator('input[placeholder="40-hex commit SHA"]').fill('a'.repeat(40));
  await form.getByRole('button', { name: 'Install', exact: true }).click();
  await page.locator('[data-installed-plugin="git-plugin"]').waitFor();
  assert.deepEqual(calls.at(-1), { method: 'POST', path: '/plugins/git-plugin/install', body: { git: { remote: 'https://github.com/owner/plugin.git', commit: 'a'.repeat(40) } } });

  // Roll back and uninstall.
  await page.locator('[data-installed-plugin="demo-plugin"]').getByRole('button', { name: 'Roll back demo-plugin' }).click();
  await page.getByRole('alert').waitFor({ timeout: 1 }).catch(() => {});
  await page.locator('[data-installed-plugin="demo-plugin"]').getByRole('button', { name: 'Uninstall demo-plugin' }).click();
  await page.locator('[data-installed-plugin="demo-plugin"]').waitFor({ state: 'detached' });
  assert.deepEqual(calls.slice(-2).map(c => `${c.method} ${c.path}`), ['POST /plugins/demo-plugin/rollback', 'POST /plugins/demo-plugin/uninstall']);

  // A gateway error is shown, never swallowed.
  await page.route('**/api/v1/plugins/git-plugin/uninstall', r => r.fulfill({ status: 400, json: { error: 'plugin has uncommitted development changes' } }));
  await page.locator('[data-installed-plugin="git-plugin"]').getByRole('button', { name: 'Uninstall git-plugin' }).click();
  await manager.getByRole('alert').filter({ hasText: 'uncommitted development changes' }).waitFor();

  assert.deepEqual(errors, [], 'no page errors');
  console.log('plugin-manager: ok');
} catch (error) {
  if (failurePage) { await failurePage.screenshot({ path: '/tmp/plugin-manager-fail.png' }); console.error('BODY', (await failurePage.locator('body').innerText()).slice(0, 1500)); }
  console.error('PAGE ERRORS', errors);
  throw error;
} finally {
  await browser?.close();
  server.kill();
}

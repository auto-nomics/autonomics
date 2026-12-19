// ACP workspace UI test: the sidebar's workspace tree, the workspace panel's
// file browser with its protected rows and light writes, and the new-session
// dialog bound to a workspace.
// Run with: node tests/acp-workspaces-tree.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

// A blank, valid PDF keeps this browser test independent of external assets.
function blankPdf() {
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>',
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const xref = pdf.length;
  pdf += 'xref\n0 4\n0000000000 65535 f \n';
  pdf += offsets.map((offset) => `${String(offset).padStart(10, '0')} 00000 n \n`).join('');
  return pdf + `trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF`;
}

const port = process.env.ACP_WORKSPACES_TEST_PORT ?? '1452';
const origin = `http://127.0.0.1:${port}`;
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', port, '--strictPort', '--bypass-lock'],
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
  page.on('pageerror', (e) => {
    errors.push(e.message);
    console.error('PAGE ERROR', e.stack);
  });
  await page.addInitScript(() => {
    localStorage.setItem('autonomics.lang', 'en');
    localStorage.setItem('autonomics.monaco.options', JSON.stringify({ minimap: { side: 'left' }, renderWhitespace: 'all' }));
  });

  const now = Date.now();
  const harness = {
    id: 'harness-1', name: 'Tree Harness', preset: null, command: 'mock-acp', args: [], env: {},
    env_remove: [], default_cwd: null, auth_method: null, permission_mode: 'ask',
    attach_mcp: false, mcp_access: 'read_only', enabled: true, created_at: now, updated_at: now,
  };
  const workspace = (overrides) => ({
    id: 'ws-x', name: 'QC report', slug: 'QC-report', kind: 'managed',
    root_path: '/data/workspaces/QC-report', parent_workspace_id: null, git_branch: null,
    base_branch: null, mounts: [], default_harness_id: null, permission_mode: 'auto_allow_workspace',
    mcp_access: 'read_only', standing_instructions: null, wiki_entry_id: null, tags: [],
    pinned: false, archived: false, created_by_agent: null, created_at: now, updated_at: now,
    ...overrides,
  });
  const workspaces = [
    { ...workspace({ id: 'ws-1', name: 'QC report' }), session_count: 1 },
    { ...workspace({ id: 'ws-2', name: 'Legacy repo', kind: 'local', root_path: '/home/me/repo' }), session_count: 0 },
  ];
  const summary = (id, title, extra) => ({
    id, harness_id: 'harness-1', harness_name: 'Tree Harness', title,
    cwd: '/data/workspaces/QC-report', additional_dirs: [], permission_mode: 'ask', attach_mcp: false,
    mcp_access: 'read_only', mcp_attached: false, status: 'stopped', live: false,
    pending_permissions_count: 0, queued_prompts: [], config_options: [], available_commands: [],
    plan: [], created_at: now, updated_at: now, ...extra,
  });
  const sessions = [
    summary('s1', 'Alpha run', { workspace_id: 'ws-1', read_only_dirs: ['/data/workspaces/QC-report/inputs'] }),
    summary('s9', 'Loose session', { cwd: '/tmp/loose' }),
  ];
  const file = (path, is_dir = false, writable = true, len = 0) => ({
    path, is_dir, len, modified_at: now, writable,
  });
  // What the gateway lists for the root of `ws-1`.
  let rootEntries = () => [
    file('AUTONOMICS_MANIFEST.json', false, false, 412),
    file('inputs', true, false),
    file('notes.txt', false, true, 12),
    file('analysis.py', false, true, 27),
    file('results.csv', false, true, 31),
    file('report.pdf', false, true, 400),
    file('outputs', true, true),
    file('work', true, true),
  ];
  let notes = "\uFEFFfirst\r\nsecond\r\n";
  const calls = [];
  const created = [];
  let imagePrompt;
  let historyReads = 0;

  await page.route(`${origin}/api/session`, (r) => r.fulfill({ json: {} }));
  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const url = new URL(req.url());
    const path = url.pathname.replace('/api/v1', '');
    const method = req.method();
    if (path === '/events') return;
    if (path === '/state') {
      return route.fulfill({ json: {
        last_seq: 0, agents: [], contexts: {},
        display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
        model_catalog: { providers: [], models: [], groups: [], active_model: null },
      } });
    }
    if (path === '/model-config') return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
    if (path === '/embedding-config') return route.fulfill({ json: { enabled: false, base_url: 'http://127.0.0.1:11434', model: 'qwen3-embedding:0.6b', batch_size: 32, timeout_secs: 30 } });
    if (path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/gateway/status') return route.fulfill({ json: { running: true } });
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 } });
    if (path === '/acp/presets') return route.fulfill({ json: [] });
    if (path === '/acp/registry') return route.fulfill({ json: [] });
    if (path === '/acp/harnesses') return route.fulfill({ json: [harness] });
    if (path === '/acp/usage') {
      return route.fulfill({ json: {
        providers: {}, credentials: {}, refreshing: false,
        preferences: { enabled_providers: {}, pinned_providers: [], percentage_display: 'used', status_bar_mode: 'off', status_bar_windows: {}, poll_interval_secs: 60 },
      } });
    }
    if (path === '/acp/sessions' && method === 'GET') return route.fulfill({ json: sessions });
    if (path === '/acp/sessions/s1/prompt' && method === 'POST') {
      imagePrompt = req.postDataJSON();
      return route.fulfill({ status: 202, json: { turn_id: 'image-turn', queued: false } });
    }
    if (path === '/acp/sessions/s1/events/2/images/0' && imagePrompt) {
      historyReads++;
      return route.fulfill({ contentType: 'image/png', body: Buffer.from(imagePrompt.attachments[0].data, 'base64') });
    }
    if (path === '/acp/sessions/s1' && method === 'GET') {
      return route.fulfill({ json: {
        ...sessions[0], agent_info: { name: 'mock-acp', version: '1.0' },
        capabilities: { load_session: false, resume_session: false, close_session: true, fork_session: false, additional_directories: false, prompt_image: false, prompt_embedded_context: false, mcp_http: false, mcp_sse: false },
        modes: null, models: null, usage: null, pending_permissions: [], stderr: [], events: [
          { seq: 1, session_id: 's1', turn_id: 't1', kind: 'assistant_message', created_at: now, payload: {
            text: '[Workspace notes](/data/workspaces/QC-report/notes.txt:2:3) · [File URL](file:///data/workspaces/QC-report/notes.txt#L2) · [Relative file](notes.txt:2) · [Outside](file:///data/workspaces/QC-report-other/notes.txt) · [Web reference](https://example.test/reference)',
          } },
          ...(imagePrompt ? [{
            seq: 2, session_id: 's1', turn_id: 'image-turn', kind: 'user_prompt', created_at: now,
            payload: { text: imagePrompt.text, attachments: ['plot.png'], images: [0] },
          }] : []),
        ],
      } });
    }
    if (path === '/acp/sessions' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      return route.fulfill({ status: 201, json: {
        ...summary('s-new', 'Fresh run', { workspace_id: body.workspace_id ?? null, cwd: '/data/workspaces/QC-report' }),
        events: [], agent_info: { name: 'mock-acp', version: '1.0' },
        capabilities: { load_session: false, resume_session: false, close_session: true, fork_session: false, additional_directories: false, prompt_image: false, prompt_embedded_context: false, mcp_http: false, mcp_sse: false },
        modes: null, models: null, usage: null,
        pending_permissions: [], stderr: [],
      } });
    }
    if (path === '/acp/host-directories' && method === 'GET') {
      const dir = url.searchParams.get('path') || '/home/me';
      calls.push({ method, path, dir });
      const hidden = url.searchParams.get('hidden') === 'true';
      const folders = {
        '/home/me': [['projects', true], ['data', true], ['.config', true], ['locked', false]],
        '/home/me/projects': [['analysis', true], ['papers', true]],
        '/home/me/projects/analysis': [],
      };
      return route.fulfill({ json: {
        path: dir, parent: dir === '/home/me' ? '/home' : dir.split('/').slice(0, -1).join('/'), home: '/home/me', truncated: false,
        entries: (folders[dir] ?? []).filter(([name]) => hidden || !name.startsWith('.')).map(([name, readable]) => ({ path: `${dir}/${name}`, name, readable })),
      } });
    }
    if (path === '/acp/workspaces' && method === 'GET') {
      const withArchived = url.searchParams.get('include_archived') === 'true';
      return route.fulfill({ json: [...workspaces, ...(withArchived ? [] : []), ...created].filter((item) => withArchived || !item.archived) });
    }
    if (path === '/acp/workspaces' && method === 'POST') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      const item = { ...workspace({ id: 'ws-new', name: body.name, slug: 'New-study' }), session_count: 0 };
      created.push(item);
      return route.fulfill({ status: 201, json: item });
    }
    if (path === '/acp/workspaces/ws-1/file') {
      const filename = url.searchParams.get('path');
      if (method === 'GET' && filename === 'AUTONOMICS_MANIFEST.json') {
        return route.fulfill({ contentType: 'application/json', body: '{"protected":true}' });
      }
      if (method === 'GET' && filename === 'analysis.py') {
        return route.fulfill({ contentType: 'text/plain', body: 'def run():\n    return 42\n' });
      }
      if (method === 'GET' && filename === 'notes.txt') {
        return route.fulfill({ contentType: 'text/plain', body: notes });
      }
      if (method === 'GET' && filename === 'results.csv') {
        return route.fulfill({ contentType: 'text/csv', body: 'Sample,Count\nSpecimen A,27\n' });
      }
      if (method === 'GET' && filename === 'outputs/plot.png') {
        // Generate the raster fixture in Chromium so its format matches the workspace path.
        const png = await page.evaluate(() => {
          const canvas = document.createElement('canvas');
          canvas.width = 320;
          canvas.height = 200;
          return canvas.toDataURL().split(',')[1];
        });
        return route.fulfill({ contentType: 'image/png', body: Buffer.from(png, 'base64') });
      }
      if (method === 'GET' && filename === 'report.pdf') {
        return route.fulfill({ contentType: 'application/pdf', body: blankPdf() });
      }
      if (method === 'PUT' && filename === 'notes.txt') {
        const { original, text } = JSON.parse(req.postData());
        if (original !== notes) return route.fulfill({ status: 412, json: { error: 'file changed' } });
        notes = text;
        return route.fulfill({ status: 204 });
      }
    }
    if (path === '/acp/workspaces/ws-1/files' && method === 'GET') {
      if (url.searchParams.get('search') === 'cohort') {
        return route.fulfill({ json: [
          file('analysis/cohort report.csv', false, true, 32),
          file('data/cohort.csv', false, true, 64),
        ] });
      }
      const dir = url.searchParams.get('path') ?? '';
      calls.push({ method, path, dir });
      if (dir === 'outputs') return route.fulfill({ json: [file('outputs/plot.png', false, true, 2048)] });
      return route.fulfill({ json: rootEntries() });
    }
    if (path === '/acp/workspaces/ws-1/dirs' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      return route.fulfill({ status: 204 });
    }
    if (path === '/acp/workspaces/ws-1/files' && method === 'DELETE') {
      calls.push({ method, path, pathParam: url.searchParams.get('path'), recursive: url.searchParams.get('recursive') });
      const previous = rootEntries;
      rootEntries = () => previous().filter((entry) => entry.path !== url.searchParams.get('path'));
      return route.fulfill({ status: 204 });
    }
    if (path === '/acp/workspaces/ws-1/files/rename' && method === 'POST') {
      calls.push({ method, path, body: req.postDataJSON() });
      const previous = rootEntries;
      rootEntries = () => previous().map((entry) => (entry.path === 'work' ? { ...entry, path: 'scratch' } : entry));
      return route.fulfill({ status: 204 });
    }
    if (path === '/acp/workspaces/ws-1/outputs' && method === 'GET') {
      return route.fulfill({ json: { workspace_id: 'ws-1', truncated: false, entries: [
        { rel_path: 'outputs/plot.png', host_path: '/data/workspaces/QC-report/outputs/plot.png', size: 2048, sha256: null, modified_at: now },
      ] } });
    }
    if (path === '/acp/workspaces/ws-1/git' && method === 'GET') return route.fulfill({ json: null });
    if (path === '/acp/workspaces/ws-2/files' && method === 'GET') {
      const dir = url.searchParams.get('path') ?? '';
      if (dir === 'src') {
        return route.fulfill({ json: Array.from({ length: 1000 }, (_, i) => file(`src/file${i + 1}.txt`)) });
      }
      return route.fulfill({ json: [file('README.md', false, true, 40), file('.git', true, false), file('src', true)] });
    }
    if (path === '/acp/workspaces/ws-2/git' && method === 'GET') return route.fulfill({ json: null });
    if (/^\/acp\/workspaces\/[^/]+\/(outputs|git)$/.test(path)) return route.fulfill({ json: null });
    if (/^\/acp\/workspaces\/[^/]+\/files$/.test(path) && method === 'GET') return route.fulfill({ json: [] });
    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + method + ' ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  const rail = page.locator('nav').first();
  await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  // Opening a workspace shows its panel in the settings tab; the tree is in the list tab.
  // Sessions and workspaces are separate tabs; `backToWorkspaces` returns to the tree.
  const workspacesTab = page.locator('[data-acp-sidebar-tab="workspaces"]:visible');
  const backToList = async () => {
    if (!(await workspacesTab.isVisible())) await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
    await workspacesTab.click();
  };

  // 1. Sessions hang under their workspace; one in no workspace stays in the flat list.
  const tree = page.locator('[data-testid="acp-workspace-tree"]:visible');
  assert.equal(await tree.locator('[data-acp-workspace-row]').count(), 2, 'both workspaces are listed');
  // Sessions have a tab of their own, after the workspaces.
  assert.equal(await workspacesTab.getAttribute('aria-selected'), 'true', 'workspaces are the first tab');
  await page.locator('[data-acp-sidebar-tab="list"]').click();
  await page.locator('[data-acp-session-row="s9"]').waitFor();
  assert.equal(await page.locator('[data-acp-sidebar-workspaces]').isVisible(), false, 'the tree is not mixed into the sessions list');
  await backToList();
  await page.locator('[data-acp-workspace-row="ws-1"]').waitFor({ state: 'visible' });
  await tree.locator('[data-acp-workspace-row="ws-1"] [data-acp-session-row="s1"]').waitFor();
  assert.equal(await page.locator('[data-acp-session-row=\"s9\"]').isVisible(), false, 'sessions in no workspace are not in the workspaces tab');
  assert.equal(await tree.locator('[data-acp-session-row=\"s1\"]').isVisible(), true, 'a workspace\'s session hangs under it');

  // 1b. Hovering an add-workspace icon highlights it and explains the action.
  const addButton = page.getByTestId('acp-new-managed-workspace');
  const idleBackground = await addButton.evaluate((el) => getComputedStyle(el).backgroundColor);
  await addButton.hover();
  await page.getByTestId('acp-new-managed-workspace-hint').waitFor();
  await page.getByTestId('acp-new-managed-workspace-hint').getByText('New research workspace', { exact: true }).waitFor();
  const hoveredBackground = await addButton.evaluate((el) => getComputedStyle(el).backgroundColor);
  assert.notEqual(hoveredBackground, idleBackground, 'the icon lights up on hover');
  await page.mouse.move(700, 500);
  await page.getByTestId('acp-new-workspace-hint').waitFor({ state: 'detached' }).catch(() => {});
  await workspacesTab.click();

  // Workspace file mentions search recursively and insert a relative path.
  await tree.locator('[data-acp-session-row="s1"]').click();
  const session = page.locator('[data-acp-session="s1"]');
  const composer = session.locator('[data-composer-input]');
  await composer.fill('Please inspect @cohort');
  const fileMenu = session.getByTestId('composer-file-menu');
  await fileMenu.getByRole('option', { name: 'analysis/cohort report.csv' }).waitFor();
  await composer.press('ArrowDown');
  await composer.press('Tab');
  assert.equal(await composer.getAttribute('data-composer-value'), 'Please inspect `data/cohort.csv` ');
  await fileMenu.waitFor({ state: 'hidden' });
  const sessionTab = page.getByRole('tab', { name: 'Alpha run', exact: true });
  const linkedFileTab = page.getByRole('tab', { name: 'notes.txt', exact: true });
  const fileCard = page.getByRole('dialog', { name: 'File link' });
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin });
  for (const name of ['Workspace notes', 'File URL', 'Relative file']) {
    await session.getByRole('link', { name, exact: true }).click();
    await fileCard.waitFor();
    assert.equal(await sessionTab.getAttribute('aria-selected'), 'true', 'clicking the link only opens the card');
    const address = '/data/workspaces/QC-report/notes.txt' + (name === 'Workspace notes' ? ':2:3' : ':2');
    await fileCard.getByText(address, { exact: true }).waitFor();
    await fileCard.getByRole('button', { name: 'Copy path' }).click();
    await page.waitForFunction(async (expected) => await navigator.clipboard.readText() === expected, address);
    await fileCard.getByRole('button', { name: 'Open file', exact: true }).click();
    await linkedFileTab.waitFor();
    const linkedEditor = page.getByTestId('monaco-text-editor').filter({ visible: true });
    await linkedEditor.locator('.line-numbers.active-line-number').getByText('2', { exact: true }).waitFor();
    assert.equal(await linkedFileTab.count(), 1, 'links reuse the same editor tab');
    await sessionTab.click();
  }
  const fileUrl = session.getByRole('link', { name: 'File URL', exact: true });
  await fileUrl.click({ button: 'right' });
  const fileLinkMenu = page.getByRole('menu').filter({ hasText: 'Open with default app' });
  await fileLinkMenu.waitFor();
  assert.equal(await fileLinkMenu.getByRole('menuitem', { name: 'Open with default app' }).isDisabled(), true);
  assert.equal(await fileLinkMenu.getByRole('menuitem', { name: 'Open containing folder' }).isDisabled(), true);
  await page.keyboard.press('Escape');
  await fileLinkMenu.waitFor({ state: 'hidden' });

  // Leave the page on its HTTP test gateway and intercept desktop file actions only.
  await page.evaluate(() => {
    window.__acpFileActions = [];
    window.autonomicsDesktop = {
      openAcpWorkspaceFile: async (workspaceId, path, action) => {
        window.__acpFileActions.push({ workspaceId, path, action });
      },
    };
  });
  for (const name of ['Open with default app', 'Open containing folder']) {
    await fileUrl.click();
    await fileCard.getByRole('button', { name }).click();
    await fileCard.waitFor({ state: 'hidden' });
  }
  await page.waitForFunction(() => window.__acpFileActions.length === 2);
  assert.deepEqual(await page.evaluate(() => {
    delete window.autonomicsDesktop;
    return window.__acpFileActions;
  }), [
    { workspaceId: 'ws-1', path: 'notes.txt', action: 'default_app' },
    { workspaceId: 'ws-1', path: 'notes.txt', action: 'containing_folder' },
  ]);
  await session.getByRole('link', { name: 'Outside', exact: true }).click();
  await fileCard.getByText('This file link does not point to a file in the session workspace.').waitFor();
  assert.equal(await fileCard.getByRole('button', { name: 'Open file', exact: true }).count(), 0);
  await page.keyboard.press('Escape');
  await fileCard.waitFor({ state: 'hidden' });
  const webLink = session.getByRole('link', { name: 'Web reference', exact: true });
  await webLink.press('Enter');
  const webCard = page.getByRole('dialog', { name: 'Link', exact: true });
  await webCard.getByText('https://example.test/reference', { exact: true }).waitFor();
  await webCard.getByRole('button', { name: 'Copy link' }).click();
  await page.waitForFunction(async () => await navigator.clipboard.readText() === 'https://example.test/reference');
  await page.context().route('https://example.test/reference', route => route.fulfill({ body: 'Reference' }));
  const [reference] = await Promise.all([
    page.context().waitForEvent('page'),
    webCard.getByRole('link', { name: 'Open in browser' }).click(),
  ]);
  await reference.waitForURL('https://example.test/reference');
  await reference.close();
  const sessionHeader = session.locator(':scope > .tab-header');
  const sessionHeaderBox = await sessionHeader.boundingBox();
  await linkedFileTab.click();
  const fileHeader = page.getByTestId('acp-workspace-file').filter({ visible: true }).locator('header');
  await fileHeader.waitFor();
  const fileHeaderBox = await fileHeader.boundingBox();
  const headerHeight = await fileHeader.evaluate(element =>
    parseFloat(getComputedStyle(element).getPropertyValue('--tab-header-height')),
  );
  assert.equal(sessionHeaderBox.height, headerHeight);
  assert.equal(fileHeaderBox.height, headerHeight);
  assert.equal(sessionHeaderBox.y + sessionHeaderBox.height, fileHeaderBox.y + fileHeaderBox.height);
  const selectionEditor = page.getByTestId('monaco-text-editor').filter({ visible: true });
  await selectionEditor.locator('.view-line').first().click();
  await page.keyboard.press('Control+a');
  const contextPanel = page.getByTestId('context-tray-popover');
  const openTray = () => page.getByRole('button', { name: /^Context(?: \(\d+\))?$/ }).click();
  await openTray();
  await contextPanel.waitFor();
  assert.equal(await page.locator('[data-bottom-panel]').isVisible(), false);
  const selection = contextPanel.getByRole('checkbox', { name: 'notes.txt' });
  await selection.check();
  await contextPanel.getByRole('button', { name: 'Preview', exact: true }).click();
  assert.equal(await page.getByRole('dialog').locator('pre').textContent(), 'first\nsecond');
  await page.getByRole("dialog", { name: "notes.txt" }).getByRole("button", { name: "Close", exact: true }).click();
  assert.equal(await contextPanel.getByRole('combobox').count(), 0);
  await contextPanel.locator('[data-context-card]:has(input:checked)').first().dragTo(sessionTab);
  await session.getByRole('button', { name: 'notes.txt', exact: true }).waitFor();
  await linkedFileTab.click();
  await selectionEditor.locator('.view-line').first().click();
  await openTray();
  await contextPanel.waitFor();
  assert.equal(await selection.count(), 0);
  await contextPanel.getByRole('button', { name: 'Close', exact: true }).click();
  await sessionTab.click();
  await session.getByRole('button', { name: 'notes.txt', exact: true }).waitFor();
  await linkedFileTab.click();
  await linkedFileTab.getByRole('button', { name: /Close/ }).click();
  await page.getByRole('tab', { name: 'Alpha run', exact: true }).getByRole('button', { name: /Close/ }).click();
  await backToList();

  // 2. A workspace with no session still opens for inspection.
  await tree.locator('[data-acp-workspace-open="ws-2"]').click();
  const repoPanel = page.locator('[data-testid="acp-workspace-panel"][data-workspace-kind="local"]');
  await repoPanel.waitFor();
  const repoTree = repoPanel.getByTestId('file-manager');
  // `.git` is listed but protected: right-clicking offers no context menu write controls.
  const gitRow = repoTree.locator('[data-file-row=".git"]');
  await gitRow.waitFor();
  await gitRow.click({ button: 'right' });
  await page.waitForTimeout(150);
  assert.equal(await page.getByTestId('file-manager-context-menu').getByText('Delete', { exact: true }).count(), 0);
  // Writable files offer Delete and Rename in the context menu.
  const readme = repoTree.locator('[data-file-row="README.md"]');
  await readme.click({ button: 'right' });
  await page.getByTestId('file-manager-context-menu').getByText('Delete', { exact: true }).waitFor();
  await page.keyboard.press('Escape');

  // Navigate an expanded directory by keyboard, including rows outside the render window.
  const explorer = repoTree.getByRole('tree');
  const srcRow = explorer.locator('[data-file-row="src"]');
  await srcRow.click();
  await explorer.press('ArrowRight');
  const firstSourceFile = explorer.locator('[data-file-row="src/file1.txt"]');
  await firstSourceFile.waitFor();
  assert.equal(await srcRow.getAttribute('aria-expanded'), 'true');
  assert.equal(await firstSourceFile.getAttribute('aria-level'), '2');
  assert.equal(await firstSourceFile.getAttribute('aria-setsize'), '1000');
  assert.ok(await explorer.getByRole('treeitem').count() < 100, 'the directory is virtualized');
  await explorer.press('ArrowRight');
  assert.equal(await firstSourceFile.getAttribute('aria-selected'), 'true');
  await explorer.press('ArrowLeft');
  assert.equal(await srcRow.getAttribute('aria-selected'), 'true');
  await explorer.press('End');
  await readme.waitFor();
  assert.equal(await explorer.getAttribute('aria-activedescendant'), await readme.getAttribute('id'));
  assert.ok(await repoTree.getByTestId('file-manager-scroll').evaluate((el) => el.scrollTop) > 0);
  await explorer.press('Home');
  await gitRow.waitFor();
  assert.equal(await gitRow.getAttribute('aria-selected'), 'true');
  await explorer.press('ArrowDown');
  await explorer.press('ArrowLeft');
  assert.equal(await srcRow.getAttribute('aria-expanded'), 'false');
  await firstSourceFile.waitFor({ state: 'detached' });

  // 3. The managed workspace: outputs are highlighted, the manifest and inputs are locked.
  await page.locator('[data-acp-sidebar-tab="overview"]').waitFor();
  await backToList();
  await tree.locator('[data-acp-workspace-open="ws-1"]').click();
  const panel = page.locator('[data-testid="acp-workspace-panel"][data-workspace-kind="managed"]');
  await panel.waitFor();
  const files = panel.locator('[data-testid="acp-workspace-files"]');
  const filesTree = files.getByTestId('file-manager');
  await panel.locator('[data-testid="acp-workspace-output"]').first().waitFor();
  await filesTree.locator('[data-file-row="AUTONOMICS_MANIFEST.json"]').waitFor();
  await filesTree.locator('[data-file-row="inputs"]').waitFor();
  await filesTree.locator('[data-file-row="notes.txt"]').waitFor();
  // Protected manifest file only offers Download (no Delete/Rename).
  await filesTree.locator('[data-file-row="AUTONOMICS_MANIFEST.json"]').click({ button: 'right' });
  await page.getByTestId('file-manager-context-menu').getByText('Download', { exact: true }).waitFor();
  assert.equal(await page.getByTestId('file-manager-context-menu').getByText('Delete', { exact: true }).count(), 0);
  await page.keyboard.press('Escape');

  // Clicking an output navigates the tree into `outputs/` and selects `outputs/plot.png`.
  await panel.locator('[data-testid="acp-workspace-output"]').click();
  await filesTree.locator('[data-file-row="outputs/plot.png"]').waitFor();
  // The breadcrumb leads back to the root of the workspace.
  await files.getByTestId('file-manager-breadcrumb').getByText('Workspace', { exact: true }).click();
  await filesTree.locator('[data-file-row="notes.txt"]').waitFor();
  await filesTree.getByTestId('file-manager-breadcrumb').waitFor({ state: 'hidden' });

  await panel.locator('[data-testid="acp-workspace-output"]').click();
  const workspaceEditor = page.locator('[data-editor-tabs-scroll]').getByRole('tab', { selected: true });
  const returnTab = await workspaceEditor.getAttribute('aria-label');
  await filesTree.locator('[data-file-row="outputs/plot.png"]').click();
  const markup = page.getByTestId('acp-workspace-image');
  const canvas = markup.getByTestId('image-markup-canvas');
  await canvas.waitFor();
  const toolbar = markup.getByRole('group', { name: 'Image markup' });
  const handle = markup.getByRole('button', { name: 'Move markup toolbar' });
  const initialToolbar = await toolbar.boundingBox();
  const grip = await handle.boundingBox();
  const viewport = await markup.getByLabel('Image viewport', { exact: true }).boundingBox();
  await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2);
  await page.mouse.down();
  await page.mouse.move(viewport.x + 2, viewport.y + 2, { steps: 8 });
  await page.mouse.up();
  const movedToolbar = await toolbar.boundingBox();
  assert.ok(movedToolbar.y < initialToolbar.y - 20, 'the handle moves the floating toolbar');
  assert.ok(movedToolbar.x >= viewport.x && movedToolbar.y >= viewport.y, 'dragging is bounded by the preview');
  const imageHeader = markup.locator('header');
  await imageHeader.getByRole('heading', { name: 'outputs/plot.png', exact: true }).waitFor();
  await imageHeader.getByText(/^[0-9]+ × [0-9]+$/).waitFor();
  await imageHeader.getByRole('button', { name: 'Zoom in', exact: true }).click();
  assert.equal(await markup.locator('output').textContent(), '125%');
  await canvas.hover();
  await page.keyboard.down('Control');
  await page.mouse.wheel(0, -100);
  await markup.locator('output').filter({ hasText: /^156%$/ }).waitFor();
  await page.mouse.wheel(0, 100);
  await markup.locator('output').filter({ hasText: /^125%$/ }).waitFor();
  await page.keyboard.up('Control');
  await markup.getByRole('button', { name: 'Annotate', exact: true }).click();
  await canvas.click({ position: { x: 100, y: 85 } });
  await markup.getByRole('textbox', { name: 'Write a note' }).fill('Review this peak');
  await markup.getByRole('button', { name: 'Apply', exact: true }).click();
  await markup.getByRole('button', { name: 'Undo', exact: true }).click();
  assert.equal(await markup.getByText('1. Review this peak').count(), 0);
  await markup.getByRole('button', { name: 'Redo', exact: true }).click();
  await canvas.click({ position: { x: 100, y: 85 } });
  const notePopup = markup.locator('[data-slot="popover-content"]');
  assert.equal(await notePopup.getByRole('textbox', { name: 'Write a note' }).inputValue(), 'Review this peak');
  await notePopup.getByRole('button', { name: 'Cancel' }).click();
  await markup.getByRole('button', { name: 'Draw', exact: true }).click();
  await markup.getByRole('button', { name: 'Rectangle', exact: true }).click();
  const bounds = await canvas.boundingBox();
  await page.mouse.move(bounds.x + 120, bounds.y + 100);
  await page.mouse.down();
  await page.mouse.move(bounds.x + 220, bounds.y + 160, { steps: 4 });
  await page.mouse.up();
  await toolbar.getByRole('button', { name: 'Grab', exact: true }).click();
  await canvas.click({ position: { x: 170, y: 100 } });
  await markup.getByRole('dialog', { name: 'Rectangle' }).getByRole('button', { name: 'Delete markup' }).click();
  await toolbar.getByRole('button', { name: 'Undo', exact: true }).click();
  assert.equal(await toolbar.getByRole('combobox').count(), 0);
  await toolbar.getByRole('button', { name: 'Add to context tray' }).click();
  await page.locator('[data-sonner-toast]').getByText('Added to context tray', { exact: true }).waitFor();
  await openTray();
  const imageRow = contextPanel.getByRole('checkbox', { name: 'plot.png' }).locator('../..');
  await imageRow.getByRole('button', { name: 'Preview', exact: true }).click();
  const imagePreview = page.getByRole('dialog', { name: 'plot.png' });
  assert.match(await imagePreview.getByRole('img').getAttribute('src'), /^data:image\/png;base64,/);
  await imagePreview.getByText('1. Review this peak').waitFor();
  await page.keyboard.press('Escape');
  // The preview keeps the tray outside the accessibility tree until its modal closes.
  await imagePreview.waitFor({ state: 'hidden' });
  if (await contextPanel.isVisible()) {
    await contextPanel.getByRole('button', { name: 'Close', exact: true }).click();
  }
  await contextPanel.waitFor({ state: 'hidden' });
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin });
  await toolbar.getByRole('button', { name: 'Copy markup', exact: true }).click();
  await page.locator('[data-sonner-toast]').getByText('Annotated image copied.', { exact: true }).waitFor();
  const hasMarkup = await page.evaluate(async () => {
    const [item] = await navigator.clipboard.read();
    const picture = await createImageBitmap(await item.getType('image/png'));
    const canvas = document.createElement('canvas');
    canvas.width = picture.width;
    canvas.height = picture.height;
    const ctx = canvas.getContext('2d');
    ctx.drawImage(picture, 0, 0);
    return ctx.getImageData(96, 80, 1, 1).data[3] > 0;
  });
  assert.ok(hasMarkup, 'the copied PNG includes the annotation overlay');
  await page.locator('[data-editor-tabs-scroll]').getByRole('tab', { name: returnTab, exact: true }).click();
  const rootCrumb = files.getByTestId('file-manager-breadcrumb').getByText('Workspace', { exact: true });
  if (await rootCrumb.isVisible()) await rootCrumb.click();
  await filesTree.locator('[data-file-row="notes.txt"]').waitFor();

  const document = page.getByTestId('acp-workspace-file');
  const workbenchTabs = page.locator('[data-editor-tabs-scroll]');
  const workspaceTabName = await workbenchTabs.getByRole('tab', { selected: true }).getAttribute('aria-label');
  const workspaceTab = workbenchTabs.getByRole('tab', { name: workspaceTabName, exact: true });
  const notesTab = page.getByRole('tab', { name: 'notes.txt', exact: true });
  const csvTab = page.getByRole('tab', { name: 'results.csv', exact: true });
  await filesTree.locator('[data-file-row="notes.txt"]').click();
  await notesTab.waitFor();
  assert.equal(await notesTab.getAttribute('aria-selected'), 'true');
  assert.equal(await page.getByTestId('acp-workspace-preview').count(), 0);
  const notesView = document.filter({ visible: true });
  const editor = notesView.getByTestId('monaco-text-editor');
  const replaceText = async (text) => {
    await editor.locator('.view-line').first().click();
    await page.keyboard.press('Control+a');
    await page.keyboard.insertText(text);
  };
  await replaceText('first\nupdated\n');
  await notesView.getByText('Unsaved changes', { exact: true }).waitFor();
  await page.keyboard.press('Control+s');
  await notesView.getByText('Unsaved changes', { exact: true }).waitFor({ state: 'hidden' });
  assert.equal(notes, '\uFEFFfirst\r\nupdated\r\n');
  notes = 'Changed by the agent';
  await replaceText('my unsaved draft');
  assert.equal(await notesView.getByRole('button', { name: 'Editor settings', exact: true }).count(), 0);
  for (const name of ['Save', 'Add to context tray', 'Download']) {
    const button = notesView.getByRole('button', { name, exact: true });
    await button.locator('svg').waitFor();
    assert.equal(await button.textContent(), '');
  }
  const openEditorSettings = async () => {
    await page.locator('nav').first().getByRole('button', { name: 'Settings', exact: true }).click();
    await monacoTab.click();
  };
  const systemSettings = page.locator('[data-settings-shell]');
  const monacoTab = systemSettings.getByRole('tab', { name: 'Monaco Editor', exact: true });
  const settings = systemSettings.locator('[data-setting-id="monaco-editor"]');
  await openEditorSettings();
  await settings.waitFor();
  assert.equal(await monacoTab.getAttribute('aria-selected'), 'true');
  assert.equal(await page.getByRole('dialog', { name: 'Editor settings' }).count(), 0);
  const apply = settings.getByRole('button', { name: 'Apply', exact: true });
  await settings.getByRole('spinbutton', { name: 'Font size' }).fill('19');
  await settings.getByRole('spinbutton', { name: 'Tab width' }).fill('2');
  await settings.getByRole('combobox', { name: 'Line numbers' }).click();
  await page.getByRole('option', { name: 'Off', exact: true }).click();
  await settings.getByRole('checkbox', { name: 'Minimap' }).check();
  await settings.getByRole('combobox', { name: 'Theme' }).click();
  await page.getByRole('option', { name: 'vs-dark', exact: true }).click();
  await apply.click();
  await settings.getByRole('status').getByText('Settings applied').waitFor();
  await notesTab.click();
  await editor.locator('.view-line').getByText('my unsaved draft', { exact: true }).waitFor();
  assert.equal(await editor.locator('.view-lines').evaluate((node) => getComputedStyle(node).fontSize), '19px');
  assert.equal(await editor.locator('.line-numbers').count(), 0);
  await editor.locator('.minimap').waitFor();
  const storedOptions = await page.evaluate(() => JSON.parse(localStorage.getItem('autonomics.monaco.options')));
  assert.equal(storedOptions.tabSize, 2);
  assert.equal(storedOptions.detectIndentation, false);
  assert.deepEqual(storedOptions.minimap, { side: 'left', enabled: true });
  assert.equal(storedOptions.renderWhitespace, 'all');

  await openEditorSettings();
  const fontSize = systemSettings.getByRole('spinbutton', { name: 'Font size' });
  assert.equal(await fontSize.inputValue(), '19');
  await fontSize.fill('20');
  await systemSettings.getByRole('button', { name: 'Apply', exact: true }).click();
  await systemSettings.getByRole('status').getByText('Settings applied').waitFor();
  await systemSettings.getByRole('tab', { name: 'Appearance', exact: true }).click();
  await notesTab.click();
  await editor.locator('.view-line').getByText('my unsaved draft', { exact: true }).waitFor();
  assert.equal(await editor.locator('.view-lines').evaluate((node) => getComputedStyle(node).fontSize), '20px');

  await notesView.getByRole('button', { name: 'Save', exact: true }).click();
  await notesView.getByRole('alert').getByText(/changed on disk/).waitFor();
  await editor.locator('.view-line').getByText('my unsaved draft', { exact: true }).waitFor();
  assert.equal(notes, 'Changed by the agent');

  await workspaceTab.click();
  await filesTree.locator('[data-file-row="results.csv"]').click();
  await csvTab.waitFor();
  await notesView.getByText('Specimen A', { exact: true }).waitFor();
  await workspaceTab.click();
  await filesTree.locator('[data-file-row="notes.txt"]').click();
  assert.equal(await notesTab.count(), 1, 'reopening a file activates its existing tab');
  await editor.locator('.view-line').getByText('my unsaved draft', { exact: true }).waitFor();
  page.once('dialog', (dialog) => dialog.dismiss());
  await notesTab.getByRole('button', { name: /Close/ }).click();
  await editor.locator('.view-line').getByText('my unsaved draft', { exact: true }).waitFor();
  page.once('dialog', (dialog) => dialog.accept());
  await notesTab.getByRole('button', { name: /Close/ }).click();
  await notesTab.waitFor({ state: 'detached' });
  await csvTab.getByRole('button', { name: /Close/ }).click();
  await workspaceTab.click();

  await filesTree.locator('[data-file-row="analysis.py"]').click();
  const python = notesView.locator('[data-testid="monaco-text-editor"][data-mode-id="python"]');
  await python.locator('.view-line span[class^="mtk"]').getByText('def', { exact: true }).waitFor();
  assert.notEqual(
    await python.locator('.view-line').getByText('def', { exact: true }).getAttribute('class'),
    await python.locator('.view-line').getByText('run', { exact: true }).getAttribute('class'),
    'the Python keyword and identifier have different syntax colors',
  );
  assert.equal(await python.locator('.view-lines').evaluate((node) => getComputedStyle(node).fontSize), '20px');
  await openEditorSettings();
  await settings.getByRole('button', { name: 'Reset to defaults', exact: true }).click();
  await apply.click();
  assert.equal(await monacoTab.getAttribute('aria-selected'), 'true');
  await settings.getByRole('status').getByText('Settings applied').waitFor();
  await page.getByRole('tab', { name: 'analysis.py', exact: true }).click();
  await python.locator('.line-numbers').first().waitFor();
  assert.notEqual(await python.locator('.view-lines').evaluate((node) => getComputedStyle(node).fontSize), '20px');
  await page.getByRole('tab', { name: 'analysis.py', exact: true }).getByRole('button', { name: /Close/ }).click();
  await workspaceTab.click();

  const manifestName = 'AUTONOMICS_MANIFEST.json';
  await filesTree.locator(`[data-file-row="${manifestName}"]`).click();
  const readOnlyEditor = notesView.getByTestId('monaco-text-editor');
  await readOnlyEditor.locator('.view-line').first().click();
  await page.keyboard.insertText('changed');
  assert.equal(await readOnlyEditor.locator('.view-lines').textContent(), '{"protected":true}');
  assert.equal(await notesView.getByRole('button', { name: 'Save', exact: true }).count(), 0);
  await page.getByRole('tab', { name: manifestName, exact: true }).getByRole('button', { name: /Close/ }).click();
  await workspaceTab.click();

  // 4. A new folder is created through the gateway.
  await files.getByRole('button', { name: 'New folder', exact: true }).click();
  const dirDialog = page.locator('[role="dialog"]');
  await dirDialog.waitFor();
  await dirDialog.getByRole('textbox').fill('run-1');
  await dirDialog.getByRole('button', { name: 'OK', exact: true }).click();
  for (let n = 0; n < 100 && !calls.some((call) => call.path === '/acp/workspaces/ws-1/dirs'); n++) await page.waitForTimeout(50);
  const mkdir = calls.find((call) => call.path === '/acp/workspaces/ws-1/dirs');
  // The folder is created inside the directory being shown: the root here.
  assert.deepEqual(mkdir?.body, { path: 'run-1' });

  // 5. Delete via the context menu asks first, then goes through the gateway.
  await filesTree.locator('[data-file-row="notes.txt"]').click({ button: 'right' });
  await page.getByTestId('file-manager-context-menu').getByText('Delete', { exact: true }).click();
  const deleteDialog = page.getByTestId('file-manager-dialog');
  await deleteDialog.waitFor();
  await deleteDialog.getByRole('button', { name: 'Delete', exact: true }).click();
  for (let n = 0; n < 100 && !calls.some((call) => call.method === 'DELETE' && call.pathParam); n++) await page.waitForTimeout(50);
  const remove = calls.find((call) => call.method === 'DELETE' && call.pathParam);
  assert.deepEqual({ path: remove?.pathParam, recursive: remove?.recursive }, { path: 'notes.txt', recursive: 'false' });
  for (let n = 0; n < 100 && (await filesTree.locator('[data-file-row="notes.txt"]').count()) > 0; n++) await page.waitForTimeout(50);
  assert.equal(await filesTree.locator('[data-file-row="notes.txt"]').count(), 0, 'the listing follows the delete');

  // Rename takes a path, so it moves as well as renames.
  await filesTree.locator('[data-file-row="work"]').click({ button: 'right' });
  await page.getByTestId('file-manager-context-menu').getByText('Rename', { exact: true }).click();
  const renameDialog = page.getByTestId('file-manager-dialog');
  await renameDialog.waitFor();
  await renameDialog.locator('input').fill('scratch');
  await renameDialog.getByRole('button', { name: 'OK', exact: true }).click();
  for (let n = 0; n < 100 && !calls.some((call) => call.path === '/acp/workspaces/ws-1/files/rename'); n++) await page.waitForTimeout(50);
  assert.deepEqual(calls.find((call) => call.path === '/acp/workspaces/ws-1/files/rename')?.body, { from: 'work', to: 'scratch', overwrite: false });

  // 5b. Expanding opens the full File Manager dialog.
  const expandFiles = files.getByTestId('acp-workspace-files-expand');
  assert.equal((await expandFiles.textContent()).trim(), '');
  assert.equal(await expandFiles.getAttribute('aria-label'), 'Open File Manager');
  assert.equal(await expandFiles.evaluate((el) => getComputedStyle(el).backgroundColor), 'rgba(0, 0, 0, 0)');
  assert.equal(await filesTree.locator('[data-file-size], [data-file-modified]').count(), 0);
  await expandFiles.click();
  const fullModal = page.getByTestId('acp-workspace-files-modal');
  await fullModal.waitFor();
  await fullModal.locator('[data-file-row="scratch"]').waitFor();
  await fullModal.getByText('Size', { exact: true }).waitFor();
  await fullModal.getByText('Modified', { exact: true }).waitFor();
  const reportRow = fullModal.locator('[data-file-row="report.pdf"]');
  assert.equal(await reportRow.locator('[data-file-size]').textContent(), '400 B');
  const expectedModified = await page.evaluate((timestamp) => new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(timestamp), now);
  assert.equal(await reportRow.locator('[data-file-modified]').textContent(), expectedModified);
  await reportRow.click();
  await fullModal.waitFor({ state: 'detached' });
  const pdfTab = page.getByRole('tab', { name: 'report.pdf', exact: true });
  await pdfTab.waitFor();
  await document.filter({ visible: true }).locator('canvas').first().waitFor();
  await pdfTab.getByRole('button', { name: /Close/ }).click();
  await workspaceTab.click();

  // 6. The session's inspector carries the same workspace. It opens from the
  //    Sessions tab; session settings dock in the right-hand sidebar.
  await backToList();
  await page.locator('[data-acp-sidebar-tab="list"]:visible').click();
  await page.locator('#acp-sidebar-list:visible [data-acp-session-row="s1"]').click();
  // Opening the session keeps the navigation sidebar open; the settings
  // inspector is docked on the right (reopen it from the status row if needed).
  const settingsSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="right"]:visible');
  if (await settingsSidebar.count() === 0) {
    await page.locator('[data-acp-session="s1"]').getByRole('button', { name: 'Toggle session settings' }).click();
  }
  assert.equal(
    await settingsSidebar.getByRole('tab', { name: 'Workspace files' }).getAttribute('aria-selected'),
    'true',
    'the session opens on workspace files',
  );
  const sessionPanel = settingsSidebar.locator('[role="tabpanel"]:visible [data-testid="acp-workspace-panel"][data-workspace-kind="managed"]');
  await sessionPanel.waitFor();
  // Under a session the panel is compact: it offers no mount form of its own.
  assert.equal(await sessionPanel.getByTestId('acp-workspace-mount-form').count(), 0);

  // 7. "+" on a workspace row unfolds the configured harnesses; picking one
  //    starts a session in that workspace right away, with the harness's saved options.
  await backToList();
  await page.locator('[data-acp-workspace-row="ws-2"]:visible').waitFor({ state: 'visible' });
  await tree.locator('[data-acp-workspace-row="ws-2"]').hover();
  await tree.locator('[data-acp-workspace-row="ws-2"]').getByRole('button', { name: 'New session' }).click();
  const rowPicker = page.locator('[data-acp-harness-picker="ws-2"]');
  await rowPicker.waitFor();
  await rowPicker.getByText('New session in Legacy repo').waitFor();
  await rowPicker.locator('[data-acp-pick-harness="harness-1"]').click();
  await rowPicker.waitFor({ state: 'detached' });
  for (let n = 0; n < 100 && !calls.some((call) => call.method === 'POST' && call.path === '/acp/sessions'); n++) await page.waitForTimeout(50);
  const create = calls.find((call) => call.method === 'POST' && call.path === '/acp/sessions');
  assert.equal(create.body.workspace_id, 'ws-2', 'the session goes into the workspace the "+" sits on');
  assert.equal(create.body.cwd, undefined, 'a session in a workspace sends no cwd of its own');
  assert.equal(create.body.permission_mode, 'ask', 'the harness default applies');
  assert.equal(create.body.auto_start, true);
  assert.equal(await page.locator('[data-acp-launch-dialog]').count(), 0, 'no full form on the quick path');

  // The header "+" runs in the active session's workspace; the full form stays reachable from it.
  // Opening the session hid the drawer; the sidebar comes back from the rail.
  if (await workspacesTab.count() === 0) await rail.getByRole('button', { name: 'External ACP', exact: true }).click();
  const headerTrigger = page.getByRole('button', { name: 'New ACP session', exact: true });
  await headerTrigger.click();
  const headerMenu = page.locator('[data-acp-harness-picker="ws-2"]:visible');
  await headerMenu.waitFor();
  await headerMenu.locator('[data-acp-pick-harness="harness-1"]').waitFor();
  await headerMenu.getByText('Custom new session…').click();
  await page.locator('[data-acp-launch-dialog]').waitFor();
  await page.locator('[role="dialog"]').getByRole('button', { name: 'Cancel', exact: true }).click();
  await page.locator('[role="dialog"]').waitFor({ state: 'detached' });

  // 8. A new research workspace is created from the sidebar.
  await backToList();
  await page.getByTestId('acp-new-managed-workspace').locator('visible=true').click();
  const newDialog = page.getByTestId('acp-new-workspace-dialog');
  await newDialog.waitFor();
  await newDialog.getByRole('textbox', { name: 'Name' }).fill('New study');
  await newDialog.getByRole('button', { name: 'OK', exact: true }).click();
  for (let n = 0; n < 100 && !calls.some((call) => call.method === 'POST' && call.path === '/acp/workspaces'); n++) await page.waitForTimeout(50);
  assert.deepEqual(calls.find((call) => call.method === 'POST' && call.path === '/acp/workspaces')?.body, { kind: 'managed', name: 'New study' });
  await tree.locator('[data-acp-workspace-row="ws-new"]').waitFor();

  // 9. Registering a local folder: typing in the path input offers live shadcn
  //    select-style autocompletion (Tab drills down, click selects), and the
  //    folder browser also fills the dialog and names the workspace.
  await backToList();
  await page.getByTestId('acp-register-local-workspace').locator('visible=true').click();
  const localDialog = page.locator('[data-testid="acp-new-workspace-dialog"][data-kind="local"]');
  await localDialog.waitFor();

  // 9a. Type `/home/me/p` in the path combobox -> shadcn dropdown suggests `projects`.
  const pathCombo = localDialog.getByRole('combobox', { name: 'Folder path' });
  await pathCombo.click();
  await pathCombo.fill('/home/me/p');
  const suggestions = page.getByTestId('acp-path-suggestions');
  await suggestions.locator('[data-path-suggestion="/home/me/projects"]').waitFor();
  assert.equal(await suggestions.locator('[data-path-suggestion="/home/me/data"]').count(), 0, 'non-matching folders are filtered out');
  // Tab completes to `/home/me/projects/` and lists its children.
  await pathCombo.press('Tab');
  assert.equal(await pathCombo.inputValue(), '/home/me/projects/');
  await suggestions.locator('[data-path-suggestion="/home/me/projects/analysis"]').waitFor();
  await suggestions.locator('[data-path-suggestion="/home/me/projects/analysis"]').click();
  assert.equal(await pathCombo.inputValue(), '/home/me/projects/analysis');
  assert.equal(await localDialog.getByRole('textbox', { name: 'Name' }).inputValue(), 'analysis');

  // Clear inputs before exercising the full folder browser.
  await pathCombo.fill('');
  await localDialog.getByRole('textbox', { name: 'Name' }).fill('');
  await localDialog.getByTestId('acp-workspace-browse').click();
  const picker = page.getByTestId('acp-folder-picker');
  const pickerTree = picker.getByTestId('file-manager');
  await pickerTree.locator('[data-file-row="home/me/projects"]').waitFor();
  assert.equal(await pickerTree.locator('[data-file-row="home/me/.config"]').count(), 0, 'dotfolders are hidden by default');
  // A folder this process cannot open is listed, but clicking it does not select or enter it.
  await pickerTree.locator('[data-file-row="home/me/locked"]').click();
  assert.equal(await picker.getByTestId('acp-folder-picker-current').textContent(), '/home/me');
  await pickerTree.locator('[data-file-row="home/me/projects"]').dblclick();
  await pickerTree.locator('[data-file-row="home/me/projects/analysis"]').waitFor();
  assert.ok(calls.some((call) => call.path === '/acp/host-directories' && call.dir === '/home/me/projects'), 'the gateway listed the opened folder');
  await pickerTree.locator('[data-file-row="home/me/projects/papers"]').click();
  assert.equal(await picker.getByTestId('acp-folder-picker-current').textContent(), '/home/me/projects/papers');
  await picker.getByTestId('acp-folder-picker-select').click();
  await picker.waitFor({ state: 'detached' }).catch(() => {});
  assert.equal(await pathCombo.inputValue(), '/home/me/projects/papers');
  // The folder's name becomes the workspace name unless one was typed.
  assert.equal(await localDialog.getByRole('textbox', { name: 'Name' }).inputValue(), 'papers');
  await localDialog.getByRole('button', { name: 'Cancel', exact: true }).click();

  await openTray();
  await contextPanel.getByRole('checkbox', { name: 'plot.png' }).check();
  assert.equal(await contextPanel.getByRole('combobox').count(), 0);
  await contextPanel.locator('[data-context-card]:has(input:checked)').first().dragTo(sessionTab);
  await contextPanel.waitFor({ state: 'hidden' });
  await session.locator('[data-composer-input]').fill('Review the marked image');
  const posted = page.waitForResponse(response => response.url().endsWith('/acp/sessions/s1/prompt'));
  await session.getByRole('button', { name: 'Send', exact: true }).click();
  assert.equal((await posted).status(), 202);
  assert.equal(imagePrompt.attachments.length, 1);
  assert.equal(imagePrompt.attachments[0].mime_type, 'image/png');
  assert.ok(imagePrompt.text.includes('1. Review this peak'));
  assert.match(imagePrompt.text, /"workspacePath": "[^"]+\/plot\.png"/);
  assert.ok(imagePrompt.text.includes('"marks": ['));
  assert.ok(!imagePrompt.text.includes('data:image/'));
  await page.reload();
  if (!await session.isVisible()) await sessionTab.click();
  await session.getByText('Review the marked image', { exact: false }).first().waitFor();
  assert.equal(historyReads, 0);
  await session.getByText('1 attached references', { exact: false }).or(session.locator('summary').filter({ hasText: /reference/i })).first().click();
  await session.locator('summary').filter({ hasText: 'plot.png' }).click();
  await session.getByRole('img', { name: 'plot.png' }).waitFor();
  assert.equal(historyReads, 1);
  await openTray();
  await contextPanel.getByText('No collected context', { exact: true }).waitFor();

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-workspaces-tree.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

// ACP session right-hand settings sidebar Playwright test.
// Verifies:
// 1. The session tab docks session settings (the AcpInspector) in a right
//    sidebar, open by default; the left navigation sidebar loses its
//    "Session settings" (overview) tab.
// 2. Settings edited in the right sidebar reach the gateway (config option,
//    permission policy, MCP attach).
// 3. The status-row toggle and the panel's collapse button close/reopen it.
// 4. Narrow (split) containers switch it to an overlay drawer that does not
//    squish the transcript; Escape dismisses it.
// 5. The ACP workspace tab keeps its overview inspector tab.
// Run with: node tests/acp-settings-sidebar.mjs
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1456';
const server = spawn(
  process.execPath,
  ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1456', '--strictPort', '--bypass-lock'],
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
  await page.addInitScript(() => localStorage.setItem('autonomics.lang', 'en'));

  const now = Date.now();
  const harness = {
    id: 'h1', name: 'Claude', preset: null, command: 'mock-acp', args: [], env: {},
    env_remove: [], default_cwd: null, auth_method: null, permission_mode: 'ask',
    attach_mcp: true, mcp_access: 'read_only', enabled: true, created_at: now, updated_at: now,
  };
  const detail = {
    id: 's1', harness_id: 'h1', harness_name: 'Claude', title: 'Analysis Run',
    cwd: '/tmp/study', additional_dirs: [], workspace_id: 'ws-1',
    permission_mode: 'ask', attach_mcp: true, mcp_attached: true, mcp_access: 'read_only',
    status: 'idle', live: false, pending_permissions_count: 0, pending_permissions: [],
    plan: [{ content: 'Run differential expression script', status: 'in_progress', priority: 'high' }],
    stderr: [], events: [], available_commands: [], queued_prompts: [],
    config_options: [
      {
        id: 'model', name: 'Model', category: 'model', current_value: 'sonnet',
        options: [
          { value: 'sonnet', name: 'Claude Sonnet' },
          { value: 'opus', name: 'Claude Opus' },
        ],
      },
    ],
    modes: null, models: null, usage: { used: 1200, size: 200000 },
    agent_info: { name: 'mock-acp', title: 'Mock', version: '1.0' },
    capabilities: { load_session: false, resume_session: false, close_session: true, fork_session: false, additional_directories: false, prompt_image: false, prompt_embedded_context: false, mcp_http: true, mcp_sse: false },
    created_at: now, updated_at: now,
  };
  const summary = { ...detail, plan: undefined, events: undefined, config_options: undefined };
  const looseDetail = { ...detail, id: 's2', title: 'Loose session', workspace_id: null };
  const looseSummary = { ...looseDetail, plan: undefined, events: undefined, config_options: undefined };
  const workspace = {
    id: 'ws-1', name: 'Study workspace', slug: 'study', kind: 'managed',
    root_path: '/tmp/study', parent_workspace_id: null, git_branch: null,
    base_branch: null, mounts: [], default_harness_id: null, permission_mode: 'ask',
    mcp_access: 'read_only', standing_instructions: null, wiki_entry_id: null, tags: [],
    pinned: false, archived: false, created_by_agent: null, target_location_id: null,
    remote_root_path: null, session_count: 1, created_at: now, updated_at: now,
  };
  const calls = [];

  const historyRequests = [];
  const gitCalls = [];
  const commitDiffRequests = [];
  let progress = null;
  let bulkGitChanges = false;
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
          last_seq: 0, agents: [], contexts: {},
          display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
          model_catalog: { providers: [], models: [], groups: [], active_model: null },
        },
      });
    }
    if (path === '/model-config') return route.fulfill({ json: { providers: [], models: [], groups: [], active_model: null } });
    if (path === '/embedding-config') return route.fulfill({ json: { enabled: false, base_url: '', model: '', batch_size: 32, timeout_secs: 30 } });
    if (path === '/storage/agents') return route.fulfill({ json: [] });
    if (path === '/settings') return route.fulfill({ json: {} });
    if (path === '/gateway/status') return route.fulfill({ json: { running: true } });
    if (path.startsWith('/bib/')) return route.fulfill({ json: { collections: [], articles: [], sources: [], rules: [], items: [], total: 0 } });

    if (path === '/acp/presets') return route.fulfill({ json: [] });
    if (path === '/acp/harnesses' && method === 'GET') return route.fulfill({ json: [harness] });
    if (path === '/acp/sessions' && method === 'GET') return route.fulfill({ json: [summary, looseSummary] });
    if (path === '/acp/workspaces') return route.fulfill({ json: [workspace] });
    if (path === '/acp/workspaces/ws-1/files') {
      const entries = {
        '': [{ path: 'notes', is_dir: true }, { path: 'work', is_dir: true }, { path: 'clean.txt', is_dir: false }],
        notes: [{ path: 'notes/new.txt', is_dir: false }],
        work: [{ path: 'work/analysis.py', is_dir: false }],
      };
      return route.fulfill({ json: entries[url.searchParams.get('path') ?? ''] ?? [] });
    }
    if (path === '/acp/workspaces/ws-1/outputs') return route.fulfill({ json: { entries: [], truncated: false } });
    if (path === '/acp/workspaces/ws-1/git') {
      return route.fulfill({
        json: {
          repo_root: '/tmp/study', branch: 'main', head_short: 'abc1234',
          dirty_count: 2, ahead: 1, behind: 0, is_worktree: false, upstream: 'origin/main',
        },
      });
    }
    if (path === '/acp/workspaces/ws-1/git/refs') {
      const branch = (name, remote, current) => ({
        name, remote, upstream: current ? 'origin/main' : null, current, in_worktree: false,
        commit: 'abc1234', timestamp: 0, subject: 'Analyze cohort',
      });
      return route.fulfill({
        json: {
          current: 'main', upstream: 'origin/main',
          branches: [branch('main', null, true), branch('origin/main', 'origin', false)],
          tags: [{ name: 'v1', commit: 'd4e5f6a', timestamp: 0, subject: 'feature work' }],
          remotes: [{ name: 'origin', fetch_url: '/tmp/remote.git', push_url: '/tmp/remote.git' }],
        },
      });
    }
    if (path === '/acp/workspaces/ws-1/git/stash' && method === 'GET') {
      return route.fulfill({ json: [] });
    }
    if (path === '/acp/workspaces/ws-1/git/commit' && method === 'GET') {
      return route.fulfill({
        json: {
          id: 'm1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0', parents: ['f1a2b3c'], subject: 'merge feature',
          body: 'Brings the feature branch in.\n', author_name: 'Ada', author_email: 'a@b.c', timestamp: 0,
          files: [{ path: 'work/analysis.py', status: 'modified', additions: 3, deletions: 1, original_path: null }],
        },
      });
    }
    if (path === '/acp/workspaces/ws-1/git/commit/diff') {
      commitDiffRequests.push(`${url.searchParams.get('reference')}:${url.searchParams.get('path')}`);
      return route.fulfill({ json: '@@ -1,2 +1,2 @@\n-old line\n+new line' });
    }
    if (path.startsWith('/acp/workspaces/ws-1/git') && method !== 'GET') {
      const body = req.postData() ? req.postDataJSON() : undefined;
      gitCalls.push({ method, path: path.slice('/acp/workspaces/ws-1'.length), body });
      if (path.endsWith('/git/commit')) return route.fulfill({ json: { hash: 'def5678' } });
      return route.fulfill({ status: 204 });
    }
    if (path === '/acp/workspaces/ws-1/git/history') {
      historyRequests.push(Number(url.searchParams.get('limit')));
      const ref = (id, name, revision, category) => ({ id, name, revision, category });
      const commit = (id, parent_ids, subject) => ({
        id, short_id: id.slice(0, 7), parent_ids, subject, author: 'Ada', author_email: 'a@b.c',
        timestamp: 0, stats: { files: 1, insertions: 1, deletions: 0 }, references: [],
      });
      return route.fulfill({
        json: {
          branch: 'main', head_short: 'm1e2f3a',
          current_ref: ref('refs/heads/main', 'main', 'm1e2f3a', 'branches'),
          remote_ref: null,
          has_more: Number(url.searchParams.get('limit')) < 100,
          commits: [
            { ...commit('m1e2f3a', ['f1a2b3c', 'd4e5f6a'], 'merge feature'), references: [ref('refs/heads/main', 'main', 'm1e2f3a', 'branches')] },
            { ...commit('f1a2b3c', ['b1c2d3e'], 'base work'), references: [] },
            { ...commit('d4e5f6a', ['b1c2d3e'], 'feature work'), references: [ref('refs/heads/feature', 'feature', 'd4e5f6a', 'branches'), ref('refs/tags/v1', 'v1', 'd4e5f6a', 'tags')] },
            { ...commit('b1c2d3e', [], 'root'), references: [] },
          ],
        },
      });
    }
    if (path === '/acp/workspaces/ws-1/git/diff') {
      const filePath = url.searchParams.get('path');
      const side = url.searchParams.get('side');
      return route.fulfill({
        json: {
          branch: 'main', head_short: 'abc1234', dirty_count: 2,
          progress,
          upstream: 'origin/main',
          files: [
            {
              path: 'work/analysis.py', status: 'modified', additions: 3, deletions: 1,
              staged_status: 'modified', unstaged_status: 'modified',
              staged_additions: 1, staged_deletions: 0, original_path: null,
            },
            {
              path: 'notes/new.txt', status: 'untracked', additions: null, deletions: null,
              staged_status: null, unstaged_status: 'untracked', original_path: null,
            },
            ...(bulkGitChanges ? Array.from({ length: 9500 }, (_, index) => ({
              path: `bulk/file-${String(index).padStart(4, '0')}.txt`,
              status: 'untracked',
              unstaged_status: 'untracked',
            })) : []),
          ],
          ...(filePath ? { diff: side === 'staged' ? '@@ -1 +1 @@\n+staged line' : '@@ -1,2 +1,2 @@\n-old line\n+new line' } : {}),
        },
      });
    }
    if (path === '/datalake/locations') return route.fulfill({ json: { locations: [] } });
    if (path === '/datalake/assets') return route.fulfill({ json: { assets: [] } });
    if (path === '/acp/usage') {
      return route.fulfill({ json: { providers: {}, credentials: {}, refreshing: false, preferences: { enabled_providers: {}, pinned_providers: [], percentage_display: 'used', status_bar_mode: 'off', status_bar_windows: {}, poll_interval_secs: 60 } } });
    }
    if (path === '/acp/sessions/s1' && method === 'GET') return route.fulfill({ json: detail });
    if (path === '/acp/sessions/s2' && method === 'GET') return route.fulfill({ json: looseDetail });
    if (path === '/acp/sessions/s1' && method === 'PATCH') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      Object.assign(detail, body);
      return route.fulfill({ json: detail });
    }
    if (path === '/acp/sessions/s1/config' && method === 'PUT') {
      const body = req.postDataJSON();
      calls.push({ method, path, body });
      const opt = detail.config_options.find((item) => item.id === body.config_id);
      if (opt) opt.current_value = body.value;
      return route.fulfill({ json: detail.config_options });
    }
    if (path === '/acp/sessions/s1/mcp') return route.fulfill({ json: { servers: [], restart_recommended: false } });
    if (path === '/acp/sessions/s2/mcp') return route.fulfill({ json: { servers: [], restart_recommended: false } });
    if (path === '/acp/sessions/s1/commands') return route.fulfill({ json: [] });
    return route.fulfill({ status: 404, json: { error: 'Not mocked: ' + path } });
  });
  await page.route('**/api/v1/events', () => new Promise(() => {}));

  await page.goto(origin, { waitUntil: 'domcontentloaded' });
  await page.locator('main[data-workbench]').waitFor();

  // Open a session tab directly through the workbench store.
  await page.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    store.openEditor({ kind: 'acp-session', params: { sessionId: 's1' } });
  });
  const sessionView = page.locator('[data-acp-session="s1"]');
  await sessionView.waitFor();

  // 1. Settings dock on the right, open by default; the left sidebar keeps
  //    only navigation tabs.
  const settingsSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="right"]:visible');
  await settingsSidebar.waitFor();
  assert.equal(await settingsSidebar.getAttribute('aria-label'), 'Session settings');
  const settingsTab = settingsSidebar.getByRole('tab', { name: 'Session settings' });
  const filesTab = settingsSidebar.getByRole('tab', { name: 'Workspace files' });
  const gitTab = settingsSidebar.getByRole('tab', { name: 'Git changes' });
  assert.equal(await filesTab.getAttribute('aria-selected'), 'true', 'files tab is the default');
  const filesPanel = settingsSidebar.getByRole('tabpanel', { name: 'Workspace files' });
  const fileScroll = filesPanel.getByTestId('file-manager-scroll');
  await fileScroll.waitFor();
  const filesBounds = await filesPanel.boundingBox();
  const scrollBounds = await fileScroll.boundingBox();
  assert.ok(scrollBounds.height > filesBounds.height / 2, 'file list fills the available space');
  const fileManager = filesPanel.getByTestId('file-manager');
  assert.equal(await fileManager.evaluate((el) => getComputedStyle(el).backgroundColor), 'rgba(0, 0, 0, 0)');
  assert.equal(await fileManager.getByText(/^(Size|Modified)$/).count(), 0);
  const cleanFile = fileManager.locator('[data-file-row="clean.txt"]');
  await cleanFile.waitFor();
  assert.equal(await cleanFile.locator('[data-file-decoration]').count(), 0);

  await fileManager.locator('[data-file-row="work"]').dblclick();
  const modified = fileManager.locator('[data-file-row="work/analysis.py"] [data-file-decoration="M"]');
  await modified.waitFor();
  assert.equal(await modified.getAttribute('aria-label'), 'modified');
  await fileManager.locator('[data-file-row="work/analysis.py"] [data-slot="file-type"][data-type="py"]').waitFor();
  await fileManager.locator('[data-file-row="notes"]').dblclick();
  await fileManager.locator('[data-file-row="notes/new.txt"] [data-file-decoration="U"]').waitFor();
  await fileManager.locator('[data-file-row="notes/new.txt"] [data-slot="file-type"][data-type="txt"]').waitFor();


  await settingsTab.click();
  await settingsSidebar.getByText('Run differential expression script').waitFor();
  assert.equal(
    await settingsSidebar.locator('[role="tabpanel"]:visible [data-testid="acp-workspace-panel"]').count(),
    0,
    'file browser moved out of the settings tab',
  );
  const workspaceSettings = settingsSidebar.getByTestId('acp-workspace-settings');
  await workspaceSettings.getByTestId('acp-workspace-target').waitFor();
  await workspaceSettings.getByTestId('acp-workspace-delete').waitFor();
  await filesTab.click();
  assert.equal(await workspaceSettings.isVisible(), false, 'workspace controls belong to the settings tab');
  assert.equal(await filesTab.getAttribute('aria-selected'), 'true');
  await settingsSidebar.locator('[role="tabpanel"]:visible [data-testid="acp-workspace-panel"]').waitFor();
  assert.equal(
    await settingsSidebar.locator('[role="tabpanel"]:visible [data-testid="acp-workspace-git"]').count(),
    0,
    'Git changes moved out of the files tab',
  );
  // Git changes have their own tab, laid out after VS Code's Source Control
  // view: header, toolbar, commit box, then the groups and the graph.
  await gitTab.click();
  assert.equal(await gitTab.getAttribute('aria-selected'), 'true');
  const gitPanel = settingsSidebar.locator('[role="tabpanel"]:visible [data-testid="acp-workspace-git"]');
  await gitPanel.waitFor();
  const sectionHeight = (id) =>
    gitPanel.locator(`[data-acp-git-section="${id}"]`).evaluate((el) => el.getBoundingClientRect().height);
  const headerHeightOf = (id) =>
    gitPanel.locator(`[data-acp-git-section="${id}"] > [data-git-measure^="header"]`).evaluate((el) => el.getBoundingClientRect().height);
  const until = async (check, what) => {
    for (let i = 0; i < 100; i += 1) {
      if (check()) return;
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    assert.fail(`timed out waiting for ${what}; calls: ${JSON.stringify(gitCalls)}`);
  };
  const row = (section, path) =>
    gitPanel.locator(`[data-acp-git-section="${section}"] [data-source-control-path="${path}"]`);
  const stagedRow = row('staged', 'work/analysis.py');
  const changedRow = row('changes', 'work/analysis.py');
  const untrackedRow = row('untracked', 'notes/new.txt');
  await stagedRow.waitFor();
  await changedRow.waitFor();
  await untrackedRow.waitFor();
  await gitPanel.getByTestId('source-control-head-identity').getByText('main', { exact: true }).waitFor();
  // A file is in both groups when it has staged and unstaged changes.
  assert.equal(await gitPanel.locator('[data-acp-git-section="merge"]').count(), 0);
  await gitPanel.getByRole('button', { name: /^Staged Changes/ }).waitFor();
  await gitPanel.getByRole('button', { name: /^Untracked/ }).waitFor();
  await stagedRow.getByText('M', { exact: true }).waitFor();
  await untrackedRow.getByText('U', { exact: true }).waitFor();

  // The commit box names the branch, and Ctrl+Enter commits everything.
  const commitButton = gitPanel.getByTestId('acp-git-commit');
  await gitPanel.getByTestId('acp-git-commit-input').waitFor();
  assert.equal((await commitButton.textContent()).trim(), 'Commit');
  assert.match(await gitPanel.getByTestId('acp-git-commit-input').getAttribute('placeholder'), /main/);
  await gitPanel.getByTestId('acp-git-commit-input').fill('Analyze cohort');
  await gitPanel.getByTestId('acp-git-commit-input').press('Control+Enter');
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/commit')), 'the commit');
  assert.deepEqual(
    gitCalls.filter((call) => /\/git\/(commit|changes)/.test(call.path)),
    [
      { method: 'POST', path: '/git/changes/stage', body: { paths: [] } },
      { method: 'POST', path: '/git/commit', body: { message: 'Analyze cohort', signoff: false, after: 'none' } },
    ],
  );
  assert.equal(await gitPanel.getByTestId('acp-git-commit-input').inputValue(), '');
  // The draft survives leaving the tab.
  await gitPanel.getByTestId('acp-git-commit-input').fill('draft');
  await gitTab.press('ArrowLeft');
  await filesTab.press('ArrowRight');
  await gitPanel.getByTestId('acp-git-commit-input').waitFor();
  assert.equal(await gitPanel.getByTestId('acp-git-commit-input').inputValue(), 'draft');

  // A row's inline action stages it.
  gitCalls.length = 0;
  await untrackedRow.hover();
  await untrackedRow.locator('[data-git-action="stage"]').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/changes/stage')), 'staging');
  assert.deepEqual(gitCalls[0], { method: 'POST', path: '/git/changes/stage', body: { paths: ['notes/new.txt'] } });
  // Discarding asks first, then discards that file.
  gitCalls.length = 0;
  await changedRow.hover();
  await changedRow.locator('[data-git-action="discard"]').click();
  const confirm = page.getByTestId('acp-git-confirm');
  await confirm.waitFor();
  assert.match(await confirm.textContent(), /work\/analysis\.py/);
  await page.getByTestId('acp-git-confirm-action').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/changes/discard')), 'discarding');
  assert.deepEqual(gitCalls[0].body, { paths: ['work/analysis.py'] });
  // A group's header action takes the whole group.
  gitCalls.length = 0;
  await gitPanel.locator('[data-acp-git-section="staged"] > [data-git-measure]').hover();
  await gitPanel.locator('[data-acp-git-section="staged"]').getByRole('button', { name: 'Unstage All Changes' }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/changes/unstage')), 'unstaging');
  assert.deepEqual(gitCalls[0].body, { paths: ['work/analysis.py'] });
  // The row's context menu can ignore a file.
  gitCalls.length = 0;
  await untrackedRow.click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Add to .gitignore' }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/ignore')), 'ignoring');
  assert.deepEqual(gitCalls[0].body, { paths: ['notes/new.txt'] });

  // The toolbar: pull and push go to the upstream, checkout picks a branch.
  gitCalls.length = 0;
  await gitPanel.getByTestId('acp-git-pull').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/pull')), 'pulling');
  await gitPanel.getByTestId('acp-git-push').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/push')), 'pushing');
  assert.deepEqual(gitCalls.map((call) => [call.path, call.body]), [['/git/pull', {}], ['/git/push', {}]]);
  await gitPanel.getByTestId('acp-git-checkout').click();
  const pick = page.getByTestId('acp-git-quick-pick');
  await pick.waitFor();
  assert.equal(await pick.getByTestId('acp-git-quick-pick-item').count(), 2);
  const currentBranchItem = pick.locator('[data-testid="acp-git-quick-pick-item"][data-value="main"]');
  await currentBranchItem.waitFor();
  assert.equal(await currentBranchItem.isDisabled(), true, 'the current branch is not offered');
  gitCalls.length = 0;
  await pick.locator('[data-testid="acp-git-quick-pick-item"][data-value="origin/main"]').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/checkout')), 'checkout');
  assert.deepEqual(gitCalls[0].body, { reference: 'origin/main', detached: false });
  await pick.waitFor({ state: 'detached' });

  // "More Actions" holds the rest of the title menu.
  gitCalls.length = 0;
  await gitPanel.getByTestId('acp-git-more-actions').click();
  const moreMenu = page.getByTestId('acp-git-more-menu');
  await moreMenu.waitFor();
  await moreMenu.getByRole('menuitem', { name: 'Fetch', exact: true }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/fetch')), 'fetching');
  await gitPanel.getByTestId('acp-git-more-actions').click();
  await moreMenu.getByRole('menuitem', { name: 'Stash', exact: true }).hover();
  await page.getByRole('menuitem', { name: 'Stash (Include Untracked)' }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/stash')), 'stashing');
  assert.deepEqual(gitCalls[1].body, { include_untracked: true });
  await gitPanel.getByTestId('acp-git-more-actions').click();
  await moreMenu.getByRole('menuitem', { name: 'Branches', exact: true }).hover();
  await page.getByRole('menuitem', { name: 'Delete Branch...' }).click();
  const deletePick = page.getByTestId('acp-git-quick-pick');
  await deletePick.waitFor();
  assert.equal(await deletePick.getByTestId('acp-git-quick-pick-item').count(), 2, 'the current branch is not offered, remote branches are');
  await page.keyboard.press('Escape');
  await deletePick.waitFor({ state: 'detached' });

  // The commit button's arrow lists the other ways to commit.
  gitCalls.length = 0;
  await gitPanel.getByTestId('acp-git-commit-menu').click();
  await page.getByTestId('acp-git-commit-options').getByRole('menuitem', { name: 'Undo Last Commit' }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/undo-commit')), 'undoing');
  gitCalls.length = 0;
  await gitPanel.getByTestId('acp-git-commit-menu').click();
  await page.getByTestId('acp-git-commit-options').getByRole('menuitem', { name: 'Commit & Push' }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/commit') && call.body.after === 'push'), 'commit and push');

  // A merge that stopped half way turns the button into Continue, with an abort.
  gitCalls.length = 0;
  progress = 'merge';
  await gitPanel.getByTestId('acp-git-refresh').click();
  await gitPanel.locator('[data-testid="acp-git-progress"][data-progress="merge"]').waitFor();
  assert.equal((await commitButton.textContent()).trim(), 'Continue Merge');
  await gitPanel.getByTestId('acp-git-abort').click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/progress')), 'aborting');
  assert.deepEqual(gitCalls[0].body, { action: 'abort' });
  progress = null;
  await gitPanel.getByTestId('acp-git-refresh').click();
  await gitPanel.getByTestId('acp-git-progress').waitFor({ state: 'detached' });

  // Filtering narrows every group and closes on Escape.
  await gitPanel.getByRole('button', { name: 'Filter files by name' }).click();
  const filterInput = gitPanel.getByTestId('source-control-filter-input');
  await filterInput.fill('nomatch');
  await gitPanel.getByText('No changed files match "nomatch"', { exact: true }).waitFor();
  await filterInput.press('Escape');
  await changedRow.waitFor();

  // Commit graph, rendered with VS Code's swimlane layout as the last view.
  const graph = gitPanel.locator('[data-acp-git-section="graph"]');
  await graph.waitFor();
  const commits = graph.locator('[data-testid="acp-git-history-commit"]');
  assert.equal(await commits.count(), 4);
  assert.equal(await commits.first().getAttribute('data-commit-id'), 'm1e2f3a');
  assert.equal(await commits.first().getAttribute('data-current'), 'true', 'HEAD row is marked');
  assert.equal(await commits.last().getAttribute('data-current'), null);
  const widths = [];
  for (const svg of await graph.locator('svg[data-testid="acp-git-history-graph"]').all()) {
    widths.push(Number(await svg.getAttribute('width')));
  }
  // The merge forks its second parent into a new lane, so the rows below it
  // are drawn two lanes (22px) wide; every row adds one leading lane of padding.
  assert.deepEqual(widths, [33, 33, 33, 33]);
  const laneCounts = [];
  for (const commit of await commits.all()) {
    laneCounts.push(await commit.locator('svg[data-testid="acp-git-history-graph"] path').count());
  }
  assert.equal(laneCounts[0], 2, 'merge draws the first-parent line and the forked -\\ branch');
  assert.ok(laneCounts[1] > 0 && laneCounts[2] > 0);
  // The merge commit's node is a double circle, HEAD's is a hollow ring.
  assert.equal(await commits.nth(0).locator('svg[data-testid="acp-git-history-graph"] circle').count(), 2);
  assert.equal(await commits.nth(1).locator('svg[data-testid="acp-git-history-graph"] circle').count(), 1);
  assert.equal(await commits.nth(2).locator('svg[data-testid="acp-git-history-graph"] circle').count(), 1);
  // Reference pills use the lane color of the commit they point at.
  const pill = commits.nth(0).locator('[data-testid="acp-git-history-ref"]');
  await pill.waitFor();
  assert.match(await pill.getAttribute('style'), /--git-graph-ref/);
  await commits.nth(0).getByText('merge feature', { exact: true }).waitFor();
  await commits.nth(0).getByText('Ada', { exact: true }).waitFor();
  assert.equal(await commits.nth(2).locator('[data-testid="acp-git-history-ref"]').count(), 2, 'feature branch and tag pills');
  // Clicking a commit shows what it changed; a file shows its diff.
  gitCalls.length = 0;
  await commits.first().click();
  const commitDetail = gitPanel.getByTestId('acp-git-commit-detail');
  await commitDetail.getByTestId('acp-git-commit-file').waitFor();
  assert.match(await commitDetail.textContent(), /merge feature/);
  await commitDetail.getByTestId('acp-git-commit-file').click();
  await gitPanel.locator('[data-acp-git-section="graph"] [data-testid="acp-git-inline-diff"]').getByText('+new line', { exact: true }).waitFor();
  assert.ok(commitDiffRequests.includes('m1e2f3a:work/analysis.py'), `${commitDiffRequests}`);
  // A commit's menu offers checkout, branch, tag, cherry-pick and copying.
  await commits.nth(1).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Checkout (Detached)' }).waitFor();
  await page.getByRole('menuitem', { name: 'Cherry Pick...' }).waitFor();
  await page.getByRole('menuitem', { name: 'Copy Commit Hash' }).click();
  // A reference pill has its own menu.
  gitCalls.length = 0;
  await pill.click();
  await page.getByTestId('acp-git-history-ref-menu').getByRole('menuitem', { name: 'Checkout', exact: true }).click();
  await until(() => gitCalls.some((call) => call.path.endsWith('/git/checkout')), 'checkout from the pill');
  assert.deepEqual(gitCalls[0].body, { reference: 'main', detached: false });
  // Paging grows the request until the history is exhausted.
  await gitPanel.getByRole('button', { name: 'Load more commits' }).click();
  await gitPanel.getByRole('button', { name: 'Load more commits' }).waitFor({ state: 'detached' });
  assert.equal(await commits.count(), 4);
  assert.deepEqual(historyRequests.slice(-2), [50, 100]);
  // The graph is a collapsible view like the groups.
  await gitPanel.getByRole('button', { name: /^Commit graph/ }).click();
  assert.ok(Math.abs((await sectionHeight('graph')) - (await headerHeightOf('graph'))) < 1, 'a collapsed graph keeps only its header');
  await gitPanel.getByRole('button', { name: /^Commit graph/ }).click();
  await commits.first().waitFor();

  // The four views always exist and share the whole panel height, like the
  // views of a VS Code sidebar: each keeps its header, and the body left over
  // is split in proportion to the content height.
  const before = await Promise.all(['staged', 'untracked', 'graph'].map(sectionHeight));
  const splitHeight = await gitPanel.evaluate((el) => el.querySelector('[data-git-split]').getBoundingClientRect().height);
  const every = await Promise.all(['staged', 'changes', 'untracked', 'graph'].map(sectionHeight));
  assert.ok(Math.abs(every.reduce((sum, height) => sum + height, 0) - splitHeight) < 1, `views fill the panel: ${every} vs ${splitHeight}`);
  assert.ok(before[2] > before[0] && before[0] > (await headerHeightOf('staged')), `taller content gets more: ${before}`);
  // Dragging a sash moves height from one view to the other and remembers it.
  const sash = gitPanel.locator('[data-git-sash]').nth(2);
  const sashBox = await sash.boundingBox();
  await page.mouse.move(sashBox.x + sashBox.width / 2, sashBox.y);
  await page.mouse.down();
  await page.mouse.move(sashBox.x + sashBox.width / 2, sashBox.y + 60, { steps: 6 });
  await page.mouse.up();
  const dragged = await Promise.all(['staged', 'untracked', 'graph'].map(sectionHeight));
  // The third sash sits between the untracked files and the graph.
  assert.ok(dragged[1] - before[1] > 55, `untracked grew: ${before} -> ${dragged}`);
  assert.ok(before[2] - dragged[2] > 55, `graph shrank: ${before} -> ${dragged}`);
  assert.ok(Math.abs(dragged[0] - before[0]) < 1, `staged is untouched: ${before} -> ${dragged}`);
  assert.equal(
    await page.evaluate(() => localStorage.getItem('autonomics.acp.gitSectionHeights.v2') !== null),
    true,
    'the dragged split is remembered',
  );
  // Double-clicking a sash drops the remembered split and fits the content again.
  const sashAgain = await sash.boundingBox();
  await page.mouse.dblclick(sashAgain.x + sashAgain.width / 2, sashAgain.y);
  const reset = await Promise.all(['staged', 'untracked', 'graph'].map(sectionHeight));
  assert.ok(Math.abs(reset[0] - before[0]) < 1, `reset to content sizes: ${reset}`);
  assert.equal(
    await page.evaluate(() => localStorage.getItem('autonomics.acp.gitSectionHeights.v2')),
    null,
  );
  // Icon tabs keep the left sidebar's arrow-key navigation.
  await gitTab.press('ArrowLeft');
  assert.equal(await filesTab.getAttribute('aria-selected'), 'true');
  await filesTab.press('ArrowLeft');
  assert.equal(await settingsTab.getAttribute('aria-selected'), 'true');
  await settingsSidebar.getByText('Run differential expression script').waitFor();
  const navSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="left"]:visible');
  await navSidebar.locator('[data-acp-sidebar-tab="workspaces"]').waitFor();
  assert.equal(await navSidebar.locator('[data-acp-sidebar-tab="overview"]').count(), 0, 'overview tab moved out of the navigation sidebar');

  // 2. Editing settings in the right sidebar reaches the gateway.
  const waitForCall = async (match) => {
    for (let n = 0; n < 200 && !calls.some(match); n++) await page.waitForTimeout(50);
    assert.ok(calls.some(match), 'expected gateway call was never made');
  };
  await settingsSidebar.getByRole('combobox', { name: 'Model', exact: true }).click();
  await page.getByRole('option', { name: /opus/i }).click();
  await waitForCall((c) => c.path === '/acp/sessions/s1/config' && c.body?.config_id === 'model');
  assert.deepEqual(
    calls.find((c) => c.path === '/acp/sessions/s1/config' && c.body?.config_id === 'model')?.body,
    { config_id: 'model', value: 'opus' },
  );
  await settingsSidebar.getByRole('combobox', { name: 'Permission policy', exact: true }).click();
  await page.getByRole('option', { name: 'Auto-allow all', exact: true }).click();
  await waitForCall((c) => c.method === 'PATCH' && c.body?.permission_mode);
  assert.deepEqual(
    calls.find((c) => c.method === 'PATCH' && c.path === '/acp/sessions/s1')?.body,
    { permission_mode: 'auto_allow_all' },
  );
  const mcpSwitch = settingsSidebar.getByRole('switch', { name: 'Attach local ARE MCP (/mcp)' });
  await mcpSwitch.click();
  await waitForCall((c) => c.method === 'PATCH' && 'attach_mcp' in (c.body ?? {}));
  assert.deepEqual(
    calls.filter((c) => c.method === 'PATCH').at(-1)?.body,
    { attach_mcp: false },
  );

  // 3. The status-row toggle and the panel collapse button close/reopen it.
  const settingsToggle = sessionView.getByRole('button', { name: 'Toggle session settings' });
  assert.equal(await settingsToggle.getAttribute('aria-pressed'), 'true');
  // Ctrl+B keeps owning the navigation sidebar only; settings stay docked.
  await page.keyboard.press('Control+b');
  await navSidebar.waitFor({ state: 'detached' });
  await settingsSidebar.waitFor({ state: 'visible' });
  await page.keyboard.press('Control+b');
  await navSidebar.waitFor({ state: 'visible' });
  await settingsToggle.click();
  await settingsSidebar.waitFor({ state: 'detached' });
  assert.equal(await settingsToggle.getAttribute('aria-pressed'), 'false');
  await settingsToggle.click();
  await settingsSidebar.waitFor({ state: 'visible' });
  await settingsSidebar.getByRole('button', { name: 'Collapse session settings' }).click();
  await settingsSidebar.waitFor({ state: 'detached' });
  await settingsToggle.click();
  await settingsSidebar.waitFor({ state: 'visible' });

  // Large worktrees keep the list scrollable without mounting every row.
  bulkGitChanges = true;
  await gitTab.click();
  await gitPanel.getByTestId('acp-git-refresh').click();
  await row('untracked', 'bulk/file-0000.txt').waitFor();
  const untrackedSection = gitPanel.locator('[data-acp-git-section="untracked"]');
  assert.ok(await untrackedSection.getByTestId('source-control-entry').count() < 100);
  await untrackedSection.locator('[data-git-measure="body:untracked"]').evaluate(body => {
    const viewport = body.parentElement;
    viewport.scrollTop = viewport.scrollHeight;
  });
  await row('untracked', 'bulk/file-9499.txt').waitFor({ state: 'attached' });
  assert.ok(await untrackedSection.getByTestId('source-control-entry').count() < 100);
  bulkGitChanges = false;
  await gitPanel.getByTestId('acp-git-refresh').click();
  await untrackedRow.waitFor();

  // 4. Narrow split container: both sidebars auto-collapse into drawer mode;
  //    the settings drawer overlays without squishing the transcript.
  await page.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    // A second tab lets the split move the session into its own narrow pane.
    store.openEditor({ kind: 'acp' });
    const found = store.allGroups(store.getWorkbenchState().groups)
      .flatMap(([, g]) => g.editors)
      .find((e) => e.kind === 'acp-session');
    if (found) store.activateEditorById(found.id);
    store.splitEditor();
  });
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-acp-session="s1"]')?.closest('[data-sidebar-mode]');
    return el?.getAttribute('data-sidebar-mode') === 'drawer';
  });
  assert.equal(await page.locator('aside[data-container-sidebar]:visible').count(), 0, 'auto-collapsed on push -> drawer crossing');
  const contentWidthBefore = await sessionView.evaluate((el) => el.getBoundingClientRect().width);
  await settingsToggle.click();
  const drawer = page.locator('aside[data-container-sidebar][data-sidebar-side="right"][data-sidebar-mode="drawer"]:visible');
  await drawer.waitFor();
  const contentWidthAfter = await sessionView.evaluate((el) => el.getBoundingClientRect().width);
  assert.ok(Math.abs(contentWidthAfter - contentWidthBefore) <= 1, `drawer must not squish content (${contentWidthBefore} -> ${contentWidthAfter})`);
  await page.keyboard.press('Escape');
  await drawer.waitFor({ state: 'detached' });
  await page.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    store.closeSplit();
    const found = store.allGroups(store.getWorkbenchState().groups)
      .flatMap(([, g]) => g.editors)
      .find((e) => e.kind === 'acp-session');
    if (found) store.activateEditorById(found.id);
  });
  await page.waitForFunction(() => {
    const el = document.querySelector('[data-acp-session="s1"]')?.closest('[data-sidebar-mode]');
    return el?.getAttribute('data-sidebar-mode') === 'push';
  });

  // 5. The workspace tab keeps its overview inspector tab (workspace inspection).
  await page.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    store.openEditor({ kind: 'acp' });
  });
  // The split auto-collapsed this sidebar; reopen it like a user would.
  if ((await page.locator('[data-acp-sidebar-tab="overview"]:visible').count()) === 0) {
    await page.keyboard.press('Control+b');
  }
  await page.locator('[data-acp-sidebar-tab="overview"]:visible').waitFor();

  // 6. A session without a workspace still exposes every tab; Files and Git
  //    show an explicit empty state instead of leaving unresponsive tabs.
  await page.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    store.openEditor({ kind: 'acp-session', params: { sessionId: 's2' } });
  });
  await page.locator('[data-acp-session="s2"]').waitFor();
  const looseSidebar = page.locator('aside[data-container-sidebar][data-sidebar-side="right"]:visible');
  await looseSidebar.getByRole('tab', { name: 'Workspace files' }).click();
  await looseSidebar.locator('[role="tabpanel"]:visible').getByText('This session is not bound to a workspace, so there are no files to browse.').waitFor();
  await looseSidebar.getByRole('tab', { name: 'Git changes' }).click();
  await looseSidebar.locator('[role="tabpanel"]:visible').getByText('This session is not bound to a workspace, so there are no files to browse.').waitFor();

  assert.deepEqual(errors, [], `unexpected page errors: ${errors.join('; ')}`);
  console.log('PASS: acp-settings-sidebar.mjs');
} finally {
  if (browser) await browser.close();
  server.kill('SIGTERM');
}

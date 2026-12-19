// Run with npm run test:agent-trace. Install a browser with npx playwright install chromium,
// or set PDF_TEST_CHROMIUM to an existing Chromium executable.
// Covers the Trace-based rendering of reasoning, tool calls and tool results.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1426';
const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1426', '--strictPort', '--bypass-lock'], { stdio: ['ignore', 'pipe', 'pipe'] });
let output = '';
server.stdout.on('data', chunk => { output += chunk; });
server.stderr.on('data', chunk => { output += chunk; });
let browser;
try {
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 100) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'en-US' });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('dialog', dialog => dialog.accept());
  await page.addInitScript(() => localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha'])));

  await page.route(`${origin}/api/session`, route => route.fulfill({ json: {} }));
  await page.route('**/api/v1/events', () => new Promise(() => {}));
  await page.route('**/api/v1/state', route => route.fulfill({ json: {
    last_seq: 0,
    agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
    contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
    // collapse_*: false means thinking/tool rows start open once the Work container is opened.
    display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
  } }));
  await page.route('**/api/v1/agents/a1/sessions/s1/history', route => route.fulfill({ json: { messages: [
    { id: 'm0', role: 'user', content: [{ type: 'text', text: 'pure thinking prompt' }] },
    { id: 'm0a', role: 'assistant', content: [
      { type: 'thinking', thinking: 'standalone reasoning' },
      { type: 'text', text: 'standalone answer' },
    ] },
    { id: 'm1', role: 'user', content: [{ type: 'text', text: 'alpha prompt' }] },
    { id: 'm2', role: 'assistant', content: [
      { type: 'thinking', thinking: 'quiet reasoning' },
      { type: 'tool_use', name: 'list_dir', input: { path: '/tmp', opts: { depth: 2, all: true } } },
      { type: 'tool_result', content: 'a.txt\nb.txt' },
      { type: 'tool_result', content: { files: ['a.txt', 'b.txt'], count: 2 } },
      { type: 'tool_result', is_error: true, content: 'boom' },
      { type: 'text', text: 'alpha answer\n\n动量 $p = mv$ 守恒。\n\n$$\n\\hat{H}\\psi = E\\psi\n$$' },
    ] },
  ] } }));
  await page.route('**/api/v1/bib/**', route => route.fulfill({ json: { collections: [], articles: [], total: 0 } }));

  await page.goto(origin);
  await page.getByPlaceholder('Type a message…').waitFor({ state: 'visible' });
  await page.getByText('alpha answer').waitFor({ state: 'visible' });

  // Unified pipeline: the transcript renders KaTeX math exactly like the
  // wiki reading view (shared lib/markdown factory).
  const answer = page.locator('.md', { hasText: 'alpha answer' }).first();
  await answer.locator('.md-math:not(.md-math--display)').waitFor();
  assert.equal(await answer.locator('.md-math').count(), 2, 'inline + display math render in the transcript');

  // Pure thinking without tools stays inline as a standalone Trace (no Work container).
  await assert.doesNotReject(() => page.getByText('standalone reasoning').waitFor({ state: 'visible' }));

  // Tool calls + tool results (with interleaved thinking) collapse into one Work container by default.
  const work = page.locator('[data-agent-work]');
  assert.equal(await work.count(), 1, 'consecutive tool work must group into a single Work container');
  assert.equal(await work.getAttribute('data-work-state'), 'settled');

  const workTrigger = work.locator('[data-slot="work-trigger"]');
  assert.equal(await workTrigger.getAttribute('aria-expanded'), 'false', 'Work container starts collapsed by default');
  await assert.doesNotReject(() => workTrigger.getByText('Worked').waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => workTrigger.getByText(/Listed 1 directory/).waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => workTrigger.getByText(/1 failed/).waitFor({ state: 'visible' }));
  assert.equal(await work.locator('[data-slot="trace"]').count(), 0, 'collapsed Work container unmounts inner trace rows');
  assert.equal(await work.getByText('list_dir').count(), 0, 'tool calls are hidden while Work container is collapsed');

  // Expanding the Work container reveals the Trace with thinking, tool calls and tool results.
  await workTrigger.click();
  await page.waitForTimeout(260);
  assert.equal(await workTrigger.getAttribute('aria-expanded'), 'true', 'Work container expands on click');

  const trace = work.locator('[data-slot="trace"]');
  assert.equal(await trace.count(), 1, 'expanded Work container holds one Trace');

  const lines = trace.locator('[data-slot="trace-line"]');
  assert.equal(await lines.count(), 5, 'one line per thinking/tool item');
  await assert.doesNotReject(() => trace.getByText('Thought process').waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('list_dir').waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('Result').first().waitFor({ state: 'visible' }));

  // Rows are collapsible buttons; collapse_*: false starts them open inside the Work container.
  const expanded = await trace.locator('[data-slot="trace-collapsible-trigger"][aria-expanded="true"]').count();
  assert.equal(expanded, 5, 'thinking, tool call and all three result rows start open');

  // Tool call input renders as structured field rows, nested objects included.
  await assert.doesNotReject(() => trace.getByText('path', { exact: true }).waitFor({ state: 'visible' }));
  // '/tmp' matches twice: the collapsed-row summary and the expanded field leaf.
  await assert.doesNotReject(() => trace.getByText('/tmp', { exact: true }).first().waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('depth', { exact: true }).waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('true', { exact: true }).waitFor({ state: 'visible' }));

  // A JSON tool result renders its fields; the plain-text result stays raw.
  await assert.doesNotReject(() => trace.getByText('files', { exact: true }).waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('count', { exact: true }).waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => trace.getByText('b.txt').first().waitFor({ state: 'visible' }));

  // A failed result carries the error status on its line.
  const failedLine = trace.locator('[data-slot="trace-line"][data-status="error"]');
  assert.equal(await failedLine.count(), 1, 'exactly one failed tool result');
  await assert.doesNotReject(() => failedLine.getByText('Failed').waitFor({ state: 'visible' }));

  // Toggling collapses the inner detail and flips aria-expanded.
  await trace.getByText('Thought process').click();
  await page.waitForTimeout(260); // height transition
  const thinkingTrigger = trace.locator('[data-slot="trace-collapsible-trigger"]', { hasText: 'Thought process' });
  assert.equal(await thinkingTrigger.getAttribute('aria-expanded'), 'false', 'thinking row collapses on click');
  assert.equal(await trace.getByText('quiet reasoning').count(), 0, 'collapsed detail is unmounted');

  // Collapsing the Work container again hides all tool work cleanly.
  await workTrigger.click();
  await page.waitForTimeout(260);
  assert.equal(await workTrigger.getAttribute('aria-expanded'), 'false', 'Work container collapses again on click');
  assert.equal(await work.locator('[data-slot="trace"]').count(), 0, 're-collapsed Work container unmounts inner trace rows');

  // Verify Chinese multi-category Orca-style summary and all-succeeded state.
  const zhPage = await browser.newPage({ viewport: { width: 1440, height: 900 }, locale: 'zh-CN' });
  zhPage.on('pageerror', error => errors.push(error.message));
  await zhPage.addInitScript(() => localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha'])));
  await zhPage.route(`${origin}/api/session`, route => route.fulfill({ json: {} }));
  await zhPage.route('**/api/v1/events', () => new Promise(() => {}));
  await zhPage.route('**/api/v1/state', route => route.fulfill({ json: {
    last_seq: 0,
    agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
    contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
    display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
  } }));
  await zhPage.route('**/api/v1/agents/a1/sessions/s1/history', route => route.fulfill({ json: { messages: [
    { id: 'z1', role: 'user', content: [{ type: 'text', text: '测试多工具汇总' }] },
    { id: 'z2', role: 'assistant', content: [
      { type: 'tool_use', name: 'run_bash', input: { command: 'ls' } },
      { type: 'tool_result', content: 'ok' },
      { type: 'tool_use', name: 'run_bash', input: { command: 'pwd' } },
      { type: 'tool_result', content: '/tmp' },
      { type: 'tool_use', name: 'edit_file', input: { path: 'a.ts' } },
      { type: 'tool_result', content: 'edited' },
      { type: 'tool_use', name: 'spawn_agent', input: { name: 'helper' } },
      { type: 'tool_result', content: 'done' },
      { type: 'text', text: '全部完成。' },
    ] },
  ] } }));
  await zhPage.route('**/api/v1/bib/**', route => route.fulfill({ json: { collections: [], articles: [], total: 0 } }));

  await zhPage.goto(origin);
  await zhPage.getByText('全部完成。').waitFor({ state: 'visible' });
  const zhWork = zhPage.locator('[data-agent-work]');
  assert.equal(await zhWork.count(), 1);
  const zhTrigger = zhWork.locator('[data-slot="work-trigger"]');
  assert.equal(await zhTrigger.getAttribute('aria-expanded'), 'false', 'Chinese Work container starts collapsed');
  await assert.doesNotReject(() => zhTrigger.getByText('工作过程').waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => zhTrigger.getByText(/运行了 2 条命令、编辑了 1 个文件、运行了 1 个 agent/).waitFor({ state: 'visible' }));
  assert.equal(await zhTrigger.locator('[data-work-failed]').count(), 0, 'no failure badge when all tools succeed');
  await zhTrigger.click();
  for (const [name, icon] of [['run_bash', 'square-terminal'], ['edit_file', 'file-pen'], ['spawn_agent', 'bot']]) {
    await zhWork.locator('[data-slot="trace-line"]', { hasText: name })
      .locator(`svg.lucide-${icon}`).first().waitFor({ state: 'visible' });
  }
  await zhPage.close();

  // Verify optimized expanded tool payload rendering: full-width code block,
  // Raw/Formatted JSON toggle, meaningful key previews, and diff highlighting.
  const payloadPage = await browser.newPage({ viewport: { width: 520, height: 900 }, locale: 'en-US' });
  payloadPage.on('pageerror', error => errors.push(error.message));
  await payloadPage.addInitScript(() => localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha'])));
  await payloadPage.route(`${origin}/api/session`, route => route.fulfill({ json: {} }));
  await payloadPage.route('**/api/v1/events', () => new Promise(() => {}));
  await payloadPage.route('**/api/v1/state', route => route.fulfill({ json: {
    last_seq: 0,
    agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
    contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
    display_settings: { collapse_thinking: true, collapse_tool_calls: false, collapse_tool_results: false },
  } }));
  await payloadPage.route('**/api/v1/agents/a1/sessions/s1/history', route => route.fulfill({ json: { messages: [
    { id: 'p1', role: 'user', content: [{ type: 'text', text: 'Run execute and inspect diff' }] },
    { id: 'p2', role: 'assistant', content: [
      {
        type: 'tool_use',
        name: 'execute',
        input: {
          code: 'await (async () => {\n  const r1 = await search("mcp");\n  return { mcp: r1 };\n})()',
        },
      },
      {
        type: 'tool_result',
        content: {
          mcp: ['gateway_search', 'wiki_read'],
          knowledge: [{ id: 'k1', score: 0.94 }],
        },
      },
      {
        type: 'tool_result',
        content: '--- /tmp/a.R\n+++ /tmp/a.R\n@@ -1,1 +1,1 @@\n- alpha <- 0.05\n+ alpha <- 0.01',
      },
      { type: 'text', text: 'Payload checks ready.' },
    ] },
  ] } }));
  await payloadPage.route('**/api/v1/bib/**', route => route.fulfill({ json: { collections: [], articles: [], total: 0 } }));

  await payloadPage.goto(origin);
  await payloadPage.getByText('Payload checks ready.').waitFor({ state: 'visible' });
  await payloadPage.locator('[data-slot="work-trigger"]').click();
  await payloadPage.waitForTimeout(260);

  const payloadTrace = payloadPage.locator('[data-slot="trace"]');
  // Meaningful collapsed previews for code input and multi-field object result.
  await assert.doesNotReject(() => payloadTrace.getByText(/await \(async \(\) =>/).first().waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => payloadTrace.getByText('mcp (2) · knowledge (1)').waitFor({ state: 'visible' }));

  // Code payload occupies full card width (no squeezed fixed-width key column).
  const codeCard = payloadTrace.locator('[data-tool-payload]').first();
  const codePre = codeCard.locator('pre');
  const [cardBox, preBox] = await Promise.all([codeCard.boundingBox(), codePre.boundingBox()]);
  assert.ok(cardBox && preBox && preBox.width >= cardBox.width * 0.85, 'code block must use full payload card width');

  // Toggle between structured view and Raw JSON.
  await codeCard.getByRole('button', { name: 'JSON', exact: true }).click();
  await assert.doesNotReject(() => codeCard.getByText(/"code":/).waitFor({ state: 'visible' }));
  await codeCard.getByRole('button', { name: 'Formatted', exact: true }).click();
  await assert.doesNotReject(() => codeCard.getByText('code', { exact: true }).waitFor({ state: 'visible' }));

  // Multi-field object renders compact chips and nested object fields.
  await assert.doesNotReject(() => payloadTrace.getByText('gateway_search', { exact: true }).waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => payloadTrace.getByText('0.94', { exact: true }).waitFor({ state: 'visible' }));

  // Diff output renders via the dedicated diff viewer.
  await assert.doesNotReject(() => payloadTrace.locator('[data-tool-diff]').waitFor({ state: 'visible' }));
  await assert.doesNotReject(() => payloadTrace.locator('[data-tool-diff]').getByText('+ alpha <- 0.01').waitFor({ state: 'visible' }));

  await payloadPage.close();

  assert.deepEqual(errors, []);
  console.log('agent-trace: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
}

// Run with npm run test:composer-wikilinks.
// Covers wikilink live rendering & interactions in AgentComposer:
//   - `[[` and Chinese `【【` autocomplete inserts and immediately renders `.md-wikilink` chip
//   - `[[target]]` resolved vs missing chips, `[[target|display]]` alias rendering
//   - inline code & fenced code blocks keep `[[...]]` literal
//   - plain click expands chip to editable source with muted markers; blur/outside caret collapses it
//   - hover card preview on rendered chip
//   - Ctrl+Click opens linked wiki entry tab
//   - Ctrl+Enter sends exact raw `[[...]]` markdown and clears the composer
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14398;
const origin = 'http://127.0.0.1:1428';

const neuralEntry = {
  id: 'entry-neural',
  title: '神经网络',
  content: '# 神经网络\n\n多层感知机与反向传播原理。',
  alias: ['NeuralNet'],
  tags: ['AI', '基础'],
  ctime: 1760000000,
  mtime: 1760000100,
};

const transformerEntry = {
  id: 'entry-transformer',
  title: 'Transformer',
  content: '# Transformer\n\n自注意力机制架构。',
  alias: ['Attention'],
  tags: ['架构'],
  ctime: 1760000000,
  mtime: 1760000200,
};

const entries = [neuralEntry, transformerEntry];
const sentMessages = [];

const snapshot = {
  last_seq: 0,
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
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
      const matched = entries.filter((e) => e.title === title || e.alias.includes(title));
      return json({ entries: matched });
    }
    return json({ entries });
  }
  if (path === '/api/v1/wiki/search') {
    const q = (url.searchParams.get('q') ?? '').toLowerCase();
    const hits = entries
      .filter((e) => !q || e.title.toLowerCase().includes(q) || e.alias.some((a) => a.toLowerCase().includes(q)))
      .map((e) => ({ entry_id: e.id, title: e.title, score: 1 }));
    return json({ hits });
  }
  if (path.startsWith('/api/v1/wiki/entries/')) {
    const rest = path.slice('/api/v1/wiki/entries/'.length);
    const id = rest.split('/')[0];
    const entry = entries.find((e) => e.id === id);
    if (!entry) return json({ error: 'not found' }, 404);
    if (rest.endsWith('/cells')) return json({ entry_id: entry.id, cells: [], edges: [] });
    if (rest.endsWith('/backlinks')) return json({ entries: [] });
    if (rest.endsWith('/attachments')) return json({ attachments: [] });
    return json(entry);
  }

  if (path === '/api/v1/agents//root/alpha/messages' && req.method === 'POST') {
    let body = '';
    req.on('data', (chunk) => { body += chunk; });
    req.on('end', () => {
      sentMessages.push(JSON.parse(body));
      json({ ok: true }, 202);
    });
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
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));

  await page.goto(origin);
  const composer = page.getByPlaceholder('输入消息…');
  await composer.waitFor({ state: 'visible' });
  await page.waitForTimeout(200);

  // ── 0. Clicking the composer card focuses the editor with visible caret & focus ring ──
  const card = page.locator('.agent-composer-card');
  const unfocusedBorder = await card.evaluate((el) => getComputedStyle(el).borderColor);
  const cardBox = await card.boundingBox();
  await page.mouse.click(cardBox.x + 4, cardBox.y + 4);
  await page.waitForFunction(() => document.activeElement?.matches('[data-composer-input]') ?? false);
  const focusCheck = await page.evaluate(() => {
    const scroller = document.querySelector('.agent-composer-editor .cm-scroller');
    const cursor = document.querySelector('.agent-composer-editor .cm-cursor');
    const cardEl = document.querySelector('.agent-composer-card');
    return {
      scrollerLeft: scroller?.getBoundingClientRect().left ?? 0,
      cursorLeft: cursor?.getBoundingClientRect().left ?? 0,
      cursorWidth: cursor?.getBoundingClientRect().width ?? 0,
      cardBorder: cardEl ? getComputedStyle(cardEl).borderColor : '',
    };
  });
  assert.ok(focusCheck.cursorWidth >= 1.5, 'focused composer must display a crisp caret');
  assert.ok(focusCheck.cursorLeft >= focusCheck.scrollerLeft, 'caret at col 0 must not be clipped by scroller');
  assert.notEqual(focusCheck.cardBorder, unfocusedBorder, 'focused composer card must update border color');

  // ── 1. `[[` autocomplete inserts and immediately renders a resolved chip ──
  await composer.pressSequentially('请对比 [[神经');
  const menu = page.getByTestId('composer-wikilink-menu');
  await menu.waitFor({ state: 'visible' });
  await menu.locator('[data-wikilink-option="神经网络"]').waitFor({ state: 'visible' });
  await page.keyboard.press('Enter');
  await menu.waitFor({ state: 'detached' });

  const neuralChip = composer.locator('[data-wikilink="神经网络"].md-wikilink--resolved').first();
  await neuralChip.waitFor({ state: 'visible' });
  assert.equal(await neuralChip.textContent(), '神经网络');

  // ── 2. Chinese IME `【【` converts to `[[` and completes to a rendered chip ──
  await composer.pressSequentially(' 与 【【Trans');
  await menu.waitFor({ state: 'visible' });
  await menu.locator('[data-wikilink-option="Transformer"]').click();
  await menu.waitFor({ state: 'detached' });

  const transformerChip = composer.locator('[data-wikilink="Transformer"].md-wikilink--resolved');
  await transformerChip.waitFor({ state: 'visible' });
  assert.equal(await transformerChip.textContent(), 'Transformer');

  // ── 3. Aliased wikilink, missing wikilink, and inline code protection ──
  await composer.pressSequentially('，别名 [[神经网络|深度学习]]、未建 [[不存在词条]] 和 `[[代码字面量]]`');

  const aliasChip = composer.locator('[data-wikilink="神经网络"]').filter({ hasText: '深度学习' });
  await aliasChip.waitFor({ state: 'visible' });
  const missingChip = composer.locator('[data-wikilink="不存在词条"].md-wikilink--missing');
  await missingChip.waitFor({ state: 'visible' });
  assert.equal(
    await composer.locator('[data-wikilink="代码字面量"]').count(),
    0,
    'inline code must keep [[...]] literal',
  );

  // ── 4. Plain click expands chip to editable source with muted markers ──
  await aliasChip.click();
  await composer.locator('.cm-md-wikilink-source').first().waitFor({ state: 'visible' });
  assert.ok(await composer.locator('.cm-md-marker').count() >= 3, 'brackets and pipe render as muted markers');
  // Move caret to end of document -> collapses back into rendered chip.
  await page.keyboard.press('End');
  await aliasChip.waitFor({ state: 'visible' });

  // ── 5. Hovering a rendered chip opens the rich wiki hover preview card ──
  await neuralChip.hover();
  const hoverCard = page.getByRole('dialog', { name: '词条预览 神经网络' });
  await hoverCard.waitFor({ state: 'visible' });
  await hoverCard.getByText('多层感知机与反向传播原理').waitFor({ state: 'visible' });
  await page.mouse.move(10, 10);
  await hoverCard.waitFor({ state: 'detached' });

  // ── 6. Sending via Ctrl+Enter delivers raw `[[...]]` markdown and clears input ──
  await composer.click();
  await page.keyboard.press('End');
  await page.keyboard.press('Control+Enter');
  await page.waitForFunction(
    () => document.querySelector('[data-composer-input]')?.getAttribute('data-composer-value') === '',
  );
  assert.equal(sentMessages.length, 1);
  assert.equal(
    sentMessages[0].text,
    '请对比 [[神经网络]] 与 [[Transformer]]，别名 [[神经网络|深度学习]]、未建 [[不存在词条]] 和 `[[代码字面量]]`',
  );

  // ── 7. Ctrl+Click on a rendered chip opens the linked wiki entry tab ──
  await composer.fill('打开 [[Transformer]] 查看');
  await transformerChip.waitFor({ state: 'visible' });
  await transformerChip.click({ modifiers: ['Control'] });
  await page.locator('[data-editor-group] [role="tab"]').filter({ hasText: 'Transformer' }).waitFor({ state: 'visible' });

  assert.deepEqual(errors, []);
  console.log('composer-wikilinks: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

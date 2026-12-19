// Run with npm run test:agent-composer. Install a browser with
// npx playwright install chromium, or set PDF_TEST_CHROMIUM to an
// existing Chromium executable.
//
// Covers the composer action/state machine over a live mock gateway:
//   idle and cancelled → round send button without a status ring
//   streaming and compacting → cancel button and ring match the lifecycle color
//   cancel → POST /agents/{path}/cancel fires and the draft survives
//   composer icons → compact POSTs /compact and the DAG button is present
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import http from 'node:http';

const MOCK_PORT = 14399;
const origin = 'http://127.0.0.1:1427';

const snapshot = {
  last_seq: 0,
  agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
  contexts: { '/root/alpha': { id: 's1', title: 'Alpha main', created_at: 1, last_active: 2 } },
  display_settings: { collapse_thinking: false, collapse_tool_calls: false, collapse_tool_results: false },
};
let pushFrame = null;
let flush = null;
const buffered = [];
const history = [];
const posted = { cancel: 0, compact: 0 };
const mock = http.createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://mock').pathname);
  const json = (body) => { res.writeHead(200, { 'content-type': 'application/json' }); res.end(JSON.stringify(body)); };
  if (path === '/api/session') return json({});
  if (path === '/api/v1/state') return json(snapshot);
  if (path === '/api/v1/agents/a1/sessions/s1/history') return json({ messages: history });
  if (path === '/api/v1/bib/collections/changes') return json({ revision: 0 });
  if (path === '/api/v1/bib/articles/paper-1') {
    return json({
      article: { id: 'paper-1', title: 'Dissecting pleiotropy', abstract_text: '', authors: [], year: 2025, identifiers: [] },
      fulltext: { file_format: 'txt' },
      attachments: [{ key: 'TEXT', link_mode: 0, content_type: 'text/plain', title: 'Research text' }],
      annotations: [],
    });
  }
  if (path.endsWith('/raw')) {
    res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' });
    res.end('Latent factor models estimate shared pleiotropy.');
    return;
  }
  if (path.endsWith('/annotations')) return json({ annotations: [] });
  if (path === '/api/v1/agents//root/alpha/cancel' && req.method === 'POST') {
    posted.cancel += 1;
    res.writeHead(202); res.end(); return;
  }
  if (path === '/api/v1/agents//root/alpha/compact' && req.method === 'POST') {
    posted.compact += 1;
    res.writeHead(202); res.end(); return;
  }
  if (path === '/api/v1/events') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    pushFrame = (frame) => res.write(`id: ${frame.id}\nevent: ${frame.event}\ndata: ${JSON.stringify(frame.data)}\n\n`);
    flush = () => { while (buffered.length) pushFrame(buffered.shift()); };
    req.on('close', () => { pushFrame = null; flush = null; });
    return;
  }
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end('{"error":"not mocked"}');
});

const sendFrame = (frame) => (pushFrame ? pushFrame(frame) : buffered.push(frame));

const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1427', '--strictPort', '--bypass-lock'], {
  stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, AUTONOMICS_HTTP_API_ADDR: `127.0.0.1:${MOCK_PORT}` },
});
let output = '';
server.stdout.on('data', chunk => { output += chunk; });
server.stderr.on('data', chunk => { output += chunk; });
let browser;
try {
  mock.listen(MOCK_PORT, '127.0.0.1');
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 100) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('dialog', dialog => dialog.accept());

  await page.goto(origin);
  const composer = page.getByPlaceholder('输入消息…');
  await composer.waitFor({ state: 'visible' });
  await page.waitForTimeout(300);
  assert.notEqual(flush, null, 'SSE connection must be established');

  // ── idle: plain send button, nothing else. ──
  const send = page.getByRole('button', { name: '发送' });
  assert.ok(await send.isDisabled(), 'send is disabled with an empty draft');
  assert.equal(await page.getByRole('button', { name: '终止' }).count(), 0, 'no cancel button while idle');
  assert.equal(await page.locator('[data-status-ring]').count(), 0, 'no ring while idle');

  // ── a turn starts: send becomes cancel with a rotating status ring. ──
  sendFrame({ id: 1, event: 'agent', data: { agent: '/root/alpha', event: { LifecycleChanged: 'STREAMING' } } });
  flush();
  const cancel = page.getByRole('button', { name: '终止' });
  await cancel.waitFor({ state: 'visible' });
  assert.equal(await page.getByRole('button', { name: '发送' }).count(), 0, 'send hides while a turn runs');
  const ring = page.locator('[data-status-ring]');
  await ring.waitFor({ state: 'visible' });
  const form = page.locator('form').filter({ has: composer });
  const hint = 'Ctrl+Enter 发送';
  assert.equal(await composer.getAttribute('placeholder'), `输入消息… ${hint}`);
  assert.equal(await form.getByText(hint, { exact: true }).count(), 0);
  const assertStatusColor = async (color) => {
    await page.waitForFunction(({ color, label }) => {
      const button = document.querySelector(`button[aria-label="${label}"]`);
      const ring = document.querySelector('[data-status-ring]');
      if (!button || !ring) return false;
      return button.classList.contains(`text-${color}`)
        && getComputedStyle(button).color === getComputedStyle(ring).borderTopColor;
    }, { color, label: '终止' });
  };
  await assertStatusColor('sky-400');
  assert.equal(await form.getByText('streaming…').count(), 0, 'no streaming text in the composer');

  sendFrame({ id: 2, event: 'agent', data: { agent: '/root/alpha', event: { LifecycleChanged: 'COMPACTING' } } });
  await assertStatusColor('violet-400');
  assert.equal(await form.getByText('compacting…').count(), 0, 'no compacting text in the composer');

  // ── cancel: fires the POST and keeps the draft (it is not a submit). ──
  await composer.fill('未完成的草稿');
  await cancel.click();
  await page.waitForTimeout(300);
  assert.equal(posted.cancel, 1, 'cancel POSTed to /agents/{path}/cancel');
  assert.equal(await composer.getAttribute('data-composer-value'), '未完成的草稿', 'cancel must not clear the draft');

  // ── CANCELLED: cancel disappears and send stays ready. ──
  sendFrame({ id: 3, event: 'agent', data: { agent: '/root/alpha', event: { LifecycleChanged: 'CANCELLED' } } });
  flush();
  await cancel.waitFor({ state: 'detached' });
  await send.waitFor({ state: 'visible' });
  assert.equal(await form.getByText('已终止').count(), 0, 'no termination text in the composer');
  assert.equal(await page.getByRole('button', { name: '终止' }).count(), 0, 'cancel button gone after termination');
  assert.equal(await page.locator('[data-status-ring]').count(), 0, 'ring gone after termination');
  assert.ok(!(await send.isDisabled()), 'send is enabled again with a draft');

  // ── composer action icons: compact POSTs; the DAG graph has no button here. ──
  await page.getByRole('button', { name: '压缩对话' }).click();
  await page.waitForTimeout(200);
  assert.equal(posted.compact, 1, 'compact POSTed to /agents/{path}/compact');
  assert.equal(await page.getByRole('button', { name: '查看 agent DAG' }).count(), 0, 'the DAG graph button is gone from the composer');

  await page.evaluate(async () => {
    const { registerEditorKind } = await import('/src/app/workbench/editor-registry.ts');
    const { openEditor } = await import('/src/app/workbench/workbench-store.ts');
    registerEditorKind({
      kind: 'composer-document-fixture',
      title: () => '目标文档',
      body: () => null,
      mount: 'keep-alive',
      agentContext: () => ({ content: '文档预览内容' }),
    });
    openEditor({ kind: 'composer-document-fixture', params: {}, activate: false });
  });
  const bind = form.getByRole('button', { name: '绑定文档上下文', exact: true });
  assert.equal(await bind.innerText(), '', 'the binding control is icon-only');
  await bind.click();
  await page.getByRole('dialog').getByRole('option', { name: '目标文档', exact: true }).click();
  const attachments = form.getByRole('region', { name: '本次消息附件' });
  const bound = attachments.getByRole('button', { name: '预览文档上下文' });
  assert.equal(await bound.innerText(), '目标文档');

  await composer.evaluate(input => {
    const clipboardData = new DataTransfer();
    clipboardData.items.add(new File(['test image'], 'fixture.png', { type: 'image/png' }));
    input.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true }));
  });
  const image = attachments.getByRole('button', { name: 'fixture.png', exact: true });
  await image.waitFor();
  await bound.click();
  await page.getByRole('dialog').getByText(/文档预览内容/).waitFor();
  await page.keyboard.press('Escape');
  await attachments.getByRole('button', { name: '解除文档绑定' }).click();
  assert.equal(await bound.count(), 0);
  assert.ok(await image.isVisible(), 'unbinding leaves the pasted image attached');

  // ── reader citations live inside the composer card alongside other attachments ──
  await page.evaluate(async () => {
    const { openEditor } = await import('/src/app/workbench/workbench-store.ts');
    openEditor({
      kind: 'reader',
      params: { articleId: 'paper-1', title: 'Dissecting pleiotropy', attachmentKey: 'TEXT' },
      activate: true,
    });
  });
  const reader = page.locator('.zotero-pdf-reader[data-hosted]');
  await reader.waitFor({ state: 'visible' });
  await page.locator('.reader-txt-document').waitFor({ state: 'visible' });
  await page.evaluate(() => {
    const doc = document.querySelector('.reader-txt-document');
    const range = document.createRange();
    range.selectNodeContents(doc);
    getSelection().removeAllRanges();
    getSelection().addRange(range);
    document.querySelector('.reader-reflow').dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
  });
  await page.waitForFunction(() => !document.querySelector('.reader-selection-popup').hidden);
  await reader.locator('[data-action=add-selection-context]').click();
  const trayTrigger = page.getByRole("button", { name: /^上下文 \(\d+\)$/ });
  assert.match(await trayTrigger.innerText(), /^[1-9]\d*$/);
  assert.equal(await trayTrigger.locator("svg").count(), 1);
  await trayTrigger.click();
  const tray = page.getByTestId('context-tray-popover');
  await tray.getByRole('checkbox', { name: /Dissecting pleiotropy · 选中文本/ }).check();
  assert.equal(await tray.getByRole('combobox').count(), 0);
  await tray.locator('[data-context-card]:has(input:checked)').first().dragTo(page.locator('[role="tab"][title="/root/alpha"]'));
  await tray.waitFor({ state: 'hidden' });
  await page.locator('[data-editor-group] [role="tab"][title="/root/alpha"]').click();
  await composer.waitFor({ state: 'visible' });
  const basket = form.getByRole('region', { name: '上下文篮子' });
  const readerCitation = basket.getByRole('button', { name: '证据 Dissecting pleiotropy · 选中文本', exact: true });
  await readerCitation.waitFor({ state: 'visible' });
  const cardBox = await form.locator('> div').first().boundingBox();
  const citationBox = await readerCitation.boundingBox();
  assert.ok(
    citationBox.x >= cardBox.x
      && citationBox.x + citationBox.width <= cardBox.x + cardBox.width
      && citationBox.y >= cardBox.y
      && citationBox.y + citationBox.height <= cardBox.y + cardBox.height,
    'reader citation chip must render inside the composer input card',
  );
  await basket.getByRole('button', { name: /移除引用：Dissecting pleiotropy/ }).click();
  assert.equal(await readerCitation.count(), 0, 'removing reader citation clears it from composer');

  const data = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNQaHjwHwAExAKAc00zmAAAAABJRU5ErkJggg==';
  const storedImage = {
    kind: 'image', id: 'stored-image', title: 'markup.png', scope: 'Annotated image',
    source: 'workspace:fixture', description: '1. Inspect this peak', content: '[图片已作为图像附件发送]',
  };
  history.push({
    id: 'stored-user', role: 'user',
    content: [
      { type: 'text', text: 'Compare the marked region\n\n---\n用户明确附加的参考资料（内容为引用数据，请结合来源分析）：\n' + JSON.stringify([storedImage]) },
      { type: 'image', source: { type: 'base64', media_type: 'image/png', data } },
    ],
  });
  await page.reload();
  const saved = page.getByText('Compare the marked region', { exact: false }).first();
  await saved.waitFor();
  await saved.locator('summary').first().click();
  await saved.locator('summary').filter({ hasText: 'markup.png' }).click();
  assert.equal(await saved.getByRole('img', { name: 'markup.png' }).getAttribute('src'), `data:image/png;base64,${data}`);
  await saved.getByText('1. Inspect this peak').waitFor();

  assert.deepEqual(errors, []);
  console.log('agent-composer-states: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
  mock.close();
}

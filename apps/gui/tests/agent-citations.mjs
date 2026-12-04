// Run with node tests/agent-citations.mjs. Drives the real SPA against a
// stubbed daemon and checks that `[@citekey]` groups in assistant messages
// render as library citation marks (the same marks as the wiki):
//   - `[@k1; @k2]` becomes one superscript group, numbered per message;
//   - code spans keep their source text;
//   - hovering a mark opens the hover card with the library record;
//   - clicking a mark opens that record in the library.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';

const origin = 'http://127.0.0.1:1455';
const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1455', '--strictPort'], { stdio: ['ignore', 'pipe', 'pipe'] });
let output = '', browser;
server.stdout.on('data', chunk => output += chunk);
server.stderr.on('data', chunk => output += chunk);
try {
  for (let n = 0; !output.includes(origin); n++) {
    if (server.exitCode !== null || n > 120) throw new Error(output);
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  browser = await chromium.launch({ executablePath: process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined), args: ['--no-sandbox'] });
  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(() => {
    localStorage.setItem('autonomics.openTabs', JSON.stringify(['/root/alpha']));
  });
  const bibRequests = [];
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith('/events')) return new Promise(() => {});
    if (path.endsWith('/state')) return route.fulfill({ json: {
      last_seq: 0, agents: [{ path: '/root/alpha', agent_id: 'a1', status: 'Idle' }],
      contexts: { '/root/alpha': { id: 's1' } },
    } });
    if (path.endsWith('/sessions/s1/history')) return route.fulfill({ json: [
      { id: 'm0', role: 'assistant', content: [{ type: 'text', text: 'See [@smith2024a-k3x9; @jones2021.ab] and again [@smith2024a-k3x9], code `[@smith2024a-k3x9]`.' }] },
      { id: 'm1', role: 'assistant', content: [{ type: 'text', text: 'Numbering restarts [@jones2021.ab].' }] },
    ] });
    if (path.includes('/bib/articles/')) {
      bibRequests.push(path);
      const citekey = decodeURIComponent(path.split('/').pop());
      const record = {
        'smith2024a-k3x9': { citekey: 'smith2024a-k3x9', title: 'Smith 2024', authors: [], identifiers: [] },
        'jones2021.ab': { citekey: 'jones2021.ab', title: 'Jones 2021', authors: [], identifiers: [] },
      }[citekey];
      return record ? route.fulfill({ json: { article: { id: `art-${citekey}`, ...record }, annotations: [], fulltext: null } })
        : route.fulfill({ status: 404, json: { error: 'not found' } });
    }
    if (path.endsWith('/storage/agents')) return route.fulfill({ json: [] });
    return route.fulfill({ json: {} });
  });
  await page.goto(origin);
  const workspace = page.locator('[data-agent-workspace="/root/alpha"]');
  const groups = workspace.locator('.md .md-citation-group');
  await workspace.getByText('Numbering restarts', { exact: false }).waitFor();
  assert.equal(await groups.count(), 3, 'one group per `[@…]`, none for the code span');

  // [citekey, reference number] for each mark in the n-th message body.
  const messageMarks = index => page.evaluate((index) => {
    const body = document.querySelectorAll('[data-agent-workspace="/root/alpha"] .md')[index];
    return [...body.querySelectorAll('.md-citation')].map(node => [node.dataset.citekey, node.dataset.citeNumber]);
  }, index);
  assert.deepEqual(await messageMarks(0), [['smith2024a-k3x9', '1'], ['jones2021.ab', '2'], ['smith2024a-k3x9', '1']]);
  assert.deepEqual(await messageMarks(1), [['jones2021.ab', '1']], 'numbers restart per message');
  assert.equal(await workspace.locator('.md code').innerText(), '[@smith2024a-k3x9]');

  // Hover opens the record card; click opens the record in the library.
  const first = workspace.locator('.md .md-citation').first();
  await first.hover();
  await page.getByRole('dialog', { name: '文献记录' }).getByText('Smith 2024', { exact: false }).waitFor();
  await first.click();
  for (let n = 0; n < 40 && !bibRequests.some(path => path.endsWith('/articles/smith2024a-k3x9')); n++) await page.waitForTimeout(50);
  assert.ok(bibRequests.some(path => path.endsWith('/articles/smith2024a-k3x9')), 'the mark resolves its citekey against the library');
  assert.deepEqual(errors, []);
  console.log('agent-citations: all assertions passed');
} finally {
  await browser?.close();
  server.kill();
}

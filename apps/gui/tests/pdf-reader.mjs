// Run with npm run test:pdf. Install a browser with npx playwright install chromium,
// or set PDF_TEST_CHROMIUM to an existing Chromium executable.
import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync } from 'node:fs';

function fixture(rotation) {
  const stream = 'BT /F1 20 Tf 1 0 0 1 82 700 Tm (Alignment regression test) Tj ET';
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    `<< /Type /Page /Parent 2 0 R /MediaBox [10 20 622 812] /Rotate ${rotation} /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`,
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += `${index + 1} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const xref = pdf.length;
  pdf += 'xref\n0 6\n0000000000 65535 f \n';
  pdf += offsets.map(offset => `${String(offset).padStart(10, '0')} 00000 n \n`).join('');
  pdf += `trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF`;
  return Buffer.from(pdf);
}

const origin = 'http://127.0.0.1:1421';
const server = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1', '--port', '1421', '--strictPort', '--bypass-lock'], { stdio: ['ignore', 'pipe', 'pipe'] });
let output = '';
server.stdout.on('data', chunk => { output += chunk; });
server.stderr.on('data', chunk => { output += chunk; });
let browser;
try {
  for (let attempt = 0; ; attempt++) {
    if (server.exitCode !== null || attempt > 600) throw new Error(`Vite failed: ${output}`);
    if (output.includes(origin)) break;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const executablePath = process.env.PDF_TEST_CHROMIUM || (existsSync('/usr/bin/chromium') ? '/usr/bin/chromium' : undefined);
  browser = await chromium.launch({ executablePath, args: ['--no-sandbox'] });
  for (const dpr of [1, 1.5, 2]) {
    for (const rotation of [0, 90, 180, 270]) {
      // With the sidebar closed these widths produce exactly 100% fit width.
      const pageWidth = rotation % 180 ? 792 : 612;
      const viewportWidth = pageWidth + (pageWidth + 24 <= 768 ? 24 : 48);
      const page = await browser.newPage({ viewport: { width: viewportWidth, height: 1100 }, deviceScaleFactor: dpr });
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      let annotations = [];
      await page.route(`${origin}/`, route => route.fulfill({ contentType: 'text/html', body: '<html lang="zh-CN"><body></body></html>' }));
      await page.route('**/api/v1/**', async route => {
        const request = route.request();
        if (request.url().endsWith('/fulltext/raw')) return route.fulfill({ contentType: 'application/pdf', body: fixture(rotation) });
        if (request.method() === 'POST') {
          const annotation = { ...request.postDataJSON(), id: String(annotations.length) };
          annotations.push(annotation);
          return route.fulfill({ status: 201, json: { annotation } });
        }
        await route.fulfill({ json: { annotations } });
      });
      await page.goto(origin);
      await page.evaluate(async () => {
        localStorage.setItem('autonomics.pdf.sidebarOpen', '0');
        await import('/src/app.css');
        // These isolated fixtures bypass Vite's HTML transform.
        const { default: RefreshRuntime } = await import('/@react-refresh');
        RefreshRuntime.injectIntoGlobalHook(window);
        window.$RefreshReg$ = () => {};
        window.$RefreshSig$ = () => type => type;
        window.__vite_plugin_react_preamble_installed__ = true;
        const { openPdfReader } = await import('/src/features/reader/pdf-reader.ts');
        await openPdfReader({ articleId: 'regression', title: 'Alignment regression' });
      });
      const ready = () => page.waitForFunction(() => document.querySelector('.reader-text-layer span') && !document.querySelector('.reader-page-wrapper.rendering'));
      await ready();
      // Allow the initial ResizeObserver notification to settle.
      await page.waitForTimeout(200);
      await ready();
      assert.equal(await page.locator('[data-output=zoom]').textContent(), '100%');
      for (const zoomed of [false, true]) {
        if (zoomed) {
          await page.locator('[data-action=zoom-in]').evaluate(button => button.click());
          await ready();
        }
        const geometry = await page.evaluate(() => {
          const layer = document.querySelector('.reader-text-layer');
          const wrapper = layer.parentElement;
          const span = layer.querySelector('span');
          const range = document.createRange();
          range.selectNodeContents(span.firstChild);
          getSelection().removeAllRanges();
          getSelection().addRange(range);
          const rect = range.getBoundingClientRect();
          const origin = wrapper.getBoundingClientRect();
          wrapper.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
          // Measure painted pixels independently of the text layer.
          const canvas = wrapper.querySelector('canvas');
          const pixels = canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
          let left = canvas.width, top = canvas.height, right = 0, bottom = 0;
          for (let y = 0; y < canvas.height; y++) for (let x = 0; x < canvas.width; x++) {
            const index = (y * canvas.width + x) * 4;
            if (pixels[index] < 100 && pixels[index + 1] < 100 && pixels[index + 2] < 100) {
              left = Math.min(left, x); top = Math.min(top, y);
              right = Math.max(right, x + 1); bottom = Math.max(bottom, y + 1);
            }
          }
          return {
            span: span.outerHTML,
            selection: { left: rect.left - origin.left, top: rect.top - origin.top, width: rect.width, height: rect.height },
            ink: { width: (right - left) * origin.width / canvas.width, height: (bottom - top) * origin.height / canvas.height },
          };
        });
        const axis = rotation % 180 ? 'height' : 'width';
        assert.ok(Math.abs(geometry.selection[axis] - geometry.ink[axis]) < 5,
          `Glyph/selection mismatch DPR=${dpr} rotation=${rotation}: ${JSON.stringify(geometry)}`);
        await page.waitForFunction(() => !document.querySelector('.reader-selection-popup').hidden);
        const annotationId = annotations.length;
        await page.locator('[data-color]').first().evaluate(button => button.click());
        await page.waitForFunction(count => document.querySelectorAll(`[data-annotation-id="${count}"]`).length > 0, annotationId);
        const highlight = await page.evaluate(() => {
          const nodes = [...document.querySelectorAll('.reader-annotation')];
          const latest = nodes.at(-1).dataset.annotationId;
          const rects = nodes.filter(node => node.dataset.annotationId === latest).map(node => node.getBoundingClientRect());
          const origin = document.querySelector('.reader-page-wrapper').getBoundingClientRect();
          const left = Math.min(...rects.map(rect => rect.left));
          const top = Math.min(...rects.map(rect => rect.top));
          return { left: left - origin.left, top: top - origin.top, width: Math.max(...rects.map(rect => rect.right)) - left, height: Math.max(...rects.map(rect => rect.bottom)) - top };
        });
        for (const key of ['left', 'top', 'width', 'height']) assert.ok(Math.abs(highlight[key] - geometry.selection[key]) < 1,
          `Highlight mismatch DPR=${dpr} rotation=${rotation} ${key}`);
      }
      await page.evaluate(() => { for (let index = 0; index < 8; index++) document.querySelector('[data-action=zoom-in]').click(); });
      await ready();
      assert.equal(await page.locator('.reader-text-layer span').count(), 1, 'Stale text layers after rapid zoom');
      assert.ok(!(await page.locator('[data-output=status]').textContent()).includes('failed'));
      if (dpr === 1 && rotation === 0) {
        for (const width of [320, 375, 430, 768]) {
          await page.setViewportSize({ width, height: 800 });
          await page.locator('[data-action=fit-width]').evaluate(button => button.click());
          await page.waitForTimeout(250);
          await ready();
          const fits = await page.evaluate(() => {
            const area = document.querySelector('.reader-page-area');
            const wrapper = document.querySelector('.reader-page-wrapper').getBoundingClientRect();
            const bounds = area.getBoundingClientRect();
            return area.scrollWidth <= area.clientWidth + 1
              && wrapper.left >= bounds.left && wrapper.right <= bounds.right + 1
              && document.documentElement.scrollWidth <= innerWidth;
          });
          assert.ok(fits, `Fit width overflows at mobile width ${width}`);
        }
        await page.setViewportSize({ width: viewportWidth, height: 1100 });
        await page.evaluate(async () => {
          const host = document.createElement('div'); host.id = 'reader-host';
          Object.assign(host.style, { position: 'relative', width: '500px', height: '600px' }); document.body.append(host);
          const { openPdfReader } = await import('/src/features/reader/pdf-reader.ts');
          await openPdfReader({ articleId: 'regression', title: 'Hosted PDF', host, onReference: reference => { window.readerReference = reference; } });
        });
        await ready();
        const hosted = page.locator('.zotero-pdf-reader[data-hosted]');
        const bounds = await hosted.boundingBox(), hostBounds = await page.locator('#reader-host').boundingBox();
        assert.ok(Math.abs(bounds.width - hostBounds.width) < 1 && Math.abs(bounds.height - hostBounds.height) < 1);
        assert.equal(await hosted.getAttribute('role'), 'region'); assert.equal(await hosted.getAttribute('aria-modal'), null);
        await page.evaluate(() => {
          const span = document.querySelector('.reader-text-layer span'); const range = document.createRange(); range.selectNodeContents(span);
          getSelection().removeAllRanges(); getSelection().addRange(range);
          document.querySelector('.reader-page-wrapper').dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
        });
        await page.waitForFunction(() => !document.querySelector('.reader-selection-popup').hidden);
        await hosted.locator('[data-action=add-selection-context]').evaluate(button => button.click());
        const reference = await page.evaluate(() => window.readerReference);
        assert.equal(reference.page, 1); assert.equal(reference.text, 'Alignment regression test');
      }
      assert.deepEqual(errors, []);
      await page.close();
      console.log(`PASS DPR=${dpr}, rotation=${rotation}: 100%, zoom, glyph bounds, highlights, rapid zoom`);
    }
  }
  const workbenchPage = await browser.newPage({ viewport: { width: 375, height: 812 } });
  await workbenchPage.route('**/api/session', route => route.fulfill({ json: {} }));
  await workbenchPage.route('**/api/v1/**', route => {
    const url = route.request().url();
    if (url.endsWith('/events')) return new Promise(() => {});
    if (url.endsWith('/state')) return route.fulfill({ json: {
      last_seq: 0, agents: [], contexts: {}, display_settings: {},
    } });
    if (url.endsWith('/acp/usage')) return route.fulfill({ json: {
      providers: {}, credentials: {}, refreshing: false,
      preferences: { pinned_providers: [], enabled_providers: [], status_bar_windows: {}, status_bar_mode: 'selected' },
    } });
    if (url.endsWith('/fulltext/raw')) return route.fulfill({ contentType: 'application/pdf', body: fixture(0) });
    return route.fulfill({ json: { annotations: [], articles: [], collections: [], total: 0 } });
  });
  await workbenchPage.goto(origin);
  await workbenchPage.locator('[data-workbench]').waitFor();
  await workbenchPage.evaluate(async () => {
    localStorage.setItem('autonomics.pdf.sidebarOpen', '0');
    const { openEditor } = await import('/src/app/workbench/workbench-store.ts');
    openEditor({ kind: 'reader', params: { articleId: 'mobile-regression', title: 'Very long PDF document title '.repeat(12) }, activate: true });
  });
  await workbenchPage.locator('[data-reader-host] .reader-text-layer span').waitFor();
  for (const width of [320, 375, 430, 768]) {
    await workbenchPage.setViewportSize({ width, height: 812 });
    await workbenchPage.waitForTimeout(300);
    for (const action of ['fit-width', 'zoom-in', 'sidebar']) {
      await workbenchPage.locator(`[data-reader-host] [data-action="${action}"]`).evaluate(button => button.click());
      await workbenchPage.waitForTimeout(250);
      const bounds = await workbenchPage.evaluate(() => ({
        document: document.documentElement.scrollWidth,
        workbench: document.querySelector('[data-workbench]').getBoundingClientRect().width,
        host: document.querySelector('[data-reader-host]').getBoundingClientRect().right,
      }));
      assert.ok(bounds.document <= width && bounds.workbench <= width && bounds.host <= width + 1,
        `PDF expands workbench at ${width}px after ${action}: ${JSON.stringify(bounds)}`);
    }
  }
  await workbenchPage.setViewportSize({ width: 1280, height: 900 });
  const firstReader = workbenchPage.locator('[data-reader-host="mobile-regression"]');
  const sidebar = firstReader.locator('.reader-sidebar-shell');
  if (await firstReader.locator('.zotero-pdf-reader').evaluate(reader => reader.classList.contains('sidebar-closed'))) {
    await firstReader.locator('[data-action="sidebar"]').evaluate(button => button.click());
  }
  await sidebar.waitFor({ state: 'visible' });
  assert.equal(await firstReader.locator('.reader-status').isVisible(), false);
  await sidebar.locator('.reader-rail-button[data-pane="search"]').evaluate(button => button.click());
  assert.equal(await sidebar.locator('[data-pane="search"].reader-sidebar-pane').isVisible(), true);
  const readerId = await workbenchPage.evaluate(async () => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    const { activeEditorContext } = await import('/src/app/workbench/active-editor-context.ts');
    const id = activeEditorContext(store.getWorkbenchState()).editor.id;
    store.openEditor({ kind: 'reader', params: { articleId: 'second-reader', title: 'Second reader' }, activate: true });
    return id;
  });
  const secondReader = workbenchPage.locator('[data-reader-host="second-reader"]');
  await secondReader.locator('.reader-text-layer span').waitFor();
  assert.equal(await secondReader.locator('.reader-sidebar-shell').count(), 1);
  assert.equal(await sidebar.isVisible(), false);
  assert.equal(await sidebar.count(), 1);
  await workbenchPage.evaluate(async id => {
    const store = await import('/src/app/workbench/workbench-store.ts');
    store.activateEditorById(id);
  }, readerId);
  await sidebar.locator('[data-pane="search"].reader-sidebar-pane').waitFor({ state: 'visible' });
  assert.equal(await sidebar.count(), 1);
  await workbenchPage.close();
  console.log('PASS mobile PDF inside workbench: fit, zoom, sidebar, long title');
} finally {
  await browser?.close();
  server.kill();
  if (server.exitCode === null) await once(server, 'exit');
}

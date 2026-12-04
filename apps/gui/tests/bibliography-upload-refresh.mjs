import { chromium } from 'playwright';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, writeFileSync, unlinkSync } from 'node:fs';

// Regression test: a record opened through an internal `bib://` link jump,
// then given an attachment, must show the new attachment in the inline strip
// under the selected row without a manual reload.
//
// Runs against the real daemon through the Vite dev proxy: a temporary record
// is created per entry mode and deleted afterwards, so index timing and
// attachment summaries are the daemon's own rather than a mock's.
const origin='http://127.0.0.1:1428';
const daemon=`http://${process.env.AUTONOMICS_HTTP_API_ADDR ?? '127.0.0.1:8765'}`;
const server=spawn(process.execPath,['node_modules/vite/bin/vite.js','--host','127.0.0.1','--port','1428','--strictPort'],{stdio:['ignore','pipe','pipe']});
let output='';server.stdout.on('data',value=>output+=value);server.stderr.on('data',value=>output+=value);
let browser;
const file='/tmp/bib-upload-refresh-probe.txt';
const api=async(method,path,body)=>{const response=await fetch(daemon+'/api/v1'+path,{method,headers:body===undefined?{}:{'Content-Type':'application/json'},body:body===undefined?undefined:JSON.stringify(body)});const text=await response.text();if(!response.ok)throw new Error(`${method} ${path} -> ${response.status} ${text}`);return text?JSON.parse(text):null;};
try {
  for(let n=0;!output.includes(origin);n++){if(server.exitCode!==null||n>100)throw new Error(output);await new Promise(resolve=>setTimeout(resolve,50));}
  browser=await chromium.launch({executablePath:process.env.PDF_TEST_CHROMIUM||['/usr/bin/chromium','/opt/google/chrome/chrome'].find(existsSync),args:['--no-sandbox']});
  writeFileSync(file,'probe attachment for the upload refresh regression\n');
  // Each case: how the record is reached before uploading.
  for(const entry of ['row-click','deep-link']) {
    const title=`__upload_refresh_probe__ ${entry} ${Date.now()}`;
    const created=await api('POST','/bib/articles',{title,authors:[],identifiers:[],year:2026});
    const id=created.article.id;
    try {
      const page=await browser.newPage({viewport:{width:1440,height:1000}});
      const calls=[],errors=[];
      page.on('pageerror',error=>errors.push(error.message));
      page.on('response',response=>{const url=new URL(response.url());if(url.pathname.startsWith('/api/v1/bib/'))calls.push(`${response.request().method()} ${url.pathname.replace(/^\/api\/v1/,'')} -> ${response.status()}`);});
      await page.route(new RegExp('^'+origin.replaceAll('.','\\.')+'/?(?:\\?.*)?$'),route=>route.fulfill({contentType:'text/html',body:'<html><body></body></html>'}));
      await page.goto(origin);
      await page.evaluate(async focusArticleId=>{
        await import('/src/app.css');const {default:Refresh}=await import('/@react-refresh');Refresh.injectIntoGlobalHook(window);window.$RefreshReg$=()=>{};window.$RefreshSig$=()=>type=>type;window.__vite_plugin_react_preamble_installed__=true;
        const {mountBibliography}=await import('/tests/bibliography-menu-mount.tsx');mountBibliography(document.body,{focusArticleId,focusNonce:focusArticleId?1:undefined});
      },entry==='deep-link'?id:undefined);
      const strip=()=>page.locator(`[data-article-id="${id}"]`);
      // The row-click case needs the record in the unfiltered list first.
      if(entry==='row-click') {
        await page.getByRole('textbox',{name:'Search bibliography'}).fill(title.split(' ').slice(-2)[0]);
        await page.getByRole('textbox',{name:'Search bibliography'}).press('Enter');
        await page.getByRole('button',{name:new RegExp(title.replace(/[.*+?^${}()|[\]\\]/g,'\\$&'))}).first().click();
      }
      await strip().getByText('No attachments').waitFor({timeout:15000});

      const [chooser]=await Promise.all([page.waitForEvent('filechooser'),page.getByRole('button',{name:'Upload attachment',exact:true}).first().click()]);
      await chooser.setFiles(file);
      // Definite end-of-upload signal: the POST has answered and the upload
      // buttons have re-enabled.
      await page.waitForResponse(response=>response.url().includes(`/articles/${id}/attachments`)&&response.request().method()==='POST',{timeout:20000});
      await page.waitForFunction(()=>{const button=[...document.querySelectorAll('button')].find(node=>node.getAttribute('aria-label')==='Upload attachment');return button&&!button.disabled;},null,{timeout:15000});
      await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))));
      await page.screenshot({path:`/tmp/bib-upload-${entry}.png`});
      const result={
        emptyState:await strip().getByText('No attachments').count(),
        uploadedInStrip:await strip().getByText(/bib-upload-refresh-probe\.txt/).count(),
        selectedRow:await page.locator('[data-article-id].bg-accent').count(),
        errors,
      };
      console.log(entry,JSON.stringify(result));
      console.log(entry,'requests:',calls.filter(line=>/articles\/[^/]+$|attachments/.test(line)).join(' | '));
      assert.deepEqual(result.emptyState,0,'inline strip drops the empty state');
      assert.deepEqual(result.uploadedInStrip,1,'inline attachment strip shows the uploaded file');
      assert.deepEqual(errors,[]);
      await page.close();
    } finally {await api('DELETE',`/bib/articles/${id}`).catch(()=>{});}
  }
  console.log('attachment upload refresh passed (real daemon)');
} finally {await browser?.close();server.kill('SIGTERM');await once(server,'exit').catch(()=>{});try{unlinkSync(file);}catch{}}

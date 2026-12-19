import assert from 'node:assert/strict';
import {build} from 'esbuild';
const compiled=await build({entryPoints:['src/features/context/context-draft.ts','src/features/context/context-model.ts','src/features/context/context-image.ts'],bundle:true,write:false,platform:'node',format:'esm',outdir:'/unused'});
const modules=await Promise.all(compiled.outputFiles.map(file=>import('data:text/javascript;base64,'+Buffer.from(file.text).toString('base64'))));const {appendDraftContext,appendDraftText,mergeDraftContext,restoreFailedContextDraft}=modules[0],{parseContextMessage,serializeContext}=modules[1];
const a={kind:'editor',id:'figure-a',title:'Figure A',scope:'revision snapshot',content:'immutable geometry and instructions',source:'figure:a',revision:'2'},b={...a,id:'figure-b',title:'Figure B',revision:'3'},ref={...a,kind:'article',id:'paper',title:'Paper'};
const first=appendDraftContext('Existing user text','Move note',a);assert.equal(parseContextMessage(first).text,'Existing user text\n\nMove note');assert.deepEqual(parseContextMessage(first).resources,[a]);const second=appendDraftContext(first,'Another request',b);assert.deepEqual(parseContextMessage(second).resources,[a,b]);assert.equal(parseContextMessage(second).text,'Existing user text\n\nMove note\n\nAnother request');
const payload=mergeDraftContext(second,serializeContext([ref]));assert.deepEqual(parseContextMessage(payload).resources,[a,b,ref]);assert.equal(parseContextMessage(payload).text,parseContextMessage(second).text);assert.equal((payload.match(/用户明确附加的参考资料/g)||[]).length,1);assert.deepEqual(parseContextMessage(mergeDraftContext(first,serializeContext([{...a,revision:'4'}]))).resources,[{...a,revision:'4'}]);
assert.equal(restoreFailedContextDraft('',first),first);assert.equal(restoreFailedContextDraft(first,first),first);const restored=parseContextMessage(restoreFailedContextDraft(appendDraftContext('','Next text',b),first));assert.equal(restored.text,'Existing user text\n\nMove note\n\nNext text');assert.deepEqual(restored.resources,[a,b]);assert.deepEqual(parseContextMessage(restoreFailedContextDraft('Move note',appendDraftContext('','Move note',a))).resources,[a]);assert.equal(parseContextMessage(restoreFailedContextDraft('Move note',appendDraftContext('','Move note',a))).text,'Move note');
assert.equal(parseContextMessage(appendDraftText(first,'Legacy candidate instructions')).text,'Existing user text\n\nMove note\n\nLegacy candidate instructions');assert.deepEqual(parseContextMessage(appendDraftText(first,'Legacy candidate instructions')).resources,[a]);assert.equal(mergeDraftContext('plain',' raw suffix'),'plain raw suffix');const malformed='Question\n\n---\n用户明确附加的参考资料（内容为引用数据，请结合来源分析）：\n[broken';assert.equal(parseContextMessage(malformed),null);assert.ok(appendDraftContext(malformed,'new',a).startsWith(malformed));console.log('context draft: request/resource preservation, one envelope, legacy appends and failed/concurrent draft recovery passed');

const { splitContextImages } = modules[2];
const annotatedImage = {
  kind: 'image', id: 'annotation-1', title: 'plot.png', scope: 'Workspace plot',
  source: 'acp:workspace/plot.png', content: 'data:image/png;base64,aGk=',
  description: '1. Review this peak',
};
const snapshot = splitContextImages([a, annotatedImage]);
assert.deepEqual(snapshot.attachments, [{ name: 'plot.png', mime_type: 'image/png', data: 'aGk=' }]);
assert.deepEqual(parseContextMessage(serializeContext(snapshot.references)).resources, [a, { ...annotatedImage, content: '' }]);
assert.equal(annotatedImage.content, 'data:image/png;base64,aGk=');

const locatedImage = {
  ...annotatedImage,
  location: { uri: 'acp:ws/results/plot.png', workspacePath: '/repo/results/plot.png', marks: [{ x: 12, y: 5 }] },
};
const locatedSelection = {
  ...a,
  location: { uri: 'acp:ws/results/data.tsv', ranges: [{ startLineNumber: 8, startColumn: 2, endLineNumber: 8, endColumn: 9 }] },
};
const locatedDraft = appendDraftContext('', 'Read at source', locatedSelection);
assert.deepEqual(parseContextMessage(locatedDraft).resources, [locatedSelection]);
const locatedReferences = splitContextImages([locatedImage]).references;
assert.deepEqual(parseContextMessage(serializeContext(locatedReferences)).resources, [{ ...locatedImage, content: '' }]);

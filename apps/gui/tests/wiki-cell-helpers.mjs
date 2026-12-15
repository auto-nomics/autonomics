import assert from 'node:assert/strict';

/**
 * Shared pieces for driving a wiki entry as cells. An entry starts without
 * cells — its whole body is one Markdown cell — until the first save.
 */

/** The text a cell adds to the entry body. */
const cellText = cell => {
  if (cell.kind === 'plan') return cell.body.steps.map(step => `- [ ] ${step.title}`).join('\n');
  if (cell.kind === 'image') return cell.body?.attachment_id ? `![${cell.body.filename}](wiki-attach://${cell.body.entry_id}/${cell.body.attachment_id})` : '';
  if (cell.kind === 'demo') return cell.body?.attachment_id ? ['```wiki-demo', `wiki-demo://${cell.body.entry_id}/${cell.body.attachment_id}`, `title ${cell.body.filename.replace(/\.tsx$/, '')}`, '```'].join('\n') : '';
  if (cell.kind === 'quiz') return cell.body?.question ?? cell.body?.mainQuestion ?? '';
  return String(cell.body);
};

/**
 * Answer a `/entries/<id>/cells` request for `entry`. Returns `true` when it
 * did, so a route handler can try it before its other rules.
 */
export async function cellsRoute(entry, route) {
  const request = route.request();
  const path = new URL(request.url()).pathname;
  if (!path.endsWith(`/entries/${entry.id}/cells`)) return false;
  if (request.method() === 'PUT') {
    const body = request.postDataJSON();
    if (body.mtime !== entry.mtime) {
      await route.fulfill({ status: 409, json: { error: 'stale mtime' } });
      return true;
    }
    entry.cells = body.cells.map((cell, index) => ({
      id: cell.id || `cell-${index}-${Math.random().toString(36).slice(2, 8)}`, position: index, kind: cell.kind, body: cell.body,
      stored: Boolean(cell.stored),
      ...(cell.layout ? { layout: cell.layout } : {}),
    }));
    entry.mtime += 1;
    entry.content = entry.cells.filter(cell => !cell.stored).map(cell => cellText(cell).trim()).join('\n\n');
  }
  const cells = entry.cells ?? [{ id: '', position: 0, kind: 'md', body: entry.content }];
  await route.fulfill({ json: { id: entry.id, mtime: entry.mtime, cells } });
  return true;
}

/** The pane's Markdown cell. */
export const mdCell = pane => pane.locator('[data-cell-kind="md"]').first();

/** Open the pane's Markdown cell in its editor. */
export async function openCellEditor(pane) {
  const cell = mdCell(pane);
  await cell.waitFor();
  const label = cell.locator('.wiki-canvas-node-label');
  if (await label.count()) {
    await label.dblclick({ force: true });
  } else {
    await cell.getByRole('button', { name: '编辑', exact: true }).click();
  }
  await pane.locator('.wiki-md-editor').waitFor();
}

/** Save the open cell and wait for the editor to close. */
export async function saveCell(pane) {
  const canvasSave = pane.locator('button[title="保存 (Shift+Enter)"]');
  if (await canvasSave.count()) {
    await canvasSave.click();
  } else {
    await pane.getByRole('button', { name: '保存 cell', exact: true }).click();
  }
  await pane.locator('.wiki-md-editor').waitFor({ state: 'detached' });
}

/** The Markdown currently being edited for an entry; `undefined` when no cell is open. */
export const cellDraft = (page, entryId) => page.evaluate(
  async id => (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(id), entryId);

/**
 * The editor has one icon control for its two modes, live render and
 * source. Turn it until `target`
 * (the mode's Chinese name) is the mode in use; the control itself has no text.
 */
const MODES = { '实时渲染': 'ir', '源码': 'sv' };
export async function switchMode(pane, target) {
  const wanted = MODES[target];
  assert.ok(wanted, `unknown editing mode ${target}`);
  const toggle = () => pane.getByRole('button', { name: 'Wiki 编辑方式', exact: true });
  for (let turn = 0; turn < 2; turn++) {
    const before = await toggle().getAttribute('data-wiki-mode');
    if (before === wanted) return;
    await toggle().click();
    // The control shows the mode in use only once the editor has switched.
    const deadline = Date.now() + 10_000;
    while ((await toggle().getAttribute('data-wiki-mode')) === before) {
      if (Date.now() > deadline) throw new Error(`the editor did not leave ${before}`);
      await new Promise(resolve => setTimeout(resolve, 50));
    }
  }
  assert.equal(await toggle().getAttribute('data-wiki-mode'), wanted, 'the editor reached the requested mode');
}

/** The mode the editor control currently shows. */
export const shownMode = async pane => (await pane.getByRole('button', { name: 'Wiki 编辑方式', exact: true }).getAttribute('data-wiki-mode'));
export { assert };

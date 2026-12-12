import assert from 'node:assert/strict';

/**
 * Shared pieces for driving a wiki entry as cells. An entry starts without
 * cells — its whole body is one Markdown cell — until the first save.
 */

/** The text a cell adds to the entry body. */
const cellText = cell => {
  if (cell.kind === 'plan') return cell.body.steps.map(step => `- [ ] ${step.title}`).join('\n');
  if (cell.kind === 'image') return `![${cell.body.filename}](wiki-attach://${cell.body.entry_id}/${cell.body.attachment_id})`;
  if (cell.kind === 'demo') return ['```wiki-demo', `wiki-demo://${cell.body.entry_id}/${cell.body.attachment_id}`, `title ${cell.body.filename.replace(/\.tsx$/, '')}`, '```'].join('\n');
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
  await mdCell(pane).getByRole('button', { name: '编辑', exact: true }).click();
  await pane.locator('.wiki-vditor').waitFor();
}

/** Save the open cell and wait for the editor to close. */
export async function saveCell(pane) {
  await pane.getByRole('button', { name: '保存 cell', exact: true }).click();
  await pane.locator('.wiki-vditor').waitFor({ state: 'detached' });
}

/** The Markdown currently being edited for an entry; `undefined` when no cell is open. */
export const cellDraft = (page, entryId) => page.evaluate(
  async id => (await import('/src/features/wiki/cell-draft.ts')).getCellDraft(id), entryId);

/** The first split-mode column: the source textarea. */
export const sourceColumn = pane => pane.locator('.vditor-sv');
export const previewColumn = pane => pane.locator('.vditor-preview');
export { assert };

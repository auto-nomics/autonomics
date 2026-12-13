/**
 * Scrollbar-gutter synchronizer adapted from Orca's command-palette-gutter.ts.
 * Measures the CommandList's scrollbar width and mirrors it into
 * `--palette-scrollbar-gutter` on the input wrapper, filter chips bar, and
 * footer so every right edge stays aligned when the list overflows.
 */

const gutterByDialog = new WeakMap<HTMLElement, number>();

export function syncCommandPaletteGutterTarget(element: HTMLElement | null): void {
  if (!element) return;
  const dialog = element.closest<HTMLElement>('[data-slot="dialog-content"]');
  const gutter = dialog ? (gutterByDialog.get(dialog) ?? 0) : 0;
  if (gutter > 0) {
    element.style.setProperty("--palette-scrollbar-gutter", `${gutter}px`);
  }
}

export function observeCommandPaletteScrollbarGutter(list: HTMLDivElement): (() => void) | null {
  const dialog = list.closest<HTMLElement>('[data-slot="dialog-content"]');
  if (!dialog) return null;

  const inputWrapper = dialog.querySelector<HTMLElement>("[data-cmdk-input-wrapper]");
  const footer = dialog.querySelector<HTMLElement>('[data-slot="palette-footer"]');
  let lastGutter = 0;
  gutterByDialog.set(dialog, 0);

  const syncGutter = (): void => {
    const gutter = Math.max(0, list.offsetWidth - list.clientWidth);
    if (gutter === lastGutter) return;
    lastGutter = gutter;
    gutterByDialog.set(dialog, gutter);
    const value = `${gutter}px`;
    inputWrapper?.style.setProperty("--palette-scrollbar-gutter", value);
    dialog
      .querySelector<HTMLElement>('[data-slot="palette-filter-chips"]')
      ?.style.setProperty("--palette-scrollbar-gutter", value);
    footer?.style.setProperty("--palette-scrollbar-gutter", value);
  };

  syncGutter();
  const observer = new ResizeObserver(syncGutter);
  observer.observe(list);
  return () => {
    observer.disconnect();
    gutterByDialog.delete(dialog);
  };
}

import { lazy, Suspense, useLayoutEffect, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { WikiDemoBlock } from "./demo-attachment";
const WikiExcalidrawBlock = lazy(() => import("./excalidraw-cell").then(module => ({ default: module.WikiExcalidrawBlock })));

const codeSelector = 'pre > code[class~="language-wiki-demo" i], pre > code[class~="language-wiki-excalidraw" i]';

type MountedBlock = { host: HTMLElement; source: string; drawing: boolean; key: number; wasHidden: HTMLElement["hidden"] };

export function WikiVisualBlocks({ root }: {
  root: RefObject<HTMLElement | null>;
}) {
  const [blocks, setBlocks] = useState<MountedBlock[]>([]);

  useLayoutEffect(() => {
    const container = root.current;
    if (!container) return;
    const mounts = new Map<HTMLElement, MountedBlock>();
    let key = 0;
    const detach = (pre: HTMLElement, mount: MountedBlock) => {
      pre.hidden = mount.wasHidden;
      mount.host.remove();
    };
    const update = () => {
      const next = new Map<HTMLElement, MountedBlock>();
      for (const code of container.querySelectorAll(codeSelector)) {
        const pre = code.parentElement!;
        const source = code.textContent ?? "";
        const drawing = code.classList.contains("language-wiki-excalidraw");
        const previous = mounts.get(pre);
        if (previous && previous.host.previousSibling === pre) {
          next.set(pre, source === previous.source && drawing === previous.drawing ? previous : { ...previous, source, drawing });
          continue;
        }
        if (previous) detach(pre, previous);
        const host = document.createElement("div");
        host.dataset.wikiVisualMount = "";
        host.className = "my-3";
        pre.after(host);
        const wasHidden = pre.hidden;
        pre.hidden = true;
        next.set(pre, { host, source, drawing, key: ++key, wasHidden });
      }
      const previous = Array.from(mounts.values());
      const current = Array.from(next.values());
      if (previous.length === current.length && previous.every((mount, index) => mount === current[index])) return;
      for (const [pre, mount] of mounts) {
        if (!next.has(pre)) detach(pre, mount);
      }
      mounts.clear();
      for (const [pre, mount] of next) mounts.set(pre, mount);
      setBlocks(current);
    };
    // Both Markdown renderers may replace their HTML. Detect new source
    // blocks while leaving DOM updates inside mounted React widgets alone.
    const observer = new MutationObserver(records => {
      if (records.some(({ target }) => {
        const element = target instanceof Element ? target : target.parentElement;
        return !element?.closest("[data-wiki-visual-mount]");
      })) update();
    });
    observer.observe(container, { childList: true, subtree: true, characterData: true });
    update();
    return () => {
      observer.disconnect();
      for (const [pre, mount] of mounts) detach(pre, mount);
    };
  }, [root]);

  return blocks.map(({ host, source, drawing, key }) => createPortal(
    drawing ? <Suspense><WikiExcalidrawBlock source={source} /></Suspense> : <WikiDemoBlock source={source} />, host, key));
}

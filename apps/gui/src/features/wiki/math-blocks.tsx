import { useLayoutEffect, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { MathVisualizationBlock } from "@/features/agent/math-visualization/view";
import { WikiDemoBlock } from "./demo-attachment";

const codeSelector = 'pre > code:is([class~="language-mathviz" i], [class~="language-wiki-demo" i])';

type MountedBlock = { host: HTMLElement; source: string; demo: boolean; key: number; wasHidden: boolean };

export function WikiVisualBlocks({ root, splitPreview = false }: {
  root: RefObject<HTMLElement | null>;
  splitPreview?: boolean;
}) {
  const [blocks, setBlocks] = useState<MountedBlock[]>([]);

  useLayoutEffect(() => {
    const container = splitPreview ? root.current?.querySelector(".vditor-preview") : root.current;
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
        const demo = code.matches('[class~="language-wiki-demo" i]');
        const previous = mounts.get(pre);
        if (previous && previous.host.previousSibling === pre) {
          next.set(pre, source === previous.source && demo === previous.demo ? previous : { ...previous, source, demo });
          continue;
        }
        if (previous) detach(pre, previous);
        const host = document.createElement("div");
        host.dataset.wikiVisualMount = "";
        host.className = "my-3";
        pre.after(host);
        const wasHidden = pre.hidden;
        pre.hidden = true;
        next.set(pre, { host, source, demo, key: ++key, wasHidden });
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
  }, [root, splitPreview]);

  return blocks.map(({ host, source, demo, key }) => createPortal(
    demo ? <WikiDemoBlock source={source} /> : <MathVisualizationBlock source={source} />, host, key,
  ));
}

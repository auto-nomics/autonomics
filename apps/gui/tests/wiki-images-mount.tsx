import { createRoot } from "react-dom/client";
import { WikiEntrySurface } from "../src/features/wiki/wiki-editor";
import { Toaster } from "sonner";
let root: ReturnType<typeof createRoot> | undefined;
export function unmount() { root?.unmount(); }
/** Mount one entry, or the same entry side by side when `split` is set. */
export function mount(entryId: string, split = false) {
  function Surface({ pane }: { pane: string }) {
    return <div data-wiki-pane={pane} style={{ flex: 1, minWidth: 0, display: "flex" }}><WikiEntrySurface entryId={entryId} onNavigate={() => {}} /></div>;
  }
  root = createRoot(document.body);
  root.render(<div style={{ height: "100vh", display: "flex" }}><Surface pane="first" />{split && <Surface pane="second" />}<Toaster /></div>);
}

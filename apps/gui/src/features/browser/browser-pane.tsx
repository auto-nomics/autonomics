import { useCallback, useEffect, useRef, useState } from "react";
import { ArrowLeft, ArrowRight, RotateCw, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { clearSelectionAssistant, openSelectionAssistant, selectionResource } from "@/features/context";

type BrowserState = {
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  error: string;
  sharedAgent: string | null;
};

type Bounds = { x: number; y: number; width: number; height: number };
type Action = "state" | "go" | "back" | "forward" | "reload" | "share" | "close";
type PagePoint = { selector: string; childNodeIndex: number | null; offset: number };
type PageSelection = {
  text: string;
  title: string;
  pageUrl: string;
  frameUrl: string;
  start: PagePoint;
  end: PagePoint;
  anchor: { x: number; y: number; height: number } | null;
  preview: string | null;
};

declare global {
  interface Window {
    autonomicsBrowser?: {
      setBounds(bounds: Bounds | null): void;
      command(action: Action, address?: string | null): Promise<BrowserState>;
      subscribe(listener: (state: BrowserState) => void): () => void;
      selection(): Promise<PageSelection | null>;
      onOpen(listener: () => void): () => void;
      onSelectionOpened(listener: (selection: PageSelection) => void): () => void;
    };
  }
}

export function BrowserPane({ activeAgent, sessions }: {
  activeAgent: string;
  sessions: { id: string; label: string }[];
}) {
  const { t } = useTranslation("context");
  const [recipient, setRecipient] = useState("");
  const target = sessions.some(({ id }) => recipient === `acp:${id}`) ? recipient : activeAgent;
  const recipientItems = [
    { value: "", label: activeAgent || "Autonomics Agent" },
    ...sessions.map(({ id, label }) => ({ value: `acp:${id}`, label: `${label} (ACP)` })),
  ];
  const bridge = window.autonomicsBrowser;
  const viewport = useRef<HTMLDivElement>(null);
  const askButton = useRef<HTMLButtonElement>(null);
  const [state, setState] = useState<BrowserState>();
  const [address, setAddress] = useState("");
  const [commandError, setCommandError] = useState("");
  const [readingSelection, setReadingSelection] = useState(false);
  const [selectionPreview, setSelectionPreview] = useState<{ url: string; src: string } | null>(null);
  const url = state?.url;

  const openPageSelection = useCallback((selection: PageSelection) => {
    const owner = viewport.current;
    if (!owner?.getClientRects().length) return;
    setSelectionPreview(selection.preview ? { url: selection.pageUrl, src: selection.preview } : null);
    openSelectionAssistant({
      owner,
      hasToolbar: true,
      resource: selectionResource({
        title: selection.title || selection.pageUrl,
        source: selection.frameUrl,
        location: { uri: selection.frameUrl, pageUrl: selection.pageUrl, start: selection.start, end: selection.end },
      }, selection.text),
      anchor: compact => {
        const toolbar = askButton.current?.getBoundingClientRect();
        if (compact && toolbar) return new DOMRect(toolbar.left, toolbar.top - 7, 1, 1);
        const rect = owner.getBoundingClientRect();
        const point = selection.anchor;
        return new DOMRect(rect.left + (point?.x ?? 10), rect.top + (point?.y ?? 10), 1, point?.height ?? 1);
      },
    });
  }, []);

  useEffect(() => {
    const owner = viewport.current;
    const unsubscribe = bridge?.onSelectionOpened(openPageSelection);
    return () => {
      unsubscribe?.();
      if (owner) clearSelectionAssistant(owner);
    };
  }, [bridge, openPageSelection]);

  useEffect(() => {
    if (!bridge) return;
    let active = true;
    const update = (next: BrowserState) => { if (active) setState(next); };
    const unsubscribe = bridge.subscribe(update);
    void bridge.command("state").then(update, (error: Error) => {
      if (active) setCommandError(error.message);
    });
    return () => {
      active = false;
      unsubscribe();
    };
  }, [bridge]);

  useEffect(() => { if (url !== undefined) setAddress(url); }, [url]);

  useEffect(() => {
    if (!bridge || !url || !viewport.current) return;
    const element = viewport.current;
    let frame = 0;
    let previous = "";
    const sync = () => {
      const rect = element.getBoundingClientRect();
      const x = Math.ceil(Math.max(0, rect.left));
      const y = Math.ceil(Math.max(0, rect.top));
      const width = Math.floor(Math.min(innerWidth, rect.right)) - x;
      const height = Math.floor(Math.min(innerHeight, rect.bottom)) - y;
      // Native child views sit above the DOM. Hide the guest when an overlay
      // such as the command palette covers its viewport.
      const covered = [...document.querySelectorAll<HTMLElement>('[data-selection-assistant="popup"]')].some(popup => {
        if (!popup.getClientRects().length || getComputedStyle(popup).visibility !== "visible") return false;
        const overlay = popup.getBoundingClientRect();
        return overlay.left < x + width && overlay.right > x && overlay.top < y + height && overlay.bottom > y;
      });
      element.toggleAttribute("data-selection-preview", covered);
      const visible = width > 0 && height > 0 && !covered
        && document.elementFromPoint(x + width / 2, y + height / 2) === element;
      const bounds = visible ? { x, y, width, height } : null;
      const signature = JSON.stringify(bounds);
      if (signature !== previous) {
        bridge.setBounds(bounds);
        previous = signature;
      }
      frame = requestAnimationFrame(sync);
    };
    sync();
    return () => {
      cancelAnimationFrame(frame);
      bridge.setBounds(null);
    };
  }, [bridge, url]);

  function run(action: Action, target?: string | null) {
    setCommandError("");
    void bridge?.command(action, target).then(setState, (error: Error) => setCommandError(error.message));
  }

  async function ask() {
    if (!bridge || readingSelection) return;
    setReadingSelection(true);
    setCommandError("");
    try {
      const selection = await bridge.selection();
      if (selection) openPageSelection(selection);
      else setCommandError(t("assistant.selectPageText"));
    } finally {
      setReadingSelection(false);
    }
  }

  if (!bridge) return <p className="p-4 text-sm">The browser preview is available in the Electron desktop shell.</p>;

  const error = state?.error || commandError;
  return (
    <section className="flex h-full min-h-0 flex-col bg-background" aria-label="Browser">
      <form
        className="tab-header flex items-center gap-2 border-b px-2"
        onSubmit={(event) => {
          event.preventDefault();
          const input = address.trim();
          if (input) run("go", /^[a-z][a-z\d+.-]*:(?!\d)/i.test(input) ? input : `https://${input}`);
        }}
      >
        <button type="button" aria-label="Back" disabled={!state?.canGoBack} onClick={() => run("back")} className="p-1 disabled:opacity-40"><ArrowLeft size={16} /></button>
        <button type="button" aria-label="Forward" disabled={!state?.canGoForward} onClick={() => run("forward")} className="p-1 disabled:opacity-40"><ArrowRight size={16} /></button>
        <button type="button" aria-label="Reload" disabled={!url} onClick={() => run("reload")} className="p-1 disabled:opacity-40"><RotateCw size={16} /></button>
        <input aria-label="Address" autoFocus value={address} onChange={(event) => setAddress(event.target.value)}
          placeholder="https://example.com" className="min-w-0 flex-1 rounded border bg-muted px-2 py-1 text-sm" />
        <button type="submit" className="px-2 text-sm">Go</button>
      </form>
      <div className="flex items-center justify-end gap-2 border-b px-3 py-1 text-xs">
        <button ref={askButton} type="button" data-selection-assistant-trigger
          className="mr-auto inline-flex items-center gap-1 rounded border px-2 py-1 disabled:opacity-40"
          disabled={!url || readingSelection} onClick={() => void ask().catch(error => setCommandError(String(error)))}>
          <Sparkles size={13} aria-hidden />{t("assistant.askPage")}
        </button>
        <span>{state?.sharedAgent ? `Shared with ${sessions.find(({ id }) => state.sharedAgent === `acp:${id}`)?.label ?? state.sharedAgent}` : "Agent access off"}</span>
        {state?.sharedAgent ? (
          <button type="button" className="rounded border px-2 py-1" onClick={() => run("share", null)}>Stop sharing</button>
        ) : (
          <>
            {sessions.length > 0 && (
              <Select items={recipientItems} value={target === activeAgent ? "" : target}
                onValueChange={(value) => setRecipient(value ?? "")}>
                <SelectTrigger aria-label="Share recipient" size="sm" className="text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {recipientItems.map((item) => <SelectItem key={item.value} value={item.value}>{item.label}</SelectItem>)}
                </SelectContent>
              </Select>
            )}
            <button type="button" className="rounded border px-2 py-1 disabled:opacity-40" disabled={!url || !target}
              onClick={() => run("share", target)}>{target === activeAgent ? `Share with ${activeAgent || "Agent"}` : "Share with ACP session"}</button>
          </>
        )}
      </div>
      {state?.loading && <p role="status" className="px-3 py-1 text-xs text-muted-foreground">Loading…</p>}
      {error && <p role="alert" className="px-3 py-1 text-xs text-destructive">{error}</p>}
      <div ref={viewport} className="group relative min-h-0 flex-1 overflow-hidden" aria-label={state?.title || "Web page"}>
        {selectionPreview?.url === url && selectionPreview && <img
          src={selectionPreview.src} alt="" aria-hidden
          className="pointer-events-none absolute inset-0 hidden size-full select-none object-fill group-data-[selection-preview]:block" />}
      </div>
    </section>
  );
}

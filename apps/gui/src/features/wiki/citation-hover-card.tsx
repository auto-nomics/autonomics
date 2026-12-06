import { useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { Check, Loader2, Quote } from "lucide-react";
import { toast } from "sonner";
import { HoverCard, HoverCardContent } from "@/components/ui/hover-card";
import { openBibRecordEditor } from "@/features/bibliography/bib-record-opener";
import { gatewayRequest, gatewayRequestOptional } from "@/gateway";
import type { BibArticle, BibDetail } from "@/types";
import { CITATION_MARK } from "./citations";

async function copyText(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Fall through to execCommand when Clipboard API is unavailable.
    }
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.top = "-9999px";
  area.style.opacity = "0";
  document.body.appendChild(area);
  area.select();
  const ok = typeof document.execCommand === "function" && document.execCommand("copy");
  area.remove();
  if (!ok) throw new Error("Clipboard unavailable");
}

function formatAuthors(authors: BibArticle["authors"]): string {
  const names = (authors ?? []).map(({ name, last_name, fore_name }) => {
    if (name?.trim()) return name.trim();
    if (!last_name?.trim()) return fore_name?.trim() ?? "";
    const initials = (fore_name ?? "").trim().split(/\s+/).map(part => part[0]).join("");
    return [last_name.trim(), initials].filter(Boolean).join(" ");
  }).filter(Boolean);
  return `${names.slice(0, 3).join(", ")}${names.length > 3 ? ", et al." : ""}`;
}

function citationKeys(mark: HTMLElement): string[] {
  return (mark.dataset.citekeys ?? mark.dataset.citekey ?? "").split(/\s+/).filter(Boolean);
}

type LoadCitation = (key: string) => Promise<BibArticle | null>;
type RecordState = { article: BibArticle | null } | { error: string };

function CitationRecord({ citekey, number, load, open }: {
  citekey: string;
  number: number;
  load: LoadCitation;
  open: (article: BibArticle) => void;
}) {
  const [record, setRecord] = useState<RecordState>();
  const [copying, setCopying] = useState(false);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    let active = true;
    void load(citekey).then(
      article => { if (active) setRecord({ article }); },
      error => { if (active) setRecord({ error: error instanceof Error ? error.message : String(error) }); },
    );
    return () => { active = false; };
  }, [citekey, load]);

  if (!record) return <p role="status" className="px-3 py-2 text-muted-foreground">正在查找文献记录…</p>;
  if ("error" in record) return <p className="px-3 py-2 text-destructive">{number}. 无法读取文献记录。{record.error}</p>;
  const { article } = record;
  if (!article) return <p className="px-3 py-2">{number}. 文献库中没有 <span className="font-mono text-xs">@{citekey}</span></p>;
  const authors = formatAuthors(article.authors);
  const publication = [article.journal, article.year].filter(Boolean).join(" · ");
  const identifiers = (article.identifiers ?? []).filter(({ kind, value }) => kind && value).slice(0, 3);
  const handleCopyBibtex = async () => {
    if (copying) return;
    setCopying(true);
    try {
      const response = (await gatewayRequest(
        "GET",
        `/bib/export?format=bibtex&ids=${encodeURIComponent(article.id)}`,
      )) as { export?: string } | null;
      const bibtex = response?.export?.trim() ?? "";
      if (!bibtex) {
        toast.error("该文献没有可用的 BibTeX。");
        return;
      }
      await copyText(bibtex);
      setCopied(true);
      toast.success("已复制 BibTeX 到剪贴板。");
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      toast.error("无法复制 BibTeX 到剪贴板。");
    } finally {
      setCopying(false);
    }
  };
  return (
    <div className="space-y-1 px-3 py-2.5">
      <button type="button" className="block text-left font-medium leading-snug text-primary hover:underline"
        aria-label={`打开文献记录 ${number} · ${article.title || citekey}`} onClick={() => open(article)}>
        {number}. {article.title || citekey}
      </button>
      {authors && <p className="text-xs text-muted-foreground">{authors}</p>}
      {publication && <p className="text-xs text-muted-foreground">{publication}</p>}
      {identifiers.length > 0 && <p className="break-all font-mono text-[11px] text-muted-foreground">
        {identifiers.map(({ kind, value }) => `${kind.toUpperCase()} ${value}`).join(" · ")}
      </p>}
      <div className="flex items-center justify-between gap-2">
        <p className="min-w-0 break-all font-mono text-[11px] text-muted-foreground">@{citekey}</p>
        <button
          type="button"
          className="grid size-6 shrink-0 place-items-center rounded text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
          aria-label={`复制 ${citekey} 的 BibTeX`}
          aria-busy={copying}
          title="复制 BibTeX"
          disabled={copying}
          // Keep focus on the card: a focused control that is removed on blur
          // makes the hover card collapse.
          onMouseDown={(event) => event.preventDefault()}
          onClick={(event) => {
            event.stopPropagation();
            void handleCopyBibtex();
          }}
        >
          {copying ? <Loader2 className="size-3.5 animate-spin" /> : copied ? <Check className="size-3.5 text-emerald-500" /> : <Quote className="size-3.5" />}
        </button>
      </div>
    </div>
  );
}

/** Both renderers own their markup. Use the actual mark as the card anchor. */
export function attachCitationHoverCards(container: HTMLElement): () => void {
  const lifetime = new AbortController();
  const listener = { signal: lifetime.signal };
  const records = new Map<string, Promise<BibArticle | null>>();
  let root: Root | undefined;
  let anchor: HTMLElement | null = null;
  let popup: HTMLDivElement | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let navigation = 0;

  const load: LoadCitation = key => {
    let record = records.get(key);
    if (!record) {
      record = gatewayRequestOptional<BibDetail>(`/bib/articles/${encodeURIComponent(key)}`, lifetime.signal)
        .then(detail => detail?.article ?? null);
      records.set(key, record);
    }
    return record;
  };
  const hide = () => {
    clearTimeout(timer);
    if (anchor) root?.render(null);
    anchor = null;
    records.clear();
  };
  const openRecord = (article: BibArticle) => {
    ++navigation;
    hide();
    openBibRecordEditor({ articleId: article.id });
  };
  const closeLater = () => {
    clearTimeout(timer);
    timer = setTimeout(hide, 200);
  };
  const show = (mark: HTMLElement, focus = false) => {
    clearTimeout(timer);
    if (!container.contains(mark) || (anchor === mark && !focus)) return;
    if (anchor !== mark) records.clear();
    anchor = mark;
    root ??= createRoot(document.createElement("div"));
    const keys = citationKeys(mark);
    const firstNumber = Number(mark.dataset.citeNumber);
    root.render(
      <HoverCard open onOpenChange={(open, { reason }) => {
        if (open) return;
        if (reason === "escape-key" && popup?.contains(document.activeElement)) mark.focus({ preventScroll: true });
        if (reason === "escape-key" || reason === "outside-press") hide();
      }}>
        <HoverCardContent
          ref={element => {
            popup = element;
            if (focus) element?.focus({ preventScroll: true });
          }}
          role="dialog"
          aria-label="文献记录"
          tabIndex={-1}
          className="max-h-[min(24rem,70vh)] w-80 max-w-[calc(100vw-16px)] divide-y overflow-auto p-0"
          positionerClassName="z-[181] data-[anchor-hidden]:invisible"
          anchor={mark}
          side="top"
          sideOffset={6}
          alignOffset={0}
          positionMethod="fixed"
          onPointerEnter={() => clearTimeout(timer)}
          onPointerLeave={() => { if (!popup?.contains(document.activeElement)) closeLater(); }}
          onBlur={event => {
            if (event.relatedTarget === null && popup?.matches(":hover")) return;
            if (!event.currentTarget.contains(event.relatedTarget) && event.relatedTarget !== anchor) hide();
          }}
        >
          {keys.map((key, index) => <CitationRecord key={key} citekey={key} number={firstNumber + index} load={load} open={openRecord} />)}
        </HoverCardContent>
      </HoverCard>,
    );
  };
  const markOf = (target: EventTarget | null) =>
    target instanceof Element ? target.closest<HTMLElement>(CITATION_MARK) : null;
  const within = (element: HTMLElement | null, target: EventTarget | null) =>
    target instanceof Node && element?.contains(target);

  const activate = (event: Event) => {
    const mark = markOf(event.target);
    if (!mark) return;
    event.preventDefault();
    event.stopPropagation();
    const request = ++navigation;
    const citekey = mark.dataset.citekey;
    if (!citekey) {
      show(mark, true);
      return;
    }
    void load(citekey).then(article => {
      if (lifetime.signal.aborted || navigation !== request || !mark.getClientRects().length) return;
      if (article) openRecord(article);
      else show(mark, true);
    }, error => {
      if (lifetime.signal.aborted || navigation !== request) return;
      hide();
      toast.error(`无法打开文献记录。${error instanceof Error ? error.message : String(error)}`);
    });
  };

  container.addEventListener("pointerover", event => {
    const mark = markOf(event.target);
    if (!mark || within(mark, event.relatedTarget) || event.pointerType === "touch") return;
    clearTimeout(timer);
    if (anchor !== mark) timer = setTimeout(() => show(mark), 150);
  }, listener);
  container.addEventListener("pointerout", event => {
    const mark = markOf(event.target);
    if (!mark || within(mark, event.relatedTarget)) return;
    if (anchor?.matches(":focus-visible")) clearTimeout(timer);
    else closeLater();
  }, listener);
  container.addEventListener("focusin", event => {
    const mark = markOf(event.target);
    if (mark) show(mark);
  }, listener);
  container.addEventListener("focusout", event => {
    if (markOf(event.target) === anchor && anchor && !within(popup, event.relatedTarget)) hide();
  }, listener);
  container.addEventListener("click", activate, { ...listener, capture: true });
  container.addEventListener("auxclick", event => {
    if (event.button === 1) activate(event);
  }, { ...listener, capture: true });
  container.addEventListener("keydown", event => {
    if (event.key === "Enter" || event.key === " ") activate(event);
  }, { ...listener, capture: true });

  return () => {
    lifetime.abort();
    hide();
    queueMicrotask(() => root?.unmount());
  };
}

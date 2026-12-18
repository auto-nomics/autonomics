import { useEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { wikiAttachmentRef } from "@/lib/wiki-attachment-ref";
import i18n from "@/i18n";
import { attachmentRawUrl } from "./wiki-api";

/** Hydrate attachment images in React views and CodeMirror preview widgets alike. */
export function loadWikiImages(root: HTMLElement, onLoad?: () => void) {
  const errors: HTMLElement[] = [];
  const fail = (img: HTMLImageElement) => {
    if (img.hidden) return;
    img.hidden = true;
    const message = document.createElement("span");
    message.className = "wiki-image-error";
    message.textContent = i18n.t("wiki:images.notFound", { alt: img.alt });
    img.after(message); errors.push(message);
    onLoad?.();
  };
  const onError = (event: Event) => { if (event.target instanceof HTMLImageElement) fail(event.target); };
  root.addEventListener("error", onError, true);
  if (onLoad) root.addEventListener("load", onLoad, true);
  const images = root instanceof HTMLImageElement ? [root] : root.querySelectorAll<HTMLImageElement>("img");
  images.forEach(img => {
    img.hidden = false;
    const attachment = wikiAttachmentRef(img.getAttribute("src") ?? "");
    if (attachment) { img.dataset.wikiEntry = attachment.entryId; img.dataset.wikiAttachment = attachment.attachmentId; }
    if (img.complete && img.getAttribute("src") && img.naturalWidth === 0) fail(img);
  });
  return () => {
    root.removeEventListener("error", onError, true);
    if (onLoad) root.removeEventListener("load", onLoad, true);
    errors.forEach(error => error.remove());
  };
}

export function useWikiImages(ref: RefObject<HTMLElement | null>, revision: string, preview = false) {
  const [opened, setOpened] = useState<{ src: string; alt: string } | null>(null);
  const { t } = useTranslation("wiki");
  useEffect(() => {
    const root = ref.current;
    if (!root) return;
    const release = loadWikiImages(root);
    const click = (event: MouseEvent) => {
      if (preview && event.target instanceof HTMLImageElement && event.target.src) {
        event.preventDefault();
        setOpened({ src: event.target.src, alt: event.target.alt });
      }
    };
    root.addEventListener("click", click);
    return () => { root.removeEventListener("click", click); release(); };
  }, [ref, revision, preview]);
  return <Dialog open={opened !== null} onOpenChange={open => { if (!open) setOpened(null); }}>
    <DialogContent className="max-w-[90vw]">
      <DialogHeader><DialogTitle>{opened?.alt || t("images.previewTitle")}</DialogTitle><DialogDescription>{t("images.original")}</DialogDescription></DialogHeader>
      {opened && <img src={opened.src} alt={opened.alt} className="max-h-[80vh] max-w-full object-contain" />}
    </DialogContent>
  </Dialog>;
}

export function WikiAttachmentImage({ entryId, attachmentId, filename }: { entryId: string; attachmentId: string; filename: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const preview = useWikiImages(ref, `${entryId}/${attachmentId}`, true);
  return <><div ref={ref}><img data-wiki-entry={entryId} data-wiki-attachment={attachmentId} src={attachmentRawUrl(entryId, attachmentId)} alt={filename} className="h-20 w-full cursor-zoom-in rounded object-contain" loading="lazy" /></div>{preview}</>;
}

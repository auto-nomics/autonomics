import { createContext } from "react";
import { Copy, ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button, buttonVariants } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTitle } from "@/components/ui/popover";
import i18next from "@/i18n";
import { copyText } from "./agent";
import { openResourceLink } from "./resource-links";

type LinkAction = { label: string; run: () => void };

export type AgentFileLink = {
  address: string;
  actions?: LinkAction[];
  hint?: string;
};

export const AgentFileLinks = createContext<((href: string) => AgentFileLink | undefined) | undefined>(undefined);

export function AgentLinkCard({ anchor, file, onClose }: {
  anchor: HTMLAnchorElement;
  file?: AgentFileLink;
  onClose: () => void;
}) {
  const { t } = useTranslation("agent", { keyPrefix: "links" });
  const href = anchor.dataset.agentFileLink ?? anchor.getAttribute("href") ?? "";
  const wiki = /^wiki:\/\//i.test(href);
  const bibliography = /^bib:\/\//i.test(href);
  const protocol = anchor.protocol;
  const web = protocol === "http:" || protocol === "https:";
  const email = protocol === "mailto:";
  const address = file?.address ?? (web && !wiki && !bibliography && !href.startsWith("#") ? anchor.href : href);
  const title = file ? t("file") : wiki ? t("wiki") : bibliography ? t("bibliography") : email ? t("email") : t("link");
  const desktopOpen = window.autonomicsDesktop?.openExternalLink;
  const actionLabel = email ? t("openEmail") : href.startsWith("#") ? t("openLink") : t("openWeb");

  function copyAddress() {
    void copyText(address).then((message) => {
      if (message === i18next.t("agent:copy.copied")) toast.success(message);
      else toast.error(message);
    }).catch((error: unknown) => toast.error(i18next.t("agent:copy.failed", { reason: String(error) })));
  }

  function openResource() {
    onClose();
    if (!openResourceLink(href, anchor.textContent?.trim() ?? "")) toast.error(t("openFailed"));
  }

  return (
    <Popover open onOpenChange={(open) => { if (!open) onClose(); }}>
      <PopoverContent anchor={anchor} align="start" className="w-80 max-w-[calc(100vw-16px)]" finalFocus={() => anchor.isConnected ? anchor : false}>
        <PopoverTitle>{title}</PopoverTitle>
        <div className="max-h-28 select-text overflow-auto rounded-md bg-muted px-2 py-1.5 font-mono text-xs [overflow-wrap:anywhere]">
          {address}
        </div>
        {file?.hint && <p className="text-xs text-muted-foreground">{file.hint}</p>}
        <div className="flex flex-wrap gap-1">
          {file ? file.actions?.map(({ label, run }) => (
            <Button key={label} type="button" size="sm" variant="ghost" onClick={() => { onClose(); run(); }}>{label}</Button>
          )) : wiki || bibliography ? (
            <Button type="button" size="sm" variant="ghost" onClick={openResource}>
              {wiki ? t("openWiki") : t("openBibliography")}
            </Button>
          ) : (web || email) && (
            desktopOpen && !href.startsWith("#") ? (
              <Button type="button" size="sm" variant="ghost" onClick={() => {
                onClose();
                void desktopOpen(anchor.href).catch(() => toast.error(t("openFailed")));
              }}><ExternalLink />{actionLabel}</Button>
            ) : (
              <a href={anchor.href} target={web && !href.startsWith("#") ? "_blank" : undefined} rel="noopener noreferrer"
                className={buttonVariants({ size: "sm", variant: "ghost" })} onClick={onClose}><ExternalLink />{actionLabel}</a>
            )
          )}
          <Button type="button" size="sm" variant="ghost" onClick={copyAddress}>
            <Copy />{file ? t("copyPath") : t("copyLink")}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}

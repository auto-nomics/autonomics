import { useState } from "react";
import { Paperclip, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover";
import { ContextTray, useTrayResources } from "@/features/context";
import { cn } from "@/lib/utils";

export function ContextTrayPopover({ mobile = false }: { mobile?: boolean }) {
  const { t } = useTranslation("context");
  const [open, setOpen] = useState(false);
  const count = useTrayResources().resources.length;
  const label = count ? `${t("tray.title")} (${count})` : t("tray.title");

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<button type="button" aria-label={label} title={label} className={cn(
        "inline-flex shrink-0 items-center gap-1 rounded px-1 tabular-nums text-sidebar-foreground/80 outline-hidden hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-ring",
        "data-open:bg-sidebar-accent data-open:text-sidebar-foreground",
        mobile ? "h-10 px-2 text-xs" : "h-5 text-[11px]",
      )} />}>
        <Paperclip className={mobile ? "size-5" : "size-3"} aria-hidden />
        <span aria-hidden>{count}</span>
      </PopoverTrigger>
      <PopoverContent side={mobile ? "bottom" : "top"} align="end"
        positionerClassName="has-[[data-context-dragging]]:pointer-events-none has-[[data-context-dragging]]:opacity-0"
        className="max-h-[min(70dvh,var(--available-height))] w-[420px] max-w-[calc(100vw-32px)] gap-0 p-0"
        data-testid="context-tray-popover">
        <div className="flex items-center justify-between border-b px-3 py-2">
          <PopoverTitle>{t("tray.title")}</PopoverTitle>
          <Button size="icon-xs" variant="ghost" aria-label={t("tray.close")} onClick={() => setOpen(false)}><X /></Button>
        </div>
        <ContextTray onLoaded={() => setOpen(false)} />
      </PopoverContent>
    </Popover>
  );
}

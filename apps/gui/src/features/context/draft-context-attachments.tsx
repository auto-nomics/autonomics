import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ImageIcon, Paperclip, X } from "lucide-react";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription } from "@/components/ui/dialog";
import { contextKindLabel, resourceKey, type ContextResource } from "./context-model";

export function DraftAttachmentChip({ icon, children, previewLabel, previewTitle, removeLabel, onPreview, onRemove }: {
  icon: ReactNode;
  children: ReactNode;
  previewLabel?: string;
  previewTitle?: string;
  removeLabel: string;
  onPreview?: () => void;
  onRemove: () => void;
}) {
  return (
    <span className="inline-flex h-8 min-w-0 max-w-full items-center rounded-md bg-secondary text-xs text-muted-foreground sm:max-w-56 md:h-6">
      {onPreview ? (
        <button type="button" className="flex h-full min-w-0 items-center gap-1 rounded-sm pl-2 pr-1 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring" aria-label={previewLabel} title={previewTitle} onClick={onPreview}>
          {icon}<span className="truncate">{children}</span>
        </button>
      ) : (
        <span className="flex min-w-0 items-center gap-1 pl-2 pr-1">
          {icon}<span className="truncate">{children}</span>
        </span>
      )}
      <button type="button" className="flex size-8 shrink-0 items-center justify-center rounded-sm outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring md:size-6" aria-label={removeLabel} title={removeLabel} onClick={onRemove}>
        <X className="size-3" />
      </button>
    </span>
  );
}

export function DraftContextAttachments({ resources, onRemove, children }: {
  resources: ContextResource[];
  onRemove: (resource: ContextResource) => void;
  children?: ReactNode;
}) {
  const { t } = useTranslation("context");
  const [preview, setPreview] = useState<ContextResource | null>(null);
  if (!resources.length && !children) return null;
  return <section aria-label={t("draftAttachments.sectionLabel")} className="flex min-w-0 flex-wrap gap-1 px-2.5 pt-2">
    {children}
    {resources.map(resource => (
      <DraftAttachmentChip
        key={resourceKey(resource)}
        icon={resource.kind === "image" ? <ImageIcon className="size-3 shrink-0" /> : <Paperclip className="size-3 shrink-0" />}
        previewTitle={t("draftAttachments.previewTitle", { title: resource.title })}
        removeLabel={t("draftAttachments.removeAttachment", { title: resource.title })}
        onPreview={() => setPreview(resource)}
        onRemove={() => {
          onRemove(resource);
          if (preview === resource) setPreview(null);
        }}
      >
        {resource.title}
      </DraftAttachmentChip>
    ))}
    <Dialog open={Boolean(preview)} onOpenChange={open => { if (!open) setPreview(null); }}>
      <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader><DialogTitle className="pr-6 break-words">{preview?.title}</DialogTitle><DialogDescription>{preview && contextKindLabel[preview.kind]} · {preview?.scope}</DialogDescription></DialogHeader>
        {preview?.kind === "image" ? <img src={preview.content} alt={preview.title} className="max-h-[65dvh] max-w-full object-contain" /> : <pre className="whitespace-pre-wrap break-words text-xs" data-draft-context-content>{preview?.content}</pre>}
      </DialogContent>
    </Dialog>
  </section>;
}

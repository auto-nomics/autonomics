// The preview of one selected file, and the dialogs the file panel asks with:
// a name to type, and a delete to confirm.
import { Download } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";

export type AcpFilePreview =
  | { path: string; kind: "image"; url: string }
  | { path: string; kind: "text"; text: string }
  | { path: string; kind: "none" };

export function AcpFilePreview(props: {
  preview: AcpFilePreview;
  busy: boolean;
  onClose: () => void;
  onDownload: (path: string) => void;
}) {
  const { t } = useTranslation("acp");
  const { preview } = props;
  return (
    <div className="overflow-hidden rounded-lg border" data-testid="acp-workspace-preview" data-preview-kind={preview.kind}>
      <div className="flex items-center justify-between gap-2 border-b px-2.5 py-1.5">
        <span className="min-w-0 truncate font-mono text-[11px]" title={preview.path}>
          {preview.path}
        </span>
        <Button size="icon-xs" variant="ghost" aria-label={t("workspace.closePreview")} title={t("workspace.closePreview")} disabled={props.busy} onClick={props.onClose}>
          <span aria-hidden>×</span>
        </Button>
      </div>
      {preview.kind === "image" && (
        <img src={preview.url} alt={preview.path} className="max-h-72 w-full bg-checkerboard object-contain p-1" />
      )}
      {preview.kind === "text" && (
        <pre className="max-h-72 overflow-auto p-2.5 font-mono text-[11px] whitespace-pre-wrap">{preview.text}</pre>
      )}
      {preview.kind === "none" && (
        <div className="flex flex-col gap-2 p-2.5 text-xs text-muted-foreground">
          <p>{t("workspace.noPreview")}</p>
          <div>
            <Button size="xs" variant="secondary" disabled={props.busy} onClick={() => props.onDownload(preview.path)}>
              <Download data-icon="inline-start" />
              {t("workspace.download")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Asks for one path or name. `valid` decides when the action can be taken. */
export function AcpPromptDialog(props: {
  title: string;
  description: string;
  label: string;
  value: string;
  valid: boolean;
  busy: boolean;
  onValueChange: (value: string) => void;
  onCancel: () => void;
  onSubmit: () => void;
}) {
  const { t } = useTranslation("acp");
  return (
    <Dialog open onOpenChange={(open) => { if (!open) props.onCancel(); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{props.title}</DialogTitle>
          <DialogDescription>{props.description}</DialogDescription>
        </DialogHeader>
        <Input
          autoFocus
          aria-label={props.label}
          value={props.value}
          disabled={props.busy}
          onChange={(event) => props.onValueChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && props.valid) props.onSubmit();
          }}
        />
        <DialogFooter>
          <Button variant="ghost" disabled={props.busy} onClick={props.onCancel}>
            {t("workspace.cancel")}
          </Button>
          <Button disabled={props.busy || !props.valid} onClick={props.onSubmit}>
            {t("workspace.ok")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function AcpDeleteDialog(props: {
  /** The path about to be removed; `null` closes the dialog. */
  target: { path: string; is_dir: boolean } | null;
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const { t } = useTranslation("acp");
  return (
    <Dialog open={props.target !== null} onOpenChange={(open) => { if (!open) props.onCancel(); }}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("workspace.deleteTitle")}</DialogTitle>
          <DialogDescription className="font-mono">{props.target?.path}</DialogDescription>
        </DialogHeader>
        <p className="text-xs text-muted-foreground">
          {props.target?.is_dir ? t("workspace.deleteDirConfirm") : t("workspace.deleteFileConfirm")}
        </p>
        <DialogFooter>
          <Button variant="ghost" disabled={props.busy} onClick={props.onCancel}>
            {t("workspace.cancel")}
          </Button>
          <Button variant="destructive" disabled={props.busy} data-testid="acp-workspace-delete-confirm" onClick={props.onConfirm}>
            {t("workspace.delete")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

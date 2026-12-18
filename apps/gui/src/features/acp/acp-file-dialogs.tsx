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

// Dialogs that add an ACP workspace: an empty managed one, an existing host
// directory, or a Git worktree of a registered repository.
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import type { AcpWorkspace } from "./acp-types";
import { createAcpWorktree, createAcpWorkspace } from "./acp-workspace-api";
import { upsertAcpWorkspace } from "./acp-workspace-store";
import { AcpHostFolderPicker } from "./acp-host-folder-picker";
import { AcpHostPathInput } from "./acp-host-path-input";

function useSubmit(open: boolean, onDone: (workspace: AcpWorkspace) => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (open) setError(null);
  }, [open]);
  const submit = async (action: () => Promise<AcpWorkspace>) => {
    setBusy(true);
    try {
      onDone(await action());
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, submit };
}

export function NewAcpWorkspaceDialog(props: {
  open: boolean;
  /** `managed` for an empty research workspace, `local` to adopt a directory. */
  kind: "managed" | "local";
  onOpenChange: (open: boolean) => void;
  onCreated?: (workspace: AcpWorkspace) => void;
}) {
  const { t } = useTranslation("acp");
  const [name, setName] = useState("");
  const [rootPath, setRootPath] = useState("");
  const [browsing, setBrowsing] = useState(false);
  const { busy, error, submit } = useSubmit(props.open, (workspace) => {
    upsertAcpWorkspace(workspace);
    toast.success(t("workspace.createdToast", { name: workspace.name }));
    props.onOpenChange(false);
    props.onCreated?.(workspace);
  });
  useEffect(() => {
    if (props.open) {
      setName("");
      setRootPath("");
    }
  }, [props.open]);
  const chosen = (path: string) => {
    setRootPath(path);
    // The folder's own name is the natural name for the workspace.
    if (!name.trim()) setName(path.split(/[\\/]/).filter(Boolean).pop() ?? path);
    setBrowsing(false);
  };

  return (
    <Dialog open={props.open} onOpenChange={(open) => { if (!busy) props.onOpenChange(open); }}>
      <DialogContent className="sm:max-w-md" data-testid="acp-new-workspace-dialog" data-kind={props.kind}>
        <DialogHeader>
          <DialogTitle>{props.kind === "managed" ? t("workspace.newManaged") : t("workspace.registerLocal")}</DialogTitle>
          <DialogDescription>
            {props.kind === "managed" ? t("workspace.newManagedDesc") : t("workspace.registerLocalDesc")}
          </DialogDescription>
        </DialogHeader>
        {props.kind === "local" && (
          <div className="flex items-center gap-1.5">
            <AcpHostPathInput
              autoFocus
              ariaLabel={t("workspace.rootPath")}
              placeholder={t("workspace.rootPathPlaceholder")}
              value={rootPath}
              disabled={busy}
              onChange={setRootPath}
              onSelectPath={(path) => {
                setRootPath(path);
                if (!name.trim()) setName(path.split(/[\\/]/).filter(Boolean).pop() ?? path);
              }}
            />
            <Button variant="outline" disabled={busy} data-testid="acp-workspace-browse" onClick={() => setBrowsing(true)}>
              {t("workspace.browse")}
            </Button>
          </div>
        )}
        <Input
          autoFocus={props.kind === "managed"}
          aria-label={t("workspace.name")}
          placeholder={t("workspace.namePlaceholder")}
          value={name}
          disabled={busy}
          onChange={(event) => setName(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (name.trim() || rootPath.trim())) {
              void submit(() =>
                createAcpWorkspace({
                  kind: props.kind,
                  name: name.trim() || rootPath.trim().split(/[\\/]/).filter(Boolean).pop() || rootPath.trim(),
                  root_path: props.kind === "local" ? rootPath.trim() : undefined,
                }),
              );
            }
          }}
        />
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        <DialogFooter>
          <Button variant="ghost" disabled={busy} onClick={() => props.onOpenChange(false)}>{t("workspace.cancel")}</Button>
          <Button
            disabled={busy || (props.kind === "local" ? rootPath.trim().length === 0 : name.trim().length === 0)}
            onClick={() =>
              void submit(() =>
                createAcpWorkspace({
                  kind: props.kind,
                  name: name.trim() || rootPath.trim().split(/[\\/]/).filter(Boolean).pop() || rootPath.trim(),
                  root_path: props.kind === "local" ? rootPath.trim() : undefined,
                }),
              )
            }
          >
            {t("workspace.ok")}
          </Button>
        </DialogFooter>
      </DialogContent>
      <AcpHostFolderPicker
        open={browsing}
        initialPath={rootPath.trim() || undefined}
        onOpenChange={setBrowsing}
        onPick={chosen}
      />
    </Dialog>
  );
}

export function NewAcpWorktreeDialog(props: {
  open: boolean;
  parent: AcpWorkspace | null;
  onOpenChange: (open: boolean) => void;
  onCreated?: (workspace: AcpWorkspace) => void;
}) {
  const { t } = useTranslation("acp");
  const [branch, setBranch] = useState("");
  const [baseBranch, setBaseBranch] = useState("");
  const [reuse, setReuse] = useState(false);
  const { busy, error, submit } = useSubmit(props.open, (workspace) => {
    upsertAcpWorkspace(workspace);
    toast.success(t("workspace.worktreeCreatedToast", { branch: workspace.git_branch ?? workspace.name }));
    props.onOpenChange(false);
    props.onCreated?.(workspace);
  });
  useEffect(() => {
    if (props.open) {
      setBranch("");
      setBaseBranch("");
      setReuse(false);
    }
  }, [props.open]);
  const parent = props.parent;

  return (
    <Dialog open={props.open} onOpenChange={(open) => { if (!busy) props.onOpenChange(open); }}>
      <DialogContent className="sm:max-w-md" data-testid="acp-new-worktree-dialog">
        <DialogHeader>
          <DialogTitle>{t("workspace.newWorktree")}</DialogTitle>
          <DialogDescription>{t("workspace.newWorktreeDesc", { name: parent?.name ?? "" })}</DialogDescription>
        </DialogHeader>
        <Input autoFocus aria-label={t("workspace.branch")} placeholder={t("workspace.branchPlaceholder")} value={branch} disabled={busy} onChange={(event) => setBranch(event.target.value)} />
        <Input aria-label={t("workspace.baseBranch")} placeholder={t("workspace.baseBranchPlaceholder")} value={baseBranch} disabled={busy} onChange={(event) => setBaseBranch(event.target.value)} />
        <label className="flex items-center gap-1.5 text-xs">
          <Checkbox checked={reuse} disabled={busy} onCheckedChange={(checked) => setReuse(Boolean(checked))} />
          {t("workspace.reuseBranch")}
        </label>
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
        <DialogFooter>
          <Button variant="ghost" disabled={busy} onClick={() => props.onOpenChange(false)}>{t("workspace.cancel")}</Button>
          <Button
            disabled={busy || !parent || branch.trim().length === 0}
            onClick={() => void submit(() => createAcpWorktree(parent!.id, { branch: branch.trim(), base_branch: baseBranch.trim() || undefined, reuse_branch: reuse }))}
          >
            {t("workspace.ok")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// The toolbar of the Git tab and the "..." menu behind it, ported from VS
// Code's `scm/title` menu: Pull, Push, Checkout to..., Fetch, Commit, Refresh,
// and under "more" every command the palette offers for branches, tags, the
// stash and remotes. Each picker and form opens a dialog from `git-dialogs`.
import { useCallback, useRef, useState } from "react";
import { CloudDownload, CloudUpload, Ellipsis, GitBranch } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  addAcpGitRemote,
  applyAcpGitStash,
  checkoutAcpGit,
  cherryPickAcpGit,
  createAcpGitBranch,
  createAcpGitTag,
  deleteAcpGitBranch,
  deleteAcpGitTag,
  dropAcpGitStash,
  fetchAcpGit,
  mergeAcpGit,
  pullAcpGit,
  pushAcpGit,
  rebaseAcpGit,
  removeAcpGitRemote,
  renameAcpGitBranch,
  stashAcpGit,
  syncAcpGit,
} from "./git-api";
import {
  GitConfirmDialog,
  GitPromptDialog,
  GitQuickPickDialog,
  type GitPickItem,
  type GitPromptField,
} from "./git-dialogs";
import type { GitRepository } from "./use-git-repository";

/** A form that asks for names. */
type PromptKind =
  | "branch"
  | "branchFrom"
  | "renameBranch"
  | "tag"
  | "remote"
  | "merge"
  | "rebase"
  | "cherryPick";

/** A list to choose from. */
type PickKind =
  | "checkout"
  | "pullFrom"
  | "pushTo"
  | "deleteBranch"
  | "deleteTag"
  | "removeRemote"
  | "popStash"
  | "applyStash"
  | "dropStash";

type Prompt = { kind: PromptKind; name?: string };
type Pick = { kind: PickKind; force?: boolean };

type Confirmation = {
  title: string;
  description: string;
  actionLabel: string;
  resolve: (confirmed: boolean) => void;
};

/** A branch of the picker lists: its full name and what to show for it. */
function branchItems(
  refs: { branches: { name: string; remote?: string | null; current: boolean; in_worktree: boolean; subject: string }[] } | null,
  filter: "local" | "remote" | "all",
  skipCurrent: boolean,
): GitPickItem<string>[] {
  return (refs?.branches ?? [])
    .filter((branch) => !branch.name.endsWith("/HEAD"))
    .filter((branch) => filter === "all" || (filter === "remote") === Boolean(branch.remote))
    .map((branch) => ({
      value: branch.name,
      label: branch.name,
      description: branch.subject,
      disabled: skipCurrent && (branch.current || branch.in_worktree),
    }));
}

export function AcpGitTitleActions(props: {
  workspaceId: string;
  repo: GitRepository;
}) {
  const { workspaceId, repo } = props;
  const { t } = repo;
  const [pick, setPick] = useState<Pick | null>(null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [confirmation, setConfirmation] = useState<Confirmation | null>(null);
  const pending = useRef<Confirmation | null>(null);
  pending.current = confirmation;

  const busy = repo.busy !== null;
  const refs = repo.refs;

  /** Asks before something that cannot be taken back. */
  const ask = useCallback(
    (title: string, description: string, actionLabel: string) =>
      new Promise<boolean>((resolve) => {
        setConfirmation({ title, description, actionLabel, resolve });
      }),
    [],
  );
  const settle = (confirmed: boolean) => {
    const current = pending.current;
    setConfirmation(null);
    current?.resolve(confirmed);
  };

  const openPick = (next: Pick) => {
    void repo.ensureRefs().catch(() => {});
    if (next.kind.endsWith("Stash")) void repo.ensureStash().catch(() => {});
    setPick(next);
  };
  const openPrompt = (kind: PromptKind, name?: string) => setPrompt({ kind, name });

  const pickItems: GitPickItem<string>[] = (() => {
    if (!pick) return [];
    const remoteBranches = branchItems(refs, "remote", false);
    switch (pick.kind) {
      case "checkout":
        return [...branchItems(refs, "local", true), ...remoteBranches];
      case "pullFrom":
      case "pushTo":
        return remoteBranches.length
          ? remoteBranches
          : (refs?.remotes ?? []).map((remote) => ({
              value: remote.name,
              label: remote.name,
              description: remote.fetch_url,
            }));
      case "deleteBranch":
        return branchItems(refs, "all", true);
      case "deleteTag":
        return (refs?.tags ?? []).map((tag) => ({
          value: tag.name,
          label: tag.name,
          description: tag.subject,
        }));
      case "removeRemote":
        return (refs?.remotes ?? []).map((remote) => ({
          value: remote.name,
          label: remote.name,
          description: remote.fetch_url,
        }));
      default:
        return repo.stash.map((entry) => ({
          value: String(entry.index),
          label: `stash@{${entry.index}}`,
          description: entry.message,
        }));
    }
  })();

  const pickTitle: Record<PickKind, string> = {
    checkout: t("workspace.git.checkoutTo"),
    pullFrom: t("workspace.git.pullFrom"),
    pushTo: t("workspace.git.pushTo"),
    deleteBranch: t("workspace.git.deleteBranch"),
    deleteTag: t("workspace.git.deleteTag"),
    removeRemote: t("workspace.git.removeRemote"),
    popStash: t("workspace.git.popStash"),
    applyStash: t("workspace.git.applyStash"),
    dropStash: t("workspace.git.dropStash"),
  };

  /** Runs a call of a dialog: it reports the failure itself and reloads. */
  const inDialog = async (operation: () => Promise<unknown>): Promise<void> => {
    try {
      await operation();
    } finally {
      repo.reload();
    }
  };

  /** Carries out the choice of a picker. Deleting asks first. */
  const runPick = async (item: GitPickItem<string>): Promise<void> => {
    if (!pick) return;
    const { kind } = pick;
    const name = item.value;
    const owner = refs?.branches.find((branch) => branch.name === name)?.remote ?? null;
    const branchOnRemote = owner ? name.slice(owner.length + 1) : name;
    const questions: Partial<Record<PickKind, [string, string, string, () => Promise<void>]>> = {
      deleteBranch: [
        t("workspace.git.deleteBranchTitle", { name }),
        t("workspace.git.deleteBranchHint"),
        t("workspace.git.deleteBranchAction"),
        () =>
          deleteAcpGitBranch(
            workspaceId,
            owner ? { name: branchOnRemote, remote: owner, force: true } : { name, force: true },
          ),
      ],
      deleteTag: [
        t("workspace.git.deleteTagTitle", { name }),
        t("workspace.git.deleteTagHint"),
        t("workspace.git.deleteTagAction"),
        () => deleteAcpGitTag(workspaceId, { name }),
      ],
      removeRemote: [
        t("workspace.git.removeRemoteTitle", { name }),
        t("workspace.git.removeRemoteHint"),
        t("workspace.git.removeRemoteAction"),
        () => removeAcpGitRemote(workspaceId, name),
      ],
      dropStash: [
        t("workspace.git.dropStashTitle", { name: item.label }),
        t("workspace.git.dropStashHint"),
        t("workspace.git.dropStashAction"),
        () => dropAcpGitStash(workspaceId, Number(name)),
      ],
    };
    const question = kind in questions ? questions[kind as keyof typeof questions] : undefined;
    if (question) {
      // The question replaces the picker, so close it first.
      setPick(null);
      const [title, description, actionLabel, operation] = question;
      if (!(await ask(title, description, actionLabel))) return;
      await repo.run(actionLabel, operation);
      return;
    }
    await inDialog(async () => {
      switch (kind) {
        case "checkout":
          await checkoutAcpGit(workspaceId, name);
          return;
        case "pullFrom":
          await pullAcpGit(
            workspaceId,
            owner ? { remote: owner, branch: branchOnRemote } : { remote: name },
          );
          return;
        case "pushTo":
          await pushAcpGit(workspaceId, {
            remote: owner ?? name,
            branch: owner ? branchOnRemote : undefined,
            force: Boolean(pick.force),
          });
          return;
        case "popStash":
          await applyAcpGitStash(workspaceId, Number(name), true);
          return;
        case "applyStash":
          await applyAcpGitStash(workspaceId, Number(name), false);
          return;
        default:
          return;
      }
    });
  };

  const promptTitle: Record<PromptKind, string> = {
    branch: t("workspace.git.createBranch"),
    branchFrom: t("workspace.git.createBranchFrom"),
    renameBranch: t("workspace.git.renameBranch"),
    tag: t("workspace.git.createTag"),
    remote: t("workspace.git.addRemote"),
    merge: t("workspace.git.merge"),
    rebase: t("workspace.git.rebase"),
    cherryPick: t("workspace.git.cherryPick"),
  };

  const promptFields: Record<PromptKind, GitPromptField[]> = {
    branch: [{ key: "name", label: t("workspace.git.nameLabel"), required: true }],
    branchFrom: [
      { key: "name", label: t("workspace.git.nameLabel"), required: true },
      { key: "from", label: t("workspace.git.fromLabel"), hint: t("workspace.git.fromHint") },
    ],
    renameBranch: [
      {
        key: "name",
        label: t("workspace.git.newNameLabel"),
        required: true,
        defaultValue: prompt?.name ?? "",
      },
    ],
    tag: [
      { key: "name", label: t("workspace.git.nameLabel"), required: true },
      { key: "from", label: t("workspace.git.fromLabel"), hint: t("workspace.git.fromHint") },
      { key: "message", label: t("workspace.git.messageLabel"), multiline: true },
    ],
    remote: [
      { key: "name", label: t("workspace.git.nameLabel"), required: true },
      { key: "url", label: t("workspace.git.urlLabel"), required: true },
    ],
    merge: [{ key: "branch", label: t("workspace.git.branchLabel"), required: true }],
    rebase: [{ key: "branch", label: t("workspace.git.branchLabel"), required: true }],
    cherryPick: [{ key: "commit", label: t("workspace.git.commitLabel"), required: true }],
  };

  /** Carries out a form; a failure keeps it open with the message. */
  const runPrompt = async (values: Record<string, string>): Promise<void> => {
    if (!prompt) return;
    const { kind } = prompt;
    const name = values.name ?? "";
    await inDialog(async () => {
      switch (kind) {
        case "branch":
        case "branchFrom":
          await createAcpGitBranch(workspaceId, {
            name,
            from: values.from || null,
            checkout: true,
          });
          toast.success(t("workspace.git.createdBranch", { name }));
          return;
        case "renameBranch":
          await renameAcpGitBranch(workspaceId, prompt.name ?? "", name);
          return;
        case "tag":
          await createAcpGitTag(workspaceId, {
            name,
            from: values.from || null,
            message: values.message || null,
          });
          return;
        case "remote":
          await addAcpGitRemote(workspaceId, name, values.url ?? "");
          return;
        case "merge":
          await mergeAcpGit(workspaceId, values.branch ?? "");
          return;
        case "rebase":
          await rebaseAcpGit(workspaceId, values.branch ?? "");
          return;
        case "cherryPick":
          await cherryPickAcpGit(workspaceId, values.commit ?? "");
          return;
      }
    });
  };

  const doPull = (rebase = false) =>
    void repo.run(t(rebase ? "workspace.git.pulling" : "workspace.git.pulling"), () =>
      pullAcpGit(workspaceId, rebase ? { rebase: true } : {}),
    );

  return (
    <>
      <div data-testid="acp-git-title-actions" className="flex shrink-0 items-center gap-0.5 border-b px-2 py-1">
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={busy}
          aria-label={t("workspace.git.checkoutTo")}
          title={t("workspace.git.checkoutTo")}
          data-testid="acp-git-checkout"
          onClick={() => openPick({ kind: "checkout" })}
        >
          <GitBranch className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={busy}
          aria-label={t("workspace.git.pull")}
          title={t("workspace.git.pull")}
          data-testid="acp-git-pull"
          onClick={() => doPull()}
        >
          <CloudDownload className="size-3.5" />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          disabled={busy}
          aria-label={t("workspace.git.push")}
          title={t("workspace.git.push")}
          data-testid="acp-git-push"
          onClick={() => void repo.run(t("workspace.git.pushing"), () => pushAcpGit(workspaceId))}
        >
          <CloudUpload className="size-3.5" />
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("workspace.git.moreActions")}
              title={t("workspace.git.moreActions")}
              data-testid="acp-git-more-actions"
            >
              <Ellipsis className="size-3.5" />
            </Button>
                      }
          />
          <DropdownMenuContent align="start" className="min-w-56" data-testid="acp-git-more-menu">
            <DropdownMenuItem disabled={busy} onClick={() => doPull()}>
              {t("workspace.git.pull")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={busy} onClick={() => doPull(true)}>
              {t("workspace.git.pullRebase")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "pullFrom" })}>
              {t("workspace.git.pullFrom")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              disabled={busy}
              onClick={() => void repo.run(t("workspace.git.pushing"), () => pushAcpGit(workspaceId))}
            >
              {t("workspace.git.push")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={busy}
              onClick={() =>
                void repo.run(t("workspace.git.pushing"), () =>
                  pushAcpGit(workspaceId, { force: true }),
                )
              }
            >
              {t("workspace.git.pushForce")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "pushTo", force: false })}>
              {t("workspace.git.pushTo")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={busy}
              onClick={() => void repo.run(t("workspace.git.pushing"), () => pushAcpGit(workspaceId, { tags: "follow" }))}
            >
              {t("workspace.git.pushTags")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              disabled={busy}
              onClick={() => void repo.run(t("workspace.git.syncing"), () => syncAcpGit(workspaceId))}
            >
              {t("workspace.git.sync")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={busy}
              onClick={() => void repo.run(t("workspace.git.syncing"), () => syncAcpGit(workspaceId, true))}
            >
              {t("workspace.git.syncRebase")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              disabled={busy}
              onClick={() => void repo.run(t("workspace.git.fetching"), () => fetchAcpGit(workspaceId))}
            >
              {t("workspace.git.fetch")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={busy}
              onClick={() =>
                void repo.run(t("workspace.git.fetching"), () => fetchAcpGit(workspaceId, { prune: true }))
              }
            >
              {t("workspace.git.fetchPrune")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={busy}
              onClick={() =>
                void repo.run(t("workspace.git.fetching"), () => fetchAcpGit(workspaceId, { all: true }))
              }
            >
              {t("workspace.git.fetchAll")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>{t("workspace.git.branches")}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "checkout" })}>
                  {t("workspace.git.checkoutTo")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPrompt("branch")}>
                  {t("workspace.git.createBranch")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPrompt("branchFrom")}>
                  {t("workspace.git.createBranchFrom")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() => openPrompt("renameBranch", refs?.current ?? "")}
                >
                  {t("workspace.git.renameBranch")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "deleteBranch" })}>
                  {t("workspace.git.deleteBranch")}
                </DropdownMenuItem>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>{t("workspace.git.tags")}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuItem disabled={busy} onClick={() => openPrompt("tag")}>
                  {t("workspace.git.createTag")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "deleteTag" })}>
                  {t("workspace.git.deleteTag")}
                </DropdownMenuItem>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>{t("workspace.git.stash")}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() =>
                    void repo.run(t("workspace.git.stash"), () => stashAcpGit(workspaceId))
                  }
                >
                  {t("workspace.git.stash")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() =>
                    void repo.run(t("workspace.git.stash"), () =>
                      stashAcpGit(workspaceId, { include_untracked: true }),
                    )
                  }
                >
                  {t("workspace.git.stashIncludeUntracked")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() =>
                    void repo.run(t("workspace.git.stash"), () => stashAcpGit(workspaceId, { staged: true }))
                  }
                >
                  {t("workspace.git.stashStaged")}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() =>
                    void repo.run(t("workspace.git.popStash"), () => applyAcpGitStash(workspaceId, 0, true))
                  }
                >
                  {t("workspace.git.popLatest")}
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={busy}
                  onClick={() =>
                    void repo.run(t("workspace.git.applyStash"), () => applyAcpGitStash(workspaceId, 0, false))
                  }
                >
                  {t("workspace.git.applyLatest")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "popStash" })}>
                  {t("workspace.git.popStash")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "applyStash" })}>
                  {t("workspace.git.applyStash")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "dropStash" })}>
                  {t("workspace.git.dropStash")}
                </DropdownMenuItem>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
            <DropdownMenuSeparator />
            <DropdownMenuItem disabled={busy} onClick={() => openPrompt("merge")}>
              {t("workspace.git.merge")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={busy} onClick={() => openPrompt("rebase")}>
              {t("workspace.git.rebase")}
            </DropdownMenuItem>
            <DropdownMenuItem disabled={busy} onClick={() => openPrompt("cherryPick")}>
              {t("workspace.git.cherryPick")}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuSub>
              <DropdownMenuSubTrigger>{t("workspace.git.remotes")}</DropdownMenuSubTrigger>
              <DropdownMenuSubContent>
                <DropdownMenuItem disabled={busy} onClick={() => openPrompt("remote")}>
                  {t("workspace.git.addRemote")}
                </DropdownMenuItem>
                <DropdownMenuItem disabled={busy} onClick={() => openPick({ kind: "removeRemote" })}>
                  {t("workspace.git.removeRemote")}
                </DropdownMenuItem>
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      <GitQuickPickDialog
        open={pick !== null}
        onOpenChange={(open) => {
          if (!open) setPick(null);
        }}
        title={pick ? pickTitle[pick.kind] : ""}
        items={pickItems}
        onPick={runPick}
      />
      <GitPromptDialog
        open={prompt !== null}
        onOpenChange={(open) => {
          if (!open) setPrompt(null);
        }}
        title={prompt ? promptTitle[prompt.kind] : ""}
        fields={prompt ? promptFields[prompt.kind] : []}
        submitLabel={prompt ? promptTitle[prompt.kind] : ""}
        onSubmit={runPrompt}
      />
      <GitConfirmDialog
        open={confirmation !== null}
        onOpenChange={(open) => {
          if (!open) settle(false);
        }}
        title={confirmation?.title ?? ""}
        description={confirmation?.description}
        actionLabel={confirmation?.actionLabel ?? ""}
        onConfirm={async () => settle(true)}
      />
    </>
  );
}

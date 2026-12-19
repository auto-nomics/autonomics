// State of the Git tab for one workspace: the working tree, the references
// and the stash, plus `run`, which every operation goes through so that they
// run one at a time, report what `git` said and reload what they changed.
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import {
  fetchAcpGitRefs,
  fetchAcpGitStash,
  fetchAcpGitStatus,
  type AcpGitRefs,
  type AcpGitStashEntry,
  type AcpGitStatus,
} from "./git-api";
import { fetchAcpWorkspaceGit, type AcpGitInfo } from "../acp-workspace-api";

function messageOf(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

export type GitRepository = ReturnType<typeof useGitRepository>;

export function useGitRepository(workspaceId: string, reloadKey: unknown, enabled: boolean) {
  const { t } = useTranslation("acp");
  const [info, setInfo] = useState<AcpGitInfo | null | undefined>(undefined);
  const [status, setStatus] = useState<AcpGitStatus | null>(null);
  const [refs, setRefs] = useState<AcpGitRefs | null>(null);
  const [stash, setStash] = useState<AcpGitStashEntry[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [nonce, setNonce] = useState(0);
  // One operation at a time on a workspace; the label is what is running.
  const running = useRef(false);
  const lastRequest = useRef<{ reloadKey: unknown; nonce: number } | null>(null);

  useEffect(() => {
    setInfo(undefined);
    setStatus(null);
    setRefs(null);
    setStash([]);
    return () => { lastRequest.current = null; };
  }, [workspaceId]);

  useEffect(() => {
    if (!enabled) return;
    const previous = lastRequest.current;
    if (previous && Object.is(previous.reloadKey, reloadKey) && previous.nonce === nonce) return;
    const request = { reloadKey, nonce };
    lastRequest.current = request;
    setLoadError(null);
    void (async () => {
      try {
        const [nextInfo, nextStatus] = await Promise.all([
          fetchAcpWorkspaceGit(workspaceId),
          fetchAcpGitStatus(workspaceId),
        ]);
        if (lastRequest.current !== request) return;
        setInfo(nextInfo);
        setStatus(nextStatus);
      } catch (cause) {
        if (lastRequest.current !== request) return;
        setInfo(null);
        setStatus(null);
        setLoadError(messageOf(cause));
      }
    })();
  }, [enabled, workspaceId, reloadKey, nonce]);

  // References and the stash change with the working tree, but reading them
  // costs an extra walk, so they are loaded when a picker opens.
  const [refsNonce, setRefsNonce] = useState(0);
  const ensureRefs = useCallback(async () => {
    const next = await fetchAcpGitRefs(workspaceId);
    setRefs(next);
    return next;
  }, [workspaceId]);
  const ensureStash = useCallback(async () => {
    const next = await fetchAcpGitStash(workspaceId);
    setStash(next);
    return next;
  }, [workspaceId]);
  useEffect(() => {
    if (refsNonce === 0) return;
    void ensureRefs().catch(() => {});
    void ensureStash().catch(() => {});
  }, [refsNonce, ensureRefs, ensureStash]);

  /** Runs one operation: `false` when `git` refused, after saying why. */
  const run = useCallback(
    async (label: string, operation: () => Promise<unknown>): Promise<boolean> => {
      if (running.current) return false;
      running.current = true;
      setBusy(label);
      try {
        const result = await operation();
        if (typeof result === "string" && result.trim()) {
          // What a merge, rebase or cherry-pick has to say.
          toast.message(result.trim().split("\n").slice(-2).join("\n"));
        }
        return true;
      } catch (cause) {
        toast.error(messageOf(cause));
        return false;
      } finally {
        running.current = false;
        setBusy(null);
        setNonce((value) => value + 1);
        setRefsNonce((value) => value + 1);
      }
    },
    [],
  );

  return {
    info,
    status,
    refs,
    stash,
    loadError,
    busy,
    t,
    /** Reloads after a call made outside `run`. */
    reload: () => setNonce((value) => value + 1),
    ensureRefs,
    ensureStash,
    run,
  };
}

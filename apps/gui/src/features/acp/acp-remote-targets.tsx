import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { gatewayRequest } from "@/gateway";

type Host = { executor_id: string; label: string; state: string };
type Grant = Host & { workspace_ids: string[] };
type Workspace = { id: string; name: string; root_path: string };

export function AcpRemoteTargets({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation("acp");
  const [open, setOpen] = useState(false);
  const [hosts, setHosts] = useState<Host[]>([]);
  const [grants, setGrants] = useState<Grant[]>([]);
  const [executor, setExecutor] = useState("");
  const [workspaces, setWorkspaces] = useState<{ executor: string; rows: Workspace[] }>();
  const [workspace, setWorkspace] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const path = `/acp/sessions/${encodeURIComponent(sessionId)}/remote-targets`;

  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    const options = { signal: controller.signal };
    Promise.all([
      gatewayRequest("GET", "/hosts", undefined, options) as Promise<Host[]>,
      gatewayRequest("GET", path, undefined, options) as Promise<Grant[]>,
    ]).then(([registered, authorized]) => {
      setHosts(registered);
      setGrants(authorized);
    }).catch((cause: unknown) => {
      if (!controller.signal.aborted) setError(String(cause));
    });
    return () => controller.abort();
  }, [open, path]);

  useEffect(() => {
    if (!executor || !open) return;
    const controller = new AbortController();
    (gatewayRequest(
      "GET", `/hosts/${encodeURIComponent(executor)}/workspaces`,
      undefined, { signal: controller.signal },
    ) as Promise<Workspace[]>).then((rows) => setWorkspaces({ executor, rows })).catch((cause: unknown) => {
      if (!controller.signal.aborted) setError(String(cause));
    });
    return () => controller.abort();
  }, [executor, open]);

  const update = async (executorId: string, workspaceId: string, enabled: boolean) => {
    setPending(true);
    setError("");
    try {
      await gatewayRequest("PUT", path, { executor_id: executorId, workspace_id: workspaceId, enabled });
      setGrants(await gatewayRequest("GET", path) as Grant[]);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setPending(false);
    }
  };

  return (
    <div className="space-y-2">
      <Button size="xs" variant="outline" aria-expanded={open} onClick={() => {
        setError("");
        setOpen(!open);
      }}>
        {t("remoteTargets.label")}
      </Button>
      {open && (
        <div className="space-y-2">
          {error && <p role="alert" className="text-destructive">{error}</p>}
          {grants.flatMap((host) => host.workspace_ids.map((id) => (
            <div key={JSON.stringify([host.executor_id, id])} className="flex items-center justify-between gap-2">
              <span className="break-all">{host.label} · {id}</span>
              <Button size="xs" variant="outline" disabled={pending} onClick={() => void update(host.executor_id, id, false)}>
                {t("remoteTargets.revoke")}
              </Button>
            </div>
          )))}
          <label className="grid gap-1">
            {t("remoteTargets.host")}
            <select className="w-full rounded border bg-background p-1" value={executor} disabled={pending} onChange={(event) => {
              setExecutor(event.target.value);
              setWorkspace("");
              setWorkspaces(undefined);
              setError("");
            }}>
              <option value="">{t("remoteTargets.selectHost")}</option>
              {hosts.filter((host) => host.state === "ready").map((host) => (
                <option key={host.executor_id} value={host.executor_id}>{host.label}</option>
              ))}
            </select>
          </label>
          {executor && (
            <label className="grid gap-1">
              {t("remoteTargets.workspace")}
              <select className="w-full rounded border bg-background p-1" value={workspace} disabled={pending || workspaces?.executor !== executor}
                onChange={(event) => setWorkspace(event.target.value)}>
                <option value="">{t("remoteTargets.selectWorkspace")}</option>
                {workspaces?.executor === executor && workspaces.rows.map((row) => (
                  <option key={row.id} value={row.id}>{row.name} · {row.root_path}</option>
                ))}
              </select>
            </label>
          )}
          {executor && workspace && (
            <Button size="xs" disabled={pending || grants.some((host) => host.executor_id === executor && host.workspace_ids.includes(workspace))}
              onClick={() => void update(executor, workspace, true)}>
              {t("remoteTargets.grant")}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

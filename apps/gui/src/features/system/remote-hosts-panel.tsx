import { useCallback, useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { gatewayRequest } from "@/gateway";
import { SettingsSection } from "./settings-layout";

type Host = {
  executor_id: string;
  label: string;
  ssh_alias: string;
  state: "offline" | "connecting" | "reconnecting" | "ready" | "failed";
  error: string | null;
};

type Workspace = { id: string; name: string; root_path: string };

export function RemoteHostsPanel() {
  const { t } = useTranslation("system");
  const [hosts, setHosts] = useState<Host[]>([]);
  const [workspaces, setWorkspaces] = useState<{ hostId: string; rows: Workspace[] } | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async (signal?: AbortSignal) => {
    const rows: Host[] = await gatewayRequest("GET", "/hosts", undefined, { signal });
    setHosts(rows);
    setWorkspaces((current) =>
      rows.some((host) => host.executor_id === current?.hostId && host.state === "ready")
        ? current
        : null,
    );
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    function poll() {
      void refresh(controller.signal).catch((cause: unknown) => {
        if (!controller.signal.aborted) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      });
    }
    if (!pending) poll();
    const timer = pending ? undefined : window.setInterval(poll, 2_000);
    return () => {
      controller.abort();
      window.clearInterval(timer);
    };
  }, [pending, refresh]);

  async function run(operation: () => Promise<unknown>) {
    setPending(true);
    setError(null);
    try {
      await operation();
      return true;
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      return false;
    } finally {
      setPending(false);
    }
  }

  async function register(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = Object.fromEntries(new FormData(form));
    if (await run(() => gatewayRequest("POST", "/hosts", fields))) form.reset();
  }

  return (
    <SettingsSection heading={t("config.tabs.remoteHosts")}>
      <form className="grid gap-3 rounded-lg border p-4" onSubmit={register}>
        <label className="grid gap-1 text-sm">{t("remoteHosts.name")}<Input name="label" required /></label>
        <label className="grid gap-1 text-sm">{t("remoteHosts.alias")}<Input name="ssh_alias" required /></label>
        <label className="grid gap-1 text-sm">{t("remoteHosts.executor")}<Input name="executor_id" required /></label>
        <label className="grid gap-1 text-sm">{t("remoteHosts.socket")}<Input name="socket" required /></label>
        <Button className="justify-self-start" type="submit" disabled={pending}>{t("remoteHosts.add")}</Button>
      </form>
      {error && <p role="alert" className="mt-3 text-sm text-destructive">{error}</p>}
      {hosts.map((host) => {
        const path = `/hosts/${encodeURIComponent(host.executor_id)}`;
        const connected = host.state === "ready" || host.state === "connecting" || host.state === "reconnecting";
        return (
          <section key={host.executor_id} className="mt-3 grid gap-2 rounded-lg border p-4">
            <div className="flex flex-wrap items-center gap-2">
              <strong>{host.label}</strong>
              <span className="text-sm text-muted-foreground">{host.ssh_alias} · {t(`remoteHosts.${host.state}`)}</span>
            </div>
            {host.error && <p className="text-sm text-destructive">{host.error}</p>}
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" disabled={pending} onClick={() => {
                void run(() => gatewayRequest("POST", `${path}/${connected ? "disconnect" : "connect"}`));
              }}>
                {t(connected ? "remoteHosts.disconnect" : "remoteHosts.connect")}
              </Button>
              <Button size="sm" variant="outline" disabled={pending || host.state !== "ready"} onClick={() => {
                void run(async () => {
                  const rows: Workspace[] = await gatewayRequest("GET", `${path}/workspaces`);
                  setWorkspaces({ hostId: host.executor_id, rows });
                });
              }}>
                {t("remoteHosts.workspaces")}
              </Button>
              <Button size="sm" variant="ghost" disabled={pending} onClick={() => {
                void run(() => gatewayRequest("DELETE", path));
              }}>
                {t("remoteHosts.remove")}
              </Button>
            </div>
            {workspaces?.hostId === host.executor_id && (workspaces.rows.length ? (
              <ul className="grid gap-2 text-sm">
                {workspaces.rows.map((workspace) => (
                  <li key={workspace.id}>
                    {workspace.name} <span className="break-all text-muted-foreground">{workspace.root_path}</span>
                  </li>
                ))}
              </ul>
            ) : <p className="text-sm text-muted-foreground">{t("remoteHosts.empty")}</p>)}
          </section>
        );
      })}
    </SettingsSection>
  );
}

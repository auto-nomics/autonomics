import { useEffect, useState } from "react";
import { Download, RotateCcw, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { gatewayRequest } from "@/gateway";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useEditorContextSnapshot } from "@/app/workbench/editor-context-snapshots";
import type { EditorRef } from "@/app/workbench/workbench-store";

type PluginSource = { git: string | null; rev: string | null; path: string | null; local_commit: string | null; local_digest: string | null };
export type InstalledPlugin = {
  name: string;
  status: string;
  image: string | null;
  kinds: string[];
  source: PluginSource | null;
  registered: boolean;
};

type InstallSource = "git" | "directory";

function PluginContextBridge({ editorId, scope, names }: { editorId: string; scope: string; names: string }) {
  useEditorContextSnapshot(editorId, { scope, names });
  return null;
}

/**
 * Plugin management only: list, install a finished plugin, roll back, uninstall.
 * Developing a plugin is the agent's job, so nothing here edits a workspace.
 */
export function PluginManager({ editor, embedded = false }: { editor?: EditorRef; embedded?: boolean }) {
  const { t } = useTranslation("projects");
  const [plugins, setPlugins] = useState<InstalledPlugin[]>([]);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [installing, setInstalling] = useState(false);
  const [source, setSource] = useState<InstallSource>("directory");
  const [name, setName] = useState("");
  const [remote, setRemote] = useState("");
  const [commit, setCommit] = useState("");
  const [directory, setDirectory] = useState("");
  const names = plugins.map((plugin) => plugin.name).join(", ");

  const refresh = async () => {
    try {
      const list = await gatewayRequest("GET", "/plugins");
      setPlugins(list.plugins ?? []);
      setError("");
    } catch (cause: unknown) {
      setError(String((cause as { message?: string } | null)?.message ?? cause));
    }
  };
  useEffect(() => { void refresh(); }, []);

  const run = async (label: string, action: () => Promise<void>) => {
    setBusy(label); setError(""); setNotice("");
    try { await action(); await refresh(); }
    catch (cause: unknown) { setError(String((cause as { message?: string } | null)?.message ?? cause)); }
    finally { setBusy(""); }
  };

  const install = () => {
    const target = name.trim();
    const body = source === "git" ? { git: { remote: remote.trim(), commit: commit.trim() } } : { directory: directory.trim() };
    void run(target, async () => {
      await gatewayRequest("POST", `/plugins/${encodeURIComponent(target)}/install`, body);
      setNotice(t("pluginManager.installedNotice", { name: target }));
      setInstalling(false); setName(""); setRemote(""); setCommit(""); setDirectory("");
    });
  };
  const act = (plugin: string, action: "uninstall" | "rollback") =>
    void run(plugin, async () => {
      await gatewayRequest("POST", `/plugins/${encodeURIComponent(plugin)}/${action}`);
      setNotice(t(action === "uninstall" ? "pluginManager.uninstalledNotice" : "pluginManager.rolledBackNotice", { name: plugin }));
    });

  const describe = (plugin: InstalledPlugin) => {
    const item = plugin.source;
    if (item?.git) return t("pluginManager.sourceGit", { remote: item.git, rev: (item.rev ?? "").slice(0, 12) });
    if (item?.path) return t("pluginManager.sourceSnapshot", { path: item.path });
    return t("pluginManager.sourceNone");
  };

  if (embedded) {
    return (
      <section aria-label={t("pluginManager.ariaLabel")} className="space-y-4">
        {editor && <PluginContextBridge editorId={editor.id} scope={t("pluginManager.contextScope")} names={names} />}
        <div className="flex flex-wrap items-end justify-between gap-2 px-1">
          <div className="min-w-0">
            <h2 className="text-[15px] font-semibold tracking-tight text-foreground">{t("pluginManager.title")}</h2>
            <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">{t("pluginManager.description")}</p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button size="sm" variant="secondary" disabled={!!busy} onClick={() => void refresh()}>{t("pluginManager.refresh")}</Button>
            <Button size="sm" disabled={!!busy} onClick={() => setInstalling(!installing)}><Download />{t("pluginManager.install")}</Button>
          </div>
        </div>
        {error && <div role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-2.5 text-sm text-destructive">{error}</div>}
        {notice && <div role="status" className="rounded-lg border border-border/70 bg-card px-4 py-2.5 text-xs text-foreground">{notice}</div>}
        {installing && (
          <form onSubmit={(event) => { event.preventDefault(); install(); }} className="grid gap-3 rounded-xl border border-border/70 bg-card p-5 sm:grid-cols-2">
            <label className="grid gap-1.5 text-xs text-muted-foreground">{t("pluginManager.nameLabel")}<Input required pattern="[a-z][a-z0-9-]*[a-z0-9]|[a-z]" value={name} onChange={(event) => setName(event.target.value)} placeholder="my-plugin" /></label>
            <label className="grid gap-1.5 text-xs text-muted-foreground">{t("pluginManager.sourceKindLabel")}<select className="h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground" value={source} onChange={(event) => setSource(event.target.value as InstallSource)}><option value="directory">{t("pluginManager.sourceDirectoryLabel")}</option><option value="git">{t("pluginManager.sourceGitLabel")}</option></select></label>
            {source === "git" ? <>
              <label className="grid gap-1.5 text-xs text-muted-foreground">{t("pluginManager.remoteLabel")}<Input required value={remote} onChange={(event) => setRemote(event.target.value)} placeholder="https://github.com/owner/plugin.git" /></label>
              <label className="grid gap-1.5 text-xs text-muted-foreground">{t("pluginManager.commitLabel")}<Input required pattern="[0-9a-fA-F]{40}" value={commit} onChange={(event) => setCommit(event.target.value)} placeholder="40-hex commit SHA" /></label>
            </> : <label className="grid gap-1.5 text-xs text-muted-foreground sm:col-span-2">{t("pluginManager.directoryLabel")}<Input required value={directory} onChange={(event) => setDirectory(event.target.value)} placeholder="/mnt/plugins/my-plugin" /></label>}
            <div className="flex justify-end gap-2 sm:col-span-2"><Button size="sm" type="button" variant="ghost" onClick={() => setInstalling(false)}>{t("pluginManager.cancel")}</Button><Button disabled={!!busy} size="sm" type="submit">{t("pluginManager.installSubmit")}</Button></div>
          </form>
        )}
        <div className="overflow-hidden rounded-xl border border-border/70 bg-card divide-y divide-border/60">
          {plugins.length === 0 && <p className="px-5 py-6 text-center text-sm text-muted-foreground">{t("pluginManager.empty")}</p>}
          {plugins.map((plugin) => (
            <div key={plugin.name} data-installed-plugin={plugin.name} className="flex flex-wrap items-center gap-3 px-5 py-3.5 text-sm">
              <div className="min-w-0 flex-1 basis-48">
                <div className="flex items-center gap-2"><span className="truncate font-medium">{plugin.name}</span><span className={`rounded px-1.5 py-0.5 text-[10px] ${plugin.registered ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400" : "bg-muted text-muted-foreground"}`}>{plugin.registered ? t("pluginManager.registered") : t("pluginManager.unregistered")}</span></div>
                <div className="mt-0.5 text-xs text-muted-foreground">{t("pluginManager.installed", { status: plugin.status })} · {describe(plugin)}</div>
                {plugin.image && <div className="truncate text-[10px] text-muted-foreground" title={plugin.image}>{plugin.image}</div>}
                {!!plugin.kinds.length && <div className="text-xs text-muted-foreground">{plugin.kinds.join(" · ")}</div>}
              </div>
              <Button size="sm" variant="ghost" aria-label={t("pluginManager.rollbackLabel", { name: plugin.name })} title={t("pluginManager.rollbackTitle")} disabled={!!busy} onClick={() => act(plugin.name, "rollback")}><RotateCcw /></Button>
              <Button size="sm" variant="ghost" aria-label={t("pluginManager.uninstallLabel", { name: plugin.name })} title={t("pluginManager.uninstallTitle")} disabled={!!busy} onClick={() => act(plugin.name, "uninstall")}><Trash2 /></Button>
            </div>
          ))}
        </div>
      </section>
    );
  }

  return <section aria-label={t("pluginManager.ariaLabel")} className="flex min-h-0 min-w-0 flex-1 flex-col">
    {editor && <PluginContextBridge editorId={editor.id} scope={t("pluginManager.contextScope")} names={names} />}
    <header className="flex shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2">
      <h1 className="mr-auto text-sm font-semibold">{t("pluginManager.title")}</h1>
      <Button size="sm" variant="outline" disabled={!!busy} onClick={() => void refresh()}>{t("pluginManager.refresh")}</Button>
      <Button size="sm" disabled={!!busy} onClick={() => setInstalling(!installing)}><Download />{t("pluginManager.install")}</Button>
    </header>
    <p className="border-b px-4 py-2 text-xs text-muted-foreground">{t("pluginManager.description")}</p>
    {error && <div role="alert" className="border-b border-destructive/30 bg-destructive/10 px-4 py-2 text-sm text-destructive">{error}</div>}
    {notice && <div role="status" className="border-b px-4 py-2 text-xs">{notice}</div>}
    {installing && <form onSubmit={(event) => { event.preventDefault(); install(); }} className="grid gap-2 border-b bg-muted/30 p-4 sm:grid-cols-2">
      <label className="grid gap-1 text-xs">{t("pluginManager.nameLabel")}<Input required pattern="[a-z][a-z0-9-]*[a-z0-9]|[a-z]" value={name} onChange={(event) => setName(event.target.value)} placeholder="my-plugin" /></label>
      <label className="grid gap-1 text-xs">{t("pluginManager.sourceKindLabel")}<select className="h-9 rounded-md border bg-background px-2 text-sm" value={source} onChange={(event) => setSource(event.target.value as InstallSource)}><option value="directory">{t("pluginManager.sourceDirectoryLabel")}</option><option value="git">{t("pluginManager.sourceGitLabel")}</option></select></label>
      {source === "git" ? <>
        <label className="grid gap-1 text-xs">{t("pluginManager.remoteLabel")}<Input required value={remote} onChange={(event) => setRemote(event.target.value)} placeholder="https://github.com/owner/plugin.git" /></label>
        <label className="grid gap-1 text-xs">{t("pluginManager.commitLabel")}<Input required pattern="[0-9a-fA-F]{40}" value={commit} onChange={(event) => setCommit(event.target.value)} placeholder="40-hex commit SHA" /></label>
      </> : <label className="grid gap-1 text-xs sm:col-span-2">{t("pluginManager.directoryLabel")}<Input required value={directory} onChange={(event) => setDirectory(event.target.value)} placeholder="/mnt/plugins/my-plugin" /></label>}
      <div className="flex gap-2 sm:col-span-2"><Button disabled={!!busy} size="sm" type="submit">{t("pluginManager.installSubmit")}</Button><Button size="sm" type="button" variant="ghost" onClick={() => setInstalling(false)}>{t("pluginManager.cancel")}</Button></div>
    </form>}
    <div className="min-h-0 flex-1 overflow-y-auto p-4">
      {plugins.length === 0 && <p className="py-8 text-center text-sm text-muted-foreground">{t("pluginManager.empty")}</p>}
      {plugins.map((plugin) => <div key={plugin.name} data-installed-plugin={plugin.name} className="flex flex-wrap items-center gap-2 border-b py-3 text-sm">
        <div className="min-w-0 flex-1 basis-48">
          <div className="flex items-center gap-2"><span className="truncate font-medium">{plugin.name}</span><span className={`rounded px-1.5 py-0.5 text-[10px] ${plugin.registered ? "bg-emerald-500/15 text-emerald-600" : "bg-muted text-muted-foreground"}`}>{plugin.registered ? t("pluginManager.registered") : t("pluginManager.unregistered")}</span></div>
          <div className="text-xs text-muted-foreground">{t("pluginManager.installed", { status: plugin.status })} · {describe(plugin)}</div>
          {plugin.image && <div className="truncate text-[10px] text-muted-foreground" title={plugin.image}>{plugin.image}</div>}
          {!!plugin.kinds.length && <div className="text-xs text-muted-foreground">{plugin.kinds.join(" · ")}</div>}
        </div>
        <Button size="sm" variant="ghost" aria-label={t("pluginManager.rollbackLabel", { name: plugin.name })} title={t("pluginManager.rollbackTitle")} disabled={!!busy} onClick={() => act(plugin.name, "rollback")}><RotateCcw /></Button>
        <Button size="sm" variant="ghost" aria-label={t("pluginManager.uninstallLabel", { name: plugin.name })} title={t("pluginManager.uninstallTitle")} disabled={!!busy} onClick={() => act(plugin.name, "uninstall")}><Trash2 /></Button>
      </div>)}
    </div>
  </section>;
}

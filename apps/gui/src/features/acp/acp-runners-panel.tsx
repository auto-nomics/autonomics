import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { GatewayHttpError } from "@/gateway";
import { checkAcpRunner, fetchAcpRunners, installAcpRunner, restoreAcpRunner } from "./acp-api";
import type { HarnessConfig, PackageRunner, RunnerOffer, RunnerStatus } from "./acp-types";

export function AcpRunnersPanel({
  harnesses,
  onChanged,
}: {
  harnesses: HarnessConfig[];
  onChanged: () => Promise<void>;
}) {
  const { t } = useTranslation("acp", { keyPrefix: "harnesses.runners" });
  const [statuses, setStatuses] = useState<RunnerStatus[]>([]);
  const [offers, setOffers] = useState<Partial<Record<PackageRunner, RunnerOffer>>>({});
  const [busy, setBusy] = useState<PackageRunner | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);

  const update = (next: RunnerStatus) => {
    setStatuses((previous) =>
      previous.map((item) => item.runner === next.runner && item.revision <= next.revision ? next : item),
    );
  };

  useEffect(() => {
    let active = true;
    void fetchAcpRunners().then(
      (items) => {
        if (!active) return;
        setStatuses((previous) => items.map((item) =>
          previous.find((old) => old.runner === item.runner && old.revision > item.revision) ?? item,
        ));
      },
      (cause: unknown) => {
        if (active && !(cause instanceof GatewayHttpError && cause.status === 404)) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      },
    );
    return () => { active = false; };
  }, [harnesses, reload]);

  const run = async (
    status: RunnerStatus,
    operation: "check" | "install" | "restore",
    offer?: RunnerOffer,
  ) => {
    if (busy) return;
    setBusy(status.runner);
    setError(null);
    try {
      if (operation === "check") {
        const next = await checkAcpRunner(status.runner);
        update(next.current);
        setOffers((previous) => ({ ...previous, [status.runner]: next }));
        return;
      }
      const next = operation === "restore"
        ? await restoreAcpRunner(status.runner, status.revision)
        : offer && await installAcpRunner(status.runner, status.revision, offer.release);
      if (!next) return;
      update(next);
      setOffers((previous) => ({ ...previous, [status.runner]: undefined }));
      await onChanged();
    } catch (cause) {
      if (cause instanceof GatewayHttpError && cause.status === 409) {
        setOffers((previous) => ({ ...previous, [status.runner]: undefined }));
        setError(t("conflict"));
        setReload((value) => value + 1);
      } else {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      setBusy(null);
    }
  };

  if (statuses.length === 0 && !error) return null;
  return (
    <section aria-label={t("title")} className="space-y-2">
      <h3 className="text-sm font-semibold tracking-tight">{t("title")}</h3>
      <div className="divide-y divide-border/60 rounded-xl bg-card ring-1 ring-foreground/10">
        {statuses.map((status) => {
          const candidate = offers[status.runner];
          const offer = candidate?.current.revision === status.revision ? candidate : undefined;
          const runtime = status.runner === "npx" ? "Node.js" : "uv";
          return (
            <div key={status.runner} className="flex flex-wrap items-center justify-between gap-3 px-4 py-3" aria-busy={busy === status.runner}>
              <div className="min-w-0 space-y-1">
                <h4 className="text-sm font-medium">{status.runner}</h4>
                <p className="text-xs text-muted-foreground">
                  {status.installed ? t("managed", {
                    runtime,
                    release: status.installed.release,
                    runnerVersion: status.installed.runner_version,
                  }) : t(status.system_available ? "system" : status.supported ? "missing" : "unsupported")}
                </p>
                {offer && !offer.update_available && (
                  <p role="status" className="text-xs text-muted-foreground">{t("current")}</p>
                )}
              </div>
              <div className="flex flex-wrap gap-2">
                {status.supported && (
                  <Button type="button" size="sm" variant="outline" disabled={!!busy}
                    onClick={() => void run(status, "check")}>
                    {busy === status.runner ? t("working") : t("check", { runner: status.runner })}
                  </Button>
                )}
                {offer?.update_available && (
                  <Button type="button" size="sm" disabled={!!busy}
                    onClick={() => void run(status, "install", offer)}>
                    {t(status.installed ? "update" : "install", { runtime, release: offer.release })}
                  </Button>
                )}
                {status.previous && (
                  <Button type="button" size="sm" variant="outline" disabled={!!busy}
                    onClick={() => void run(status, "restore")}>
                    {t("restore", { runtime, release: status.previous.release })}
                  </Button>
                )}
              </div>
            </div>
          );
        })}
      </div>
      {error && (
        <div className="flex flex-wrap items-center gap-2">
          <p role="alert" className="break-words text-xs text-destructive">{error}</p>
          {statuses.length === 0 && (
            <Button type="button" size="sm" variant="outline" onClick={() => {
              setError(null);
              setReload((value) => value + 1);
            }}>{t("retry")}</Button>
          )}
        </div>
      )}
    </section>
  );
}

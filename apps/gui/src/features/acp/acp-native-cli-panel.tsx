import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { GatewayHttpError } from "@/gateway";
import { checkAcpNativeCli, deployAcpNativeCli } from "./acp-api";
import type { HarnessConfig, NativeCliOffer } from "./acp-types";

export type NativeCliPanelProps = {
  id: string;
  harness?: HarnessConfig;
  onDeployed: (saved: HarnessConfig) => Promise<void>;
  onConflict: () => Promise<void>;
};

export function AcpNativeCliPanel({ id, harness, onDeployed, onConflict }: NativeCliPanelProps) {
  const { t } = useTranslation("acp", { keyPrefix: "harnesses.nativeCli" });
  const [result, setResult] = useState<{ offer: NativeCliOffer; context: string } | null>(null);
  const [busy, setBusy] = useState<"check" | "deploy" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const context = JSON.stringify([id, harness?.id, harness?.launch_revision]);
  const offer = result?.context === context ? result.offer : null;

  const run = async (operation: "check" | "deploy") => {
    if (busy) return;
    setBusy(operation);
    setError(null);
    try {
      if (operation === "check") {
        setResult(null);
        const next = await checkAcpNativeCli(id, harness?.id);
        setResult({ context, offer: next });
      } else if (offer?.update_available) {
        const saved = await deployAcpNativeCli(id, offer, harness);
        setResult(null);
        await onDeployed(saved);
      }
    } catch (cause) {
      if (cause instanceof GatewayHttpError && cause.status === 409) {
        setResult(null);
        setError(t("conflict"));
        await onConflict();
      } else {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      setBusy(null);
    }
  };

  return (
    <section aria-label={t("title")} className="mb-4 space-y-2 rounded-lg border border-border/60 bg-muted/20 p-3 text-xs">
      <h4 className="font-medium text-foreground">{t("title")}</h4>
      {offer && (
        <div role="status" className="space-y-1 text-muted-foreground">
          <p>{t("offer", { version: offer.version, source: offer.source })}</p>
          {offer.configured_version && <p>{t("installed", { version: offer.configured_version })}</p>}
          {!offer.update_available && <p>{t("current")}</p>}
        </div>
      )}
      <div className="flex flex-wrap gap-2" aria-busy={busy !== null}>
        <Button type="button" size="sm" variant="outline" disabled={!!busy}
          onClick={() => void run("check")}>
          {busy === "check" ? t("checking") : t("check")}
        </Button>
        {offer?.update_available && (
          <Button type="button" size="sm" disabled={!!busy} onClick={() => void run("deploy")}>
            {busy === "deploy" ? t("deploying")
              : t(offer.configured_version ? "upgrade" : "install", { version: offer.version })}
          </Button>
        )}
      </div>
      {error && <p role="alert" className="break-words text-destructive">{error}</p>}
    </section>
  );
}

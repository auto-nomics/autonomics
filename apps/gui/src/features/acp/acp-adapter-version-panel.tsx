import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { GatewayHttpError } from "@/gateway";
import {
  applyAcpAdapterVersion,
  checkAcpAdapterVersion,
  fetchAcpAdapterVersion,
  probeAcpHarness,
  restoreAcpAdapterVersion,
} from "./acp-api";
import type { AdapterReleaseCheck, AdapterVersionState, HarnessConfig } from "./acp-types";

type Operation = "check" | "apply" | "deploy" | "restore" | "verify";

export function AcpAdapterVersionPanel({
  harness,
  onChanged,
  onConflict,
}: {
  harness: HarnessConfig;
  onChanged: (revision: number) => Promise<void>;
  onConflict: () => Promise<void>;
}) {
  const { t } = useTranslation("acp", { keyPrefix: "harnesses.adapterVersion" });
  const [current, setCurrent] = useState<AdapterVersionState | null>(null);
  const [release, setRelease] = useState<AdapterReleaseCheck | null>(null);
  const [operation, setOperation] = useState<Operation | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const id = harness.id;

  useEffect(() => {
    let active = true;
    void fetchAcpAdapterVersion(harness.id).then(
      (state) => {
        if (!active) return;
        // An overview request may finish while an update is being applied.
        setCurrent((previous) => previous && previous.revision > state.revision ? previous : state);
        setLoadError(null);
      },
      (cause: unknown) => {
        if (!active) return;
        if (cause instanceof GatewayHttpError && [400, 404].includes(cause.status)) {
          setCurrent(null);
          setLoadError(null);
        } else {
          setLoadError(cause instanceof Error ? cause.message : String(cause));
        }
      },
    );
    return () => { active = false; };
  }, [harness, reload]);

  const run = async (action: Operation) => {
    if (!current || operation) return;
    setOperation(action);
    setError(null);
    try {
      if (action === "check") {
        setRelease(null);
        const result = await checkAcpAdapterVersion(id);
        setCurrent((previous) =>
          previous && previous.revision >= result.current.revision ? previous : result.current,
        );
        setRelease(result);
      } else if (action === "verify") {
        const probe = await probeAcpHarness(id);
        if (!probe.ok) setError(probe.error ?? t("failed"));
        setReload((value) => value + 1);
      } else {
        let next: AdapterVersionState;
        if (action === "restore") {
          next = await restoreAcpAdapterVersion(id, current.revision);
        } else {
          if (!candidate) return;
          next = await applyAcpAdapterVersion(id, current.revision, candidate.candidate_version, action === "deploy");
        }
        setRelease(null);
        setCurrent(next);
        await onChanged(next.revision);
      }
    } catch (cause) {
      if (cause instanceof GatewayHttpError && cause.status === 409) {
        setRelease(null);
        setReload((value) => value + 1);
        setError(t("conflict"));
        await onConflict();
      } else {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      setOperation(null);
    }
  };

  if (!current && !loadError) return null;
  const candidate = release?.current.revision === current?.revision ? release : null;
  const verification = current?.verification;
  const verified = verification && "Verified" in verification ? verification.Verified : null;
  const failure = verification && "Failed" in verification ? verification.Failed.error : null;
  const canApply = candidate?.status === "available" && (!current?.previous_version || !!verified);

  return (
    <section aria-label={t("title")} className="mb-4 space-y-2 rounded-lg border border-border/60 bg-muted/20 p-3 text-xs">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <h4 className="font-medium text-foreground">{t("title")}</h4>
        {current && <span className="break-all font-mono text-muted-foreground">{current.package}</span>}
      </div>
      {current && (
        <>
          <dl className="flex flex-wrap gap-x-5 gap-y-2">
            <div>
              <dt className="text-muted-foreground">{t("configured")}</dt>
              <dd>{current.configured_version ?? t("unpinned")}</dd>
            </div>
            {candidate && (
              <div>
                <dt className="text-muted-foreground">{t(current.runner === "uvx" ? "pythonCandidate" : "candidate")}</dt>
                <dd>{candidate.candidate_version}</dd>
              </div>
            )}
            {current.configured_version && (
              <div>
                <dt className="text-muted-foreground">{t("verification")}</dt>
                <dd>{verified ? t("verified") : failure ? t("failed") : t("pending")}</dd>
              </div>
            )}
            {verified?.reported_version && (
              <div>
                <dt className="text-muted-foreground">{t("reported")}</dt>
                <dd>{verified.reported_version}</dd>
              </div>
            )}
          </dl>
          <div className="flex flex-wrap gap-2" aria-busy={operation !== null}>
            <Button type="button" size="sm" variant="outline" disabled={!!operation} onClick={() => void run("check")}>
              {operation === "check" ? t("checking") : t("check")}
            </Button>
            {canApply && (
              <Button type="button" size="sm" disabled={!!operation} onClick={() => void run("apply")}>
                {t(current.configured_version ? "apply" : "pin", { version: candidate.candidate_version })}
              </Button>
            )}
            {canApply && (
              <Button type="button" size="sm" variant="outline" disabled={!!operation} onClick={() => void run("deploy")}>
                {operation === "deploy" ? t("deploying") : t("deploy", { version: candidate.candidate_version })}
              </Button>
            )}
            {current.configured_version && (
              <Button type="button" size="sm" variant="outline" disabled={!!operation} onClick={() => void run("verify")}>
                {operation === "verify" ? t("verifying") : t("verify")}
              </Button>
            )}
            {current.previous_version && (
              <Button type="button" size="sm" variant="outline" disabled={!!operation} onClick={() => void run("restore")}>
                {t("restore", { version: current.previous_version })}
              </Button>
            )}
          </div>
          <div role="status" className="space-y-1 text-muted-foreground">
            {candidate && <p>{t(canApply ? "applyHint" : candidate.status === "available" ? "verifyOrRestore" : candidate.status)}</p>}
            {current.configured_version && !verified && <p>{t("verifyHint")}</p>}
          </div>
        </>
      )}
      {(error || failure || loadError) && (
        <p role="alert" className="break-words text-destructive">{error ?? failure ?? loadError}</p>
      )}
      {loadError && (
        <Button type="button" size="sm" variant="outline" onClick={() => setReload((value) => value + 1)}>
          {t("retry")}
        </Button>
      )}
    </section>
  );
}

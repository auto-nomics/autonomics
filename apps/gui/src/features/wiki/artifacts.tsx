import { useEffect, useState } from "react";
import { gatewayRequest } from "@/gateway";
import { Badge } from "@/components/ui/badge";

export type Artifact = {
  id: string;
  entry_id: string;
  cell_id: string | null;
  step_id: string | null;
  kind: string;
  label: string;
  uri: string | null;
  run_id: string | null;
  agent: string;
  superseded_by: string | null;
  created_at: number;
};

const KIND_LABELS: Record<string, string> = { file: "文件", flow_run: "流程运行", entry: "词条" };

/** Artifacts of one persisted cell, reloaded every five seconds. */
export function useArtifacts(cellId: string) {
  const [artifacts, setArtifacts] = useState<Artifact[]>([]);
  useEffect(() => {
    if (!cellId) {
      setArtifacts([]);
      return;
    }
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const response = await gatewayRequest("GET", `/wiki/artifacts?cell_id=${encodeURIComponent(cellId)}`);
        if (!stopped) setArtifacts(response.artifacts ?? []);
      } catch {
        // Keep the last list; the next poll retries.
      } finally {
        if (!stopped) timer = setTimeout(refresh, 5000);
      }
    }
    void refresh();
    return () => { stopped = true; clearTimeout(timer); };
  }, [cellId]);
  return artifacts;
}

export function ArtifactList({ artifacts }: { artifacts: Artifact[] }) {
  return artifacts.length ? <ul className="space-y-1.5">{artifacts.map(artifact => <li key={artifact.id}
      className="space-y-1 rounded-lg border bg-card/60 px-3 py-2 text-sm">
    <div className="flex items-center justify-between gap-2">
      <span className="min-w-0 flex-1 truncate font-medium text-foreground">{artifact.label}</span>
      <Badge variant="secondary" className="h-4.5 shrink-0 px-1.5 text-[11px] font-normal">
        {KIND_LABELS[artifact.kind] ?? artifact.kind}
      </Badge>
      {artifact.superseded_by && <Badge variant="outline" className="h-4.5 shrink-0 px-1.5 text-[11px] font-normal text-muted-foreground">
        已被重跑取代
      </Badge>}
    </div>
    {artifact.uri && <p className="break-all font-mono text-xs text-muted-foreground">{artifact.uri}</p>}
    {artifact.run_id && <p className="break-all text-xs text-muted-foreground">运行 {artifact.run_id}</p>}
  </li>)}</ul> : null;
}

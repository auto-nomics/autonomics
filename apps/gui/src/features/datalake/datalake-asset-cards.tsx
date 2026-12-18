// Data-asset cards embedded in a Wiki entry's side panel (reverse index).
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Database, GitBranch, HardDrive } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { openEditor } from "@/app/workbench/workbench-store";
import { fetchWikiDatalakeAssets, type DatalakeAssetSummary } from "./datalake-api";

export function openDataLakeAsset(assetId: string): void {
  openEditor({ kind: "datalake", params: { assetId } });
}

export function DataLakeAssetCards({
  entryId,
  onOpenAsset = openDataLakeAsset,
}: {
  entryId: string;
  onOpenAsset?: (assetId: string) => void;
}) {
  const { t } = useTranslation("datalake");
  const [assets, setAssets] = useState<DatalakeAssetSummary[]>([]);

  useEffect(() => {
    let active = true;
    void fetchWikiDatalakeAssets(entryId)
      .then((found) => {
        if (active) setAssets(found);
      })
      .catch(() => {
        if (active) setAssets([]);
      });
    return () => {
      active = false;
    };
  }, [entryId]);

  if (!assets.length) return null;

  return (
    <section className="mt-4 border-t pt-4" data-testid="wiki-datalake-assets">
      <div className="mb-2 flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
        <Database className="size-3.5" />
        <span>{t("cards.heading")}</span>
        <span className="text-muted-foreground/70">{assets.length}</span>
      </div>
      <div className="space-y-1.5">
        {assets.map((asset) => (
          <button
            key={asset.id}
            type="button"
            className="w-full rounded-md border p-2 text-left text-xs transition-colors hover:bg-accent"
            title={asset.logical_uri}
            onClick={() => onOpenAsset(asset.id)}
          >
            <div className="flex items-center gap-1.5">
              <span className="min-w-0 flex-1 truncate font-medium">{asset.title}</span>
              <Badge variant="outline" className="shrink-0 px-1 py-0 text-[9px]">{asset.kind}</Badge>
            </div>
            <div className="mt-1 truncate font-mono text-[10px] text-muted-foreground">{asset.logical_uri}</div>
            <div className="mt-1 flex items-center gap-2 text-[10px] text-muted-foreground">
              <span className="inline-flex items-center gap-0.5"><GitBranch className="size-3" />v{asset.latest_version}</span>
              <span className="inline-flex items-center gap-0.5"><HardDrive className="size-3" />{t("cards.replicas", { count: asset.locations.length })}</span>
              {asset.network_zones.length > 0 && <span className="truncate">{asset.network_zones.join(", ")}</span>}
            </div>
          </button>
        ))}
      </div>
      <Button
        size="xs"
        variant="ghost"
        className="mt-2 w-full"
        onClick={() => openEditor({ kind: "datalake", params: { wikiEntryId: entryId } })}
      >
        {t("cards.browse")}
      </Button>
    </section>
  );
}

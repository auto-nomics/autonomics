import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, Plus, Paperclip } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogDescription } from "@/components/ui/dialog";
import { contextKindLabel, resourceKey, type ContextResource } from "./context-model";
import { DraftAttachmentChip } from "./draft-context-attachments";

type Basket = {
  resources: ContextResource[];
  available: boolean;
  revealVersion: number;
  contextLabel: string;
  add: (resource: ContextResource) => void;
  remove: (resource: ContextResource) => void;
  clear: () => void;
  clearSent: (sent: ContextResource[]) => void;
  forScope: (scope: string | null, label: string) => Basket;
};
const BasketContext = createContext<Basket | null>(null);
export const useContextBasket = () => useContext(BasketContext);

/** Kept above the module views, scoped to the agent AND context. Browsing
 * never implicitly adds resources. Snapshots stay stable until re-added. */
export function ContextBasketProvider({ scope, contextLabel, onAdd, children }: {
  scope: string | null; contextLabel: string; onAdd: () => void; children: ReactNode;
}) {
  const [revealVersion, setRevealVersion] = useState(0);
  const [baskets, setBaskets] = useState<Record<string, ContextResource[]>>({});
  // `value` must be memoized: the provider sits above the whole workbench,
  // which re-renders on every streaming token, and a fresh basket object per
  // render would re-render every useContextBasket consumer with it.
  const value = useMemo<Basket>(() => {
    const forScope = (targetScope: string | null, label: string): Basket => {
      const resources = targetScope ? baskets[targetScope] ?? [] : [];
      const update = (transform: (current: ContextResource[]) => ContextResource[]) => {
        if (targetScope) setBaskets(current => ({ ...current, [targetScope]: transform(current[targetScope] ?? []) }));
      };
      return {
        resources, available: Boolean(targetScope), contextLabel: label, revealVersion, forScope,
        add: resource => {
          update(current => [...current.filter(item => resourceKey(item) !== resourceKey(resource)), resource]);
          setRevealVersion(version => version + 1);
          onAdd();
        },
        remove: resource => update(current => current.filter(item => resourceKey(item) !== resourceKey(resource))),
        clear: () => update(() => []),
        clearSent: sent => update(current => current.filter(item => !sent.includes(item))),
      };
    };
    return forScope(scope, contextLabel);
  }, [baskets, revealVersion, scope, contextLabel, onAdd]);
  return <BasketContext.Provider value={value}>{children}</BasketContext.Provider>;
}

/** Select another agent's basket while sharing the same underlying store. */
export function ContextBasketScope({ scope, label, children }: { scope: string | null; label: string; children: ReactNode }) {
  const parent = useContext(BasketContext);
  const value = useMemo(() => parent?.forScope(scope, label) ?? null, [parent, scope, label]);
  return <BasketContext.Provider value={value}>{children}</BasketContext.Provider>;
}

export function AddToContext({ resource }: { resource: ContextResource }) {
  const { t } = useTranslation("context");
  const basket = useContextBasket();
  if (!basket) return null;
  const added = basket.resources.some(item => resourceKey(item) === resourceKey(resource));
  return <Button size="xs" variant="outline" disabled={!basket.available}
    title={basket.available ? t("addToContext.addTitle", { scope: resource.scope, label: basket.contextLabel }) : t("addToContext.needContext")}
    onClick={() => basket.add(resource)}>
    {added ? <Check data-icon="inline-start" /> : <Plus data-icon="inline-start" />}
    {added ? t("addToContext.updateReference") : t("addToContext.addToSession")}
  </Button>;
}

export function ContextBasket({ actions }: { actions?: ReactNode }) {
  const { t } = useTranslation("context");
  const basket = useContextBasket();
  const [preview, setPreview] = useState<ContextResource | null>(null);
  if (!basket || (!basket.resources.length && !actions)) return null;
  return (
    <section aria-label={t("basket.sectionLabel")} className="contents">
      {actions && <div className="min-w-0 max-w-full">{actions}</div>}
      {basket.resources.map(resource => (
        <DraftAttachmentChip
          key={resourceKey(resource)}
          icon={<Paperclip className="size-3 shrink-0" aria-hidden="true" />}
          previewLabel={t("basket.itemLabel", { kind: contextKindLabel[resource.kind], title: resource.title })}
          previewTitle={t("basket.previewTitle", { title: resource.title, scope: resource.scope })}
          removeLabel={t("basket.removeReferenceFull", { title: resource.title })}
          onPreview={() => setPreview(resource)}
          onRemove={() => {
            basket.remove(resource);
            if (preview === resource) setPreview(null);
          }}
        >
          {resource.title}
        </DraftAttachmentChip>
      ))}
      <Dialog open={Boolean(preview)} onOpenChange={open => { if (!open) setPreview(null); }}>
        <DialogContent className="max-h-[85dvh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader><DialogTitle className="pr-6 leading-relaxed [overflow-wrap:anywhere]">{preview?.title}</DialogTitle><DialogDescription>{preview?.scope}</DialogDescription></DialogHeader>
          <p className="break-all text-xs text-muted-foreground">{t("basket.sourceLine", { source: preview?.source })}{preview?.revision ? ` · ${t("basket.revisionLine", { revision: preview.revision })}` : ""}</p>
          <pre className="whitespace-pre-wrap text-sm leading-relaxed [overflow-wrap:anywhere]">{preview?.content}</pre>
        </DialogContent>
      </Dialog>
    </section>
  );
}
